//! Names, road numbers and icons. Each belongs to one view, stays whole inside it, and covers no other: the most important
//! take their place first, the others go elsewhere or do without.

use crate::draw::{icon_of, icon_ops, Item, Painter, Scale};
use crate::geometry::{bounds, inside, middle, weld, Track};
use crate::list::{Op, Rgba, Stroke};
use crate::style::{Group, Icon, Label, Place, Style};
use crate::text::{add, Hand, Written};
use kurbo::{Affine, BezPath, Point, Rect, RoundedRect, Shape as _, Vec2};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use store::Geometry;

/// Side of the squares used to find what is already near a place.
const CELL: f64 = 64.0;
/// Around the edge of the view.
const EDGE: f64 = 2.0;

/// What wants a place.
enum Wish<'a, 'b> {
    /// The icon or the name of one shape.
    Spot(&'b Item<'a>),
    /// A name along the lines that have it.
    Along(&'a str, Vec<&'b Item<'a>>),
    Shield(&'a str, Vec<&'b Item<'a>>),
}

struct Labels<'p> {
    painter: &'p mut Painter,
    style: &'p Style,
    scale: Scale,
    page: Rect,
    taken: HashMap<(i32, i32), Vec<Rect>>,
    /// Where each text was already written.
    written: HashMap<String, Vec<Point>>,
    halos: Vec<Op>,
    inks: Vec<Op>,
}

pub(crate) fn place(painter: &mut Painter, style: &Style, scale: Scale, page: Rect, items: &[Item]) -> Vec<Op> {
    let mut lines: BTreeMap<(usize, bool, &str), Vec<&Item>> = BTreeMap::new();
    let mut wishes: Vec<(usize, f64, i64, Wish)> = Vec::new();
    // what the style does not know comes after what it knows
    let known = |rank: usize| if rank < style.rules().len() { rank + 1 } else { 0 };
    for item in items {
        let along = |label: &&Label| item.shape.geometry == Geometry::Line && label.place == Place::Along;
        let label = item.rule.label.as_ref().filter(|label| label.zooms.contains(scale.zoom));
        if let Some(name) = label.filter(along).and_then(|label| item.shape.tag(&label.tag)) {
            lines.entry((item.rank, false, name)).or_default().push(item);
        } else if label.is_some() || item.rule.icon.as_ref().is_some_and(|icon| icon.zooms.contains(scale.zoom)) {
            wishes.push((known(item.rank), importance(item), item.shape.id, Wish::Spot(item)));
        }
        if let Some(shield) = item.rule.shield.as_ref().filter(|shield| shield.zooms.contains(scale.zoom))
            && let Some(number) = item.shape.tag(&shield.tag).and_then(|numbers| numbers.split(';').map(str::trim).find(|number| !number.is_empty()))
            && item.shape.geometry == Geometry::Line
        {
            lines.entry((item.rank, true, number)).or_default().push(item);
        }
    }
    for ((rank, is_shield, text), items) in lines {
        let (longest, id) = (items.iter().map(|item| bounds(&item.lines).size().to_vec2().hypot()).sum(), items[0].shape.id);
        wishes.push((known(rank), longest, id, if is_shield { Wish::Shield(text, items) } else { Wish::Along(text, items) }));
    }
    // a stable sort: what is equal keeps the order of the items, which is always the same
    wishes.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    let mut labels = Labels { painter, style, scale, page: page.inset(-EDGE), taken: HashMap::new(), written: HashMap::new(), halos: Vec::new(), inks: Vec::new() };
    for (_, _, _, wish) in wishes {
        match wish {
            Wish::Spot(item) => labels.spot(item, page),
            Wish::Along(name, items) => labels.along(name, &items),
            Wish::Shield(number, items) => labels.shields(number, &items),
        }
    }
    let mut ops = labels.halos;
    ops.extend(labels.inks);
    ops
}

/// Compared between shapes of the same rule.
fn importance(item: &Item) -> f64 {
    let number = |key: &str| item.shape.tag(key).and_then(|value| value.replace([' ', ',', '\u{a0}'], "").parse::<f64>().ok()).filter(|number| number.is_finite());
    match item.shape.geometry {
        Geometry::Area => item.extent as f64,
        _ => number("population").or_else(|| number("ele")).unwrap_or(if item.shape.tag("name").is_some() { 0.0 } else { -1e9 }),
    }
}

fn cells(area: &Rect) -> impl Iterator<Item = (i32, i32)> + use<> {
    let cell = |at: f64| (at / CELL).floor() as i32;
    let (rows, columns) = (cell(area.y0)..=cell(area.y1), cell(area.x0)..=cell(area.x1));
    columns.flat_map(move |column| rows.clone().map(move |row| (column, row)))
}

/// The nearest place to `wanted` where what reaches this far on each side is whole in the page; the middle of the page if it is too large.
fn whole_in(page: Rect, wanted: Point, reach: Vec2) -> Point {
    let along = |wanted: f64, first: f64, last: f64| if first < last { wanted.clamp(first, last) } else { (first + last) / 2.0 };
    Point::new(along(wanted.x, page.x0 + reach.x, page.x1 - reach.x), along(wanted.y, page.y0 + reach.y, page.y1 - reach.y))
}

impl Labels<'_> {
    fn is_free(&self, area: &Rect) -> bool {
        let page = self.page;
        area.x0 >= page.x0 && area.y0 >= page.y0 && area.x1 <= page.x1 && area.y1 <= page.y1 && !cells(area).any(|cell| self.taken.get(&cell).is_some_and(|taken| taken.iter().any(|other| other.overlaps(*area))))
    }

    /// Takes a place if all of it is free.
    fn claim(&mut self, areas: &[Rect]) -> bool {
        let free = areas.iter().all(|area| self.is_free(area));
        if free {
            for area in areas {
                cells(area).for_each(|cell| self.taken.entry(cell).or_default().push(*area));
            }
        }
        free
    }

    fn is_written_near(&self, text: &str, place: Point, distance: f64) -> bool {
        self.written.get(text).is_some_and(|places| places.iter().any(|other| other.distance(place) < distance))
    }

    fn remember(&mut self, text: &str, place: Point) {
        self.written.entry(text.to_string()).or_default().push(place);
    }

    /// Letters are one shape: a halo that lets the map through has the same opacity everywhere.
    fn ink(&mut self, path: BezPath, colour: Rgba, halo: Option<Rgba>, halo_width: f64) {
        let path = Arc::new(path);
        if let Some(halo) = halo {
            self.halos.push(Op::Line { path: path.clone(), colour: halo, stroke: Stroke::solid(2.0 * halo_width * self.scale.pixels) });
        }
        self.inks.push(Op::Fill { path, colour, even_odd: false });
    }

    fn write(&mut self, item: &Item, label: &Label, name: &str, wrap: Option<f64>) -> Arc<Written> {
        let fonts = if label.fonts.is_empty() { &self.style.fonts } else { &label.fonts };
        let hand = Hand { family: self.painter.writer.family(fonts), bold: label.bold, italic: label.italic };
        // on the scale of the picture, letters keep the shape they have on a simple one
        let size = label.size.of_text(self.scale.zoom, item.metre / self.scale.pixels) * self.scale.pixels;
        let spacing = self.scale.of(&label.spacing, item);
        let capitals = label.capitals.then(|| name.to_uppercase());
        self.painter.writer.write(capitals.as_deref().unwrap_or(name), &hand, size, spacing, wrap)
    }

    /// The icon of a point or an area, with its name around it, or the name alone.
    fn spot(&mut self, item: &Item, view: Rect) {
        let icon = item.rule.icon.as_ref().filter(|icon| icon.zooms.contains(self.scale.zoom));
        let label = item.rule.label.as_ref().filter(|label| label.zooms.contains(self.scale.zoom));
        let name = label.and_then(|label| Some((label, item.shape.tag(&label.tag).filter(|name| !name.trim().is_empty())?)));
        let drawing = icon.and_then(|icon| Some((icon, icon_of(&self.painter.icons, icon, item.shape)?)));
        if name.is_none() && drawing.is_none() {
            return;
        }
        let (place, room) = match item.shape.geometry {
            Geometry::Point => (item.lines[0][0], f64::INFINITY),
            Geometry::Line => {
                let Some(line) = item.lines.iter().filter(|line| line.len() > 1).max_by_key(|line| line.len()) else { return };
                let track = Track::new(line.clone());
                (track.at(track.length() / 2.0).0, f64::INFINITY)
            }
            Geometry::Area => {
                let whole = bounds(&item.lines);
                if whole.width() < 6.0 * self.scale.pixels {
                    return;
                }
                // a forest larger than a view has its name in each one, any other area only once
                let found = if whole.width().max(whole.height()) > view.width() {
                    let seen: Vec<Vec<Point>> = item.lines.iter().map(|ring| crate::geometry::cut_ring(ring.clone(), self.page)).collect();
                    middle(&seen).filter(|found| found.1 > view.width() / 6.0)
                } else {
                    middle(&item.lines)
                };
                let Some(found) = found else { return };
                found
            }
        };
        if !(view.x0..view.x1).contains(&place.x) || !(view.y0..view.y1).contains(&place.y) {
            return;
        }
        let side = drawing.as_ref().map_or(0.0, |(icon, (_, part))| self.scale.of(&icon.size, item) * part);
        let mut centre = place;
        if let Some((icon, (drawing, _))) = drawing.filter(|_| side > 0.0) {
            let half = side / 2.0 + self.scale.pixels;
            // a few pixels aside rather than cut by the edge
            centre = whole_in(self.page, place, Vec2::new(half, half));
            // one that is larger than a small picture, such as a sample, still shows
            if !self.claim(&[Rect::from_center_size(centre, (2.0 * half, 2.0 * half)).intersect(self.page)]) {
                return;
            }
            self.icon(icon, &drawing, centre, side);
        }
        let Some((label, name)) = name else { return };
        let written = self.write(item, label, name, Some(label.wrap * self.scale.of(&label.size, item)).filter(|width| *width > 0.0));
        if written.glyphs.is_empty() || side == 0.0 && written.width > room * 1.15 {
            return;
        }
        if self.is_written_near(name, centre, 90.0 * self.scale.pixels) {
            return;
        }
        let (across, down) = (written.width / 2.0, written.height / 2.0);
        let gap = side / 2.0 + if side > 0.0 { 1.5 * self.scale.pixels } else { 0.0 };
        let around = if side > 0.0 {
            // under, above, right, left
            [(0.0, gap + down), (0.0, -gap - down), (gap + across + 2.0, 0.0), (-gap - across - 2.0, 0.0)]
        } else {
            [(0.0, 0.0), (0.0, down), (0.0, -down), (0.0, 1.6 * down)]
        };
        for aside in around {
            let wanted = centre + Vec2::from(aside);
            // room for the letters that lean out of their box
            let (half_width, half_height) = (across + 2.0 * self.scale.pixels, down);
            if 2.0 * half_width > self.page.width() || 2.0 * half_height > self.page.height() {
                return;
            }
            let middle = whole_in(self.page, wanted, Vec2::new(half_width, half_height));
            if self.claim(&[Rect::from_center_size(middle, (2.0 * half_width, 2.0 * half_height))]) {
                let path = written.path(Affine::translate((middle.x - across, middle.y - down)));
                self.ink(path, self.style.rgba(&label.colour), label.halo.as_ref().map(|halo| self.style.rgba(halo)), label.halo_width);
                self.remember(name, middle);
                return;
            }
        }
    }

    fn icon(&mut self, icon: &Icon, drawing: &crate::icon::Drawing, centre: Point, side: f64) {
        let place = Affine::translate(centre.to_vec2()) * Affine::scale(side);
        let ops = icon_ops(drawing, &[place], icon.colour.as_ref().map(|colour| self.style.rgba(colour)));
        if let Some(halo) = &icon.halo {
            let colour = self.style.rgba(halo);
            for op in &ops {
                if let Op::Fill { path, .. } = op {
                    self.halos.push(Op::Line { path: path.clone(), colour, stroke: Stroke::solid(2.4 * self.scale.pixels) });
                }
            }
        }
        self.inks.extend(ops);
    }

    /// The visible parts of the lines of one name, joined.
    fn tracks(&self, items: &[&Item]) -> Vec<Track> {
        let lines: Vec<&[Point]> = items.iter().flat_map(|item| item.lines.iter().map(Vec::as_slice)).collect();
        let mut pieces: Vec<Track> = weld(lines).iter().flat_map(|line| inside(line, self.page)).map(Track::new).collect();
        pieces.sort_by(|a, b| b.length().total_cmp(&a.length()));
        pieces
    }

    fn along(&mut self, name: &str, items: &[&Item]) {
        let item = items[0];
        let Some(label) = &item.rule.label else { return };
        // most streets of a town are too short for their name: known before it is shaped
        let size = self.scale.of(&label.size, item);
        let tracks = self.tracks(items);
        if tracks.first().is_none_or(|longest| longest.length() < name.chars().count() as f64 * size * 0.3) {
            return;
        }
        let written = self.write(item, label, name, None);
        if written.glyphs.is_empty() {
            return;
        }
        let every = self.scale.of(&label.every, item).max(written.width * 1.5);
        // a river's name floats along it; a street's stays in the street
        let astray = size * if item.rule.group == Group::Water { 1.2 } else { 0.3 };
        for track in tracks {
            let length = track.length();
            if length < written.width + 6.0 * self.scale.pixels {
                break;
            }
            let smooth = track.smooth(size * 1.6);
            let copies = (length / every).floor().max(1.0);
            for copy in 0..copies as usize {
                let part = length / copies;
                // the middle first, then further and further; straight parts before bends
                let tries = [0.0, 0.1, -0.1, 0.2, -0.2, 0.3, -0.3, 0.4, -0.4];
                for (bend, aside) in [0.3, 1.1].into_iter().flat_map(|bend| tries.map(|aside| (bend, aside))) {
                    let centre = part * (copy as f64 + 0.5 + aside) / length * smooth.length();
                    if self.bent(&written, &track, &smooth, centre, bend, astray, name, every, label) {
                        break;
                    }
                }
            }
        }
    }

    /// Writes along a line, unless it bends too much there, or the place is taken.
    #[allow(clippy::too_many_arguments)]
    fn bent(&mut self, written: &Written, track: &Track, smooth: &Track, centre: f64, bend: f64, astray: f64, name: &str, every: f64, label: &Label) -> bool {
        let half = written.width / 2.0;
        if centre - half < 0.0 || centre + half > smooth.length() {
            return false;
        }
        let (start, end) = (smooth.at(centre - half).0, smooth.at(centre + half).0);
        let middle = smooth.at(centre).0;
        if self.is_written_near(name, middle, every * 0.45) {
            return false;
        }
        let direction = (end - start).atan2();
        // read from left to right, upwards when the line is upright
        let backwards = !(-std::f64::consts::FRAC_PI_2 + 0.05..=std::f64::consts::FRAC_PI_2 + 0.05).contains(&direction);
        let size = written.size;
        let mut places = Vec::with_capacity(written.glyphs.len());
        for glyph in &written.glyphs {
            let at = glyph.x + glyph.width / 2.0 - half;
            let (from, to) = (centre + if backwards { -at } else { at } - glyph.width / 2.0, centre + if backwards { -at } else { at } + glyph.width / 2.0);
            // from one end of the letter to the other, rather than the direction of the line in its middle
            let (a, b) = (smooth.at(from).0, smooth.at(to.max(from + 1.0)).0);
            let along = b - a;
            let mut turn = along.atan2() - direction;
            turn = (turn + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            if turn.abs() > bend {
                return false;
            }
            places.push((a.midpoint(b), direction + turn + if backwards { std::f64::consts::PI } else { 0.0 }));
        }
        let ratio = track.length() / smooth.length().max(1e-9);
        if places.iter().step_by(3).any(|(place, _)| track.distance_to(*place, centre * ratio, half + 2.0 * size) > astray) {
            return false;
        }
        // several letters share a box when they are narrow
        let mut areas: Vec<Rect> = Vec::new();
        for (place, _) in &places {
            if areas.last().is_none_or(|last| last.center().distance(*place) > size * 0.55) {
                areas.push(Rect::from_center_size(*place, (size * 1.05, size * 1.05)));
            }
        }
        areas.extend(places.last().map(|(place, _)| Rect::from_center_size(*place, (size * 1.05, size * 1.05))));
        if !self.claim(&areas) {
            return false;
        }
        // half the height of small letters under the middle of the line
        let baseline = size * 0.34;
        let line = written.glyphs.iter().map(|glyph| glyph.y).fold(f64::NEG_INFINITY, f64::max);
        let mut path = BezPath::new();
        for (glyph, (place, turn)) in written.glyphs.iter().zip(&places) {
            let at = Affine::translate(place.to_vec2()) * Affine::rotate(*turn) * Affine::translate((-glyph.width / 2.0, baseline + glyph.y - line)) * Affine::scale(size);
            add(&mut path, &glyph.outline, at);
        }
        self.ink(path, self.style.rgba(&label.colour), label.halo.as_ref().map(|halo| self.style.rgba(halo)), label.halo_width);
        self.remember(name, middle);
        true
    }

    fn shields(&mut self, number: &str, items: &[&Item]) {
        let item = items[0];
        let Some(shield) = &item.rule.shield else { return };
        let hand = Hand { family: self.painter.writer.family(&self.style.fonts), bold: true, italic: false };
        let size = shield.size.of_text(self.scale.zoom, item.metre / self.scale.pixels) * self.scale.pixels;
        let written = self.painter.writer.write(number, &hand, size, 0.0, None);
        if written.glyphs.is_empty() {
            return;
        }
        let half = Vec2::new((written.width / 2.0 + size * 0.42).max(size * 0.75), size * 0.72);
        let every = self.scale.of(&shield.every, item).max(half.x * 4.0);
        let known = format!("shield {number}");
        for track in self.tracks(items) {
            let copies = (track.length() / every).floor().max(1.0);
            if track.length() < half.x * 2.5 {
                break;
            }
            for copy in 0..copies as usize {
                for aside in [0.0, 0.12, -0.12, 0.24, -0.24, 0.36, -0.36] {
                    let centre = track.at(track.length() * (copy as f64 + 0.5 + aside) / copies).0;
                    let area = Rect::from_center_size(centre, (half.x * 2.0, half.y * 2.0));
                    if self.is_written_near(&known, centre, every * 0.6) || !self.claim(&[area.inflate(3.0, 3.0)]) {
                        continue;
                    }
                    let board = Arc::new(RoundedRect::from_rect(area, size * 0.25).to_path(0.05));
                    self.inks.push(Op::Fill { path: board.clone(), colour: self.style.rgba(&shield.fill), even_odd: false });
                    if let Some(outline) = &shield.outline {
                        self.inks.push(Op::Line { path: board, colour: self.style.rgba(outline), stroke: Stroke::solid(self.scale.pixels) });
                    }
                    let middle = written.path(Affine::translate((centre.x - written.width / 2.0, centre.y - written.height / 2.0)));
                    // centred on what the figures cover, not on the height of the line
                    let ink = middle.bounding_box();
                    let path = Affine::translate((0.0, centre.y - ink.center().y)) * middle;
                    self.inks.push(Op::Fill { path: Arc::new(path), colour: self.style.rgba(&shield.colour), even_odd: false });
                    self.remember(&known, centre);
                    break;
                }
            }
        }
    }
}
