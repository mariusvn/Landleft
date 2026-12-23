//! From shapes to a drawing list. The order of the shapes given does not count, but for land and sea, and what crosses the edge between two views
//! is the same in both: patterns and dashes start from the world or from the shape, never from the view.

use crate::cpu::{self, Canvas};
use crate::geometry::{bounds, cut_line, cut_loop, cut_ring, length, path, spans, thin, Track};
use crate::icon::{Drawing, Icons};
use crate::label;
use crate::list::{DrawingList, Op, Rgba, Stroke};
use crate::style::{Caps, Colour, Group, Hatch, Icon, Rule, Shore, Size, Style};
use crate::text::{add, Fonts, Writer};
use crate::view::{pixels_per_metre, View};
use crate::Image;
use kurbo::{Affine, BezPath, Point, Rect, Vec2};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use store::{is_cut, Base, Geometry, Kind, Place, Shape};

/// Draws views. It remembers letters, names and icons, so one is kept per thread rather than made for each picture.
pub struct Painter {
    pub(crate) writer: Writer,
    pub(crate) icons: Icons,
    canvas: Option<Canvas>,
}

/// A shape and one of the rules that draw it.
pub(crate) struct Item<'a> {
    pub shape: &'a Shape,
    pub rule: &'a Rule,
    /// Of the rule in the style; the built-in ones come after.
    pub rank: usize,
    form: Rc<Form>,
}

/// A shape in the picture.
pub(crate) struct Form {
    /// Pixels of the picture for a metre on the ground there.
    pub metre: f64,
    /// The whole shape in pixels.
    pub lines: Vec<Vec<Point>>,
    /// The part to draw.
    visible: Visible,
    /// Bridges are above 0, tunnels below.
    layer: i8,
    /// In square units of the world.
    pub extent: u64,
}

impl std::ops::Deref for Item<'_> {
    type Target = Form;

    fn deref(&self) -> &Form {
        &self.form
    }
}

enum Visible {
    /// `cut`: its rings when some of them leave the view.
    Area { cut: Option<Vec<Vec<Point>>>, path: Arc<BezPath> },
    /// Each piece with its distance from the start of its line.
    Line(Vec<(Vec<Point>, f64)>),
    Point,
}

/// How the sizes of a style become pixels of the picture.
#[derive(Clone, Copy)]
pub(crate) struct Scale {
    pub zoom: u8,
    pub pixels: f64,
}

impl Scale {
    pub fn of(self, size: &Size, item: &Item) -> f64 {
        self.size(size, item.metre)
    }

    /// `metre`: in pixels of the picture.
    fn size(self, size: &Size, metre: f64) -> f64 {
        size.at(self.zoom, metre / self.pixels) * self.pixels
    }

    fn dash(self, dash: &[f64]) -> Vec<f64> {
        let sum: f64 = dash.iter().sum();
        let shortest = SHORTEST_DASH * dash.len() as f64;
        if sum > 0.0 && sum * self.pixels < shortest {
            return dash.iter().map(|length| length / sum * shortest).collect();
        }
        dash.iter().map(|length| length * self.pixels).collect()
    }
}

/// Pixels, on average: nobody sees shorter ones, and a line would have millions of them.
const SHORTEST_DASH: f64 = 0.5;

/// Lines are not drawn thinner, but paler.
const THINNEST: f64 = 0.6;

fn paler([r, g, b, a]: Rgba, part: f64) -> Rgba {
    [r, g, b, (a as f64 * part.clamp(0.0, 1.0)).round() as u8]
}

fn says_yes(shape: &Shape, key: &str) -> bool {
    shape.tag(key).is_some_and(|value| value != "no")
}

impl Painter {
    /// For another world, which has its own.
    pub fn use_icons(&mut self, icons: &Icons) {
        self.icons = icons.clone();
    }

    pub fn new(fonts: &Fonts, icons: &Icons) -> Painter {
        Painter { writer: Writer::new(fonts), icons: icons.clone(), canvas: None }
    }

    /// `shapes`: at least those of `View::frame`, in any order but for land and sea (`natural=land` and `natural=sea`), each one
    /// painted over those before, as `store::Db::shapes` gives them. `cores`: 1 when many views are drawn at once, one per core; more
    /// when someone waits for this one.
    pub fn draw(&mut self, style: &Style, base: Base, view: View, shapes: &[Shape], cores: usize) -> Image {
        let list = self.list(style, base, view, shapes);
        self.draw_list(&list, cores)
    }

    pub fn draw_list(&mut self, list: &DrawingList, cores: usize) -> Image {
        cpu::draw(list, cores, &mut self.canvas)
    }

    /// The same, before any pixel is drawn.
    pub fn list(&mut self, style: &Style, base: Base, view: View, shapes: &[Shape]) -> DrawingList {
        let scale = Scale { zoom: view.zoom, pixels: view.scale as f64 };
        let (width, height) = (view.width * view.scale, view.height * view.scale);
        let margin = view.margin(style) * scale.pixels;
        let near = Rect::new(-margin, -margin, width as f64 + margin, height as f64 + margin);
        let (ground, others): (Vec<&Shape>, Vec<&Shape>) = shapes.iter().partition(|shape| is_ground(shape));
        let mut items: Vec<Item> = others.into_iter().flat_map(|shape| prepare(style, view, near, shape)).collect();
        let steps = drawing_steps(style.rules());
        let step = |rank: usize| steps.get(rank).copied().unwrap_or(rank);
        // two shapes of the same object, if any, are told apart by the rest
        items.sort_by(|a, b| {
            let key = |item: &Item| (step(item.rank), Reverse(item.extent), item.rank, item.shape.kind, item.shape.id);
            key(a).cmp(&key(b)).then_with(|| (&a.shape.parts, &a.shape.tags).cmp(&(&b.shape.parts, &b.shape.tags)))
        });

        let mut drawing = Drawer { style, scale, icons: &self.icons, view, near, ops: Vec::new() };
        drawing.ground(base, &ground);
        let areas: Vec<&Item> = items.iter().filter(|item| item.shape.geometry == Geometry::Area).collect();
        for together in areas.chunk_by(|a, b| step(a.rank) == step(b.rank)) {
            // a shadow falls on the ground, not on the next building
            together.iter().for_each(|item| drawing.area_shadow(item));
            together.iter().for_each(|item| drawing.area(item));
        }
        let mut lines: Vec<&Item> = items.iter().filter(|item| item.shape.geometry == Geometry::Line).collect();
        lines.sort_by_key(|item| item.layer);
        for level in lines.chunk_by(|a, b| a.layer == b.layer) {
            // all the edges, then all the insides: roads open into each other
            level.iter().for_each(|item| drawing.line_shadow(item));
            level.iter().for_each(|item| drawing.line_outline(item));
            level.iter().for_each(|item| drawing.line(item));
        }
        let mut ops = drawing.ops;
        ops.extend(label::place(self, style, scale, Rect::new(0.0, 0.0, width as f64, height as f64), &items));
        let [r, g, b, _] = style.rgba(style.background(base));
        DrawingList { width, height, background: [r, g, b], ops }
    }
}

/// For each rule, the first of those whose areas are drawn together with its own: neighbours of the group Land.
pub(crate) fn drawing_steps(rules: &[Rule]) -> Vec<usize> {
    let mut first_of_run = None;
    let steps = rules.iter().enumerate().map(|(rank, rule)| match (rule.geometry, rule.group) {
        (Geometry::Area, Group::Land) => *first_of_run.get_or_insert(rank),
        (Geometry::Area, _) => {
            first_of_run = None;
            rank
        }
        _ => rank,
    });
    steps.collect()
}

/// Land in the ocean, a sea inside the land, an island in that sea: what the coasts make.
pub(crate) fn is_ground(shape: &Shape) -> bool {
    shape.geometry == Geometry::Area && matches!(shape.tag("natural"), Some("land" | "sea"))
}

fn prepare<'a>(style: &'a Style, view: View, near: Rect, shape: &'a Shape) -> Vec<Item<'a>> {
    let rules = style.find(shape, view.zoom);
    // most shapes of a dense block are drawn by nothing at this zoom, or by one rule
    let Some(form) = (!rules.is_empty()).then(|| form(view, near, shape)).flatten().map(Rc::new) else { return Vec::new() };
    rules.into_iter().map(|(rank, rule)| Item { shape, rule, rank, form: form.clone() }).collect()
}

fn form(view: View, near: Rect, shape: &Shape) -> Option<Form> {
    let first = *shape.parts.first()?.first()?;
    let lines: Vec<Vec<Point>> = shape.parts.iter().map(|part| thin(part.iter().map(|&place| view.project(place)))).filter(|line| !line.is_empty()).collect();
    let (visible, layer, extent) = match shape.geometry {
        Geometry::Point => (Visible::Point, 0, 0),
        Geometry::Line => {
            let pieces: Vec<_> = lines.iter().flat_map(|line| cut_line(line, near)).collect();
            if pieces.is_empty() {
                return None;
            }
            let usual = says_yes(shape, "bridge") as i8 - (says_yes(shape, "tunnel") || says_yes(shape, "covered")) as i8;
            // `layer` alone may only say how two canals cross
            let layer = if usual == 0 { 0 } else { shape.tag("layer").and_then(|layer| layer.parse().ok()).filter(|layer: &i8| layer.signum() == usual).unwrap_or(usual).clamp(-5, 5) };
            (Visible::Line(pieces), layer, 0)
        }
        Geometry::Area => {
            let whole = bounds(&lines);
            let cut = (near.intersect(whole) != whole).then(|| lines.iter().map(|ring| cut_ring(ring.clone(), near)).collect::<Vec<_>>());
            let path = Arc::new(path(cut.as_ref().unwrap_or(&lines).iter().filter(|ring| ring.len() > 2).map(Vec::as_slice), true));
            if path.elements().is_empty() {
                return None;
            }
            (Visible::Area { cut, path }, 0, shape.parts.iter().map(|ring| ring_extent(ring)).max().unwrap_or(0))
        }
    };
    let metre = pixels_per_metre(view.zoom, first[1]) * view.scale as f64;
    Some(Form { metre, lines, visible, layer, extent })
}

/// Surface of a ring, whatever its direction.
pub(crate) fn ring_extent(ring: &[store::Place]) -> u64 {
    let Some(&origin) = ring.first() else { return 0 };
    let from_origin = |place: store::Place| [place[0] as i128 - origin[0] as i128, place[1] as i128 - origin[1] as i128];
    let twice: i128 = ring.windows(2).map(|ends| (from_origin(ends[0]), from_origin(ends[1]))).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum();
    u64::try_from(twice.abs() / 2).unwrap_or(u64::MAX)
}

/// The outlines of an icon at each of these places, as few fills as possible. `colour`: instead of its own ones.
pub(crate) fn icon_ops(drawing: &Drawing, places: &[Affine], colour: Option<Rgba>) -> Vec<Op> {
    let part = |(outline, own, even_odd): &(BezPath, Rgba, bool)| {
        let mut path = BezPath::new();
        places.iter().for_each(|&place| add(&mut path, outline, place));
        Op::Fill { path: Arc::new(path), colour: colour.unwrap_or(*own), even_odd: *even_odd }
    };
    if places.is_empty() { Vec::new() } else { drawing.0.iter().map(part).collect() }
}

/// Width of the lines around an icon that has a halo, in pixels.
pub(crate) const ICON_HALO: f64 = 2.4;

/// What surrounds an icon: lines of this width along its outlines, to be drawn under it.
pub(crate) fn halo_ops(icon: &[Op], colour: Rgba, width: f64) -> Vec<Op> {
    let around = |op: &Op| match op {
        Op::Fill { path, .. } => Some(Op::Line { path: path.clone(), colour, stroke: Stroke::solid(width) }),
        _ => None,
    };
    icon.iter().filter_map(around).collect()
}

/// Land in the ocean, a sea in that land, or an island in that sea.
struct Level<'a> {
    is_land: bool,
    /// None: the style says nothing of it.
    rule: Option<&'a Rule>,
    rings: Vec<Vec<Point>>,
    /// All of it, and each of its pieces: while a coast is broken its last good shape stays, and may be over another one.
    area: Arc<BezPath>,
    pieces: Vec<Arc<BezPath>>,
    /// Its edge, without those where two pieces meet; see `cut_loop`.
    coasts: Vec<(Vec<Point>, bool)>,
    /// The same piece by piece, each with its distance from the start of its line: dashes are then the same in two views that
    /// do not see all the pieces.
    dashed: Vec<(Vec<Point>, f64)>,
}

fn coast_path<'c>(coasts: impl IntoIterator<Item = &'c (Vec<Point>, bool)>) -> Arc<BezPath> {
    let mut whole = BezPath::new();
    for (line, is_loop) in coasts {
        whole.extend(path([&line[..line.len() - *is_loop as usize]], *is_loop));
    }
    Arc::new(whole)
}

/// Joins the coasts of the pieces, end to start.
fn join(parts: &[Vec<Place>]) -> Vec<Vec<Place>> {
    let ends = |part: &[Place]| (part[0], part[part.len() - 1]);
    let mut by_start: HashMap<Place, usize> = parts.iter().enumerate().map(|(rank, part)| (ends(part).0, rank)).collect();
    let followed: HashSet<Place> = parts.iter().map(|part| ends(part).1).collect();
    // first those that nothing comes before; what remains goes round
    let (inside, first): (Vec<usize>, Vec<usize>) = (0..parts.len()).partition(|&rank| followed.contains(&ends(&parts[rank]).0));
    let mut joined = Vec::new();
    for rank in first.into_iter().chain(inside) {
        if by_start.get(&ends(&parts[rank]).0) != Some(&rank) {
            continue;
        }
        by_start.remove(&ends(&parts[rank]).0);
        let mut line = parts[rank].clone();
        while let Some(next) = by_start.remove(&ends(&line).1) {
            line.extend(&parts[next][1..]);
        }
        joined.push(line);
    }
    joined
}

/// The parts of a ring that are a coast.
fn coasts(ring: &[Place]) -> Vec<Vec<Place>> {
    let mut parts: Vec<Vec<Place>> = Vec::new();
    let is_cut_after = |at: usize| is_cut(ring[at % ring.len()], ring[(at + 1) % ring.len()]);
    // from the end of a cut, so that no coast is split where the ring starts
    let start = (0..ring.len()).find(|&at| is_cut_after(at)).map_or(0, |at| at + 1);
    let mut is_open = false;
    for at in start..start + ring.len() {
        let is_coast = !is_cut_after(at);
        if is_coast {
            if !is_open {
                parts.push(vec![ring[at % ring.len()]]);
            }
            if let Some(part) = parts.last_mut() {
                part.push(ring[(at + 1) % ring.len()]);
            }
        }
        is_open = is_coast;
    }
    parts
}

/// An area to paint, and how.
struct Surface<'s> {
    rule: &'s Rule,
    /// Pixels of the picture for a metre on the ground.
    metre: f64,
    rings: &'s [Vec<Point>],
    path: &'s Arc<BezPath>,
    /// To fill one by one.
    pieces: &'s [Arc<BezPath>],
    /// Where shore lines go; None: nowhere.
    edges: Option<&'s Arc<BezPath>>,
}

struct Drawer<'a> {
    style: &'a Style,
    scale: Scale,
    icons: &'a Icons,
    view: View,
    near: Rect,
    ops: Vec<Op>,
}

impl<'a> Drawer<'a> {
    /// Paints land and sea, level by level: each one is over those before. The world's base is the first level.
    fn ground(&mut self, base: Base, shapes: &[&Shape]) {
        let everywhere = [self.near.origin(), Point::new(self.near.x1, self.near.y0), Point::new(self.near.x1, self.near.y1), Point::new(self.near.x0, self.near.y1)];
        let mut levels = vec![self.level(base == Base::Land, vec![vec![everywhere.to_vec()]], &[])];
        for pieces in shapes.chunk_by(|a, b| a.tag("natural") == b.tag("natural")) {
            // every place counts: a point left out beside a cut would open a gap between two pieces
            let ring = |ring: &Vec<Place>| Some(cut_ring(ring.iter().map(|&place| self.view.project(place)).collect(), self.near)).filter(|ring| ring.len() > 2);
            let rings = pieces.iter().map(|piece| piece.parts.iter().filter_map(ring).collect()).collect();
            let coasts: Vec<Vec<Place>> = pieces.iter().flat_map(|piece| &piece.parts).flat_map(|ring| coasts(ring)).collect();
            levels.push(self.level(pieces[0].tag("natural") == Some("land"), rings, &coasts));
        }
        let middle = ((self.view.top as f64 + self.view.height as f64 / 2.0) * store::units_per_pixel(self.scale.zoom)) as u32;
        let metre = pixels_per_metre(self.scale.zoom, middle) * self.scale.pixels;
        for (at, level) in levels.iter().enumerate() {
            match level.rule {
                Some(rule) => {
                    // the shore of a sea is its own edge, and that of the islands that come next
                    let coasts = [Some(level), levels.get(at + 1)].into_iter().flatten().flat_map(|level| &level.coasts);
                    let edges = coast_path(coasts);
                    let edges = Some(&edges).filter(|edges| !level.is_land && !edges.elements().is_empty());
                    self.surface(Surface { rule, metre, rings: &level.rings, path: &level.area, pieces: &level.pieces, edges });
                }
                // unknown to the style, they have the colours of its backgrounds; the base has it already
                None if at > 0 => {
                    let colour = self.style.rgba(self.style.background(if level.is_land { Base::Land } else { Base::Ocean }));
                    self.ops.extend(level.pieces.iter().map(|piece| Op::Fill { path: piece.clone(), colour, even_odd: true }));
                }
                None => {}
            }
        }
        for level in &levels {
            if let Some(outline) = level.rule.and_then(|rule| rule.outline.as_ref()) {
                let colour = self.style.rgba(&outline.colour);
                let width = self.scale.size(&outline.width, metre);
                if outline.dash.is_empty() {
                    self.ops.push(Op::Line { path: coast_path(&level.coasts), colour: paler(colour, width / THINNEST), stroke: Stroke::solid(width.max(THINNEST)) });
                } else {
                    self.stroke_pieces(&level.dashed, colour, width, &outline.dash, None);
                }
            }
        }
    }

    fn level(&self, is_land: bool, pieces: Vec<Vec<Vec<Point>>>, coasts: &[Vec<Place>]) -> Level<'a> {
        let natural = if is_land { "land" } else { "sea" };
        let shape = Shape { kind: Kind::Way, id: 0, geometry: Geometry::Area, tags: vec![("natural".into(), natural.into())], models: Vec::new(), parts: Vec::new() };
        let is_meant = |(rank, rule): &(usize, &Rule)| *rank < self.style.rules().len() && !rule.any_of.iter().any(Vec::is_empty);
        let rule = self.style.find(&shape, self.scale.zoom).into_iter().find(is_meant).map(|found| found.1);
        let whole = |rings: &[Vec<Point>]| Arc::new(path(rings.iter().map(Vec::as_slice), true));
        let paths = pieces.iter().filter(|rings| !rings.is_empty()).map(|rings| whole(rings)).collect();
        let rings = pieces.concat();
        let project = |line: &Vec<Place>| line.iter().map(|&place| self.view.project(place)).collect::<Vec<_>>();
        let is_dashed = rule.and_then(|rule| rule.outline.as_ref()).is_some_and(|outline| !outline.dash.is_empty());
        let dashed = if is_dashed { coasts.iter().flat_map(|line| cut_line(&project(line), self.near)).collect() } else { Vec::new() };
        let coasts = join(coasts).iter().flat_map(|line| cut_loop(project(line), self.near)).collect();
        Level { is_land, rule, area: whole(&rings), pieces: paths, rings, coasts, dashed }
    }

    fn area_shadow(&mut self, item: &Item) {
        if let (Visible::Area { path, .. }, Some(shadow)) = (&item.visible, &item.rule.shadow) {
            let offset = self.scale.of(&shadow.offset, item);
            if offset <= 0.0 {
                return;
            }
            let mut moved = (**path).clone();
            moved.apply_affine(Affine::translate((offset, offset)));
            self.ops.push(Op::Fill { path: Arc::new(moved), colour: self.style.rgba(&shadow.colour), even_odd: true });
        }
    }

    fn area(&mut self, item: &Item) {
        if let Visible::Area { cut, path } = &item.visible {
            self.surface(Surface { rule: item.rule, metre: item.metre, rings: cut.as_ref().unwrap_or(&item.lines), path, pieces: std::slice::from_ref(path), edges: Some(path) });
            self.area_outline(item);
        }
    }

    fn surface(&mut self, Surface { rule, metre, rings, path, pieces, edges }: Surface) {
        if let Some(fill) = &rule.fill {
            let colour = self.style.rgba(&fill.colour);
            self.ops.extend(pieces.iter().map(|piece| Op::Fill { path: piece.clone(), colour, even_odd: true }));
            // each line is drawn as wide as its distance to the edge, then covered up to its width by the fill
            if let (Some(shore), Some(edges)) = (rule.shore.as_ref().filter(|_| colour[3] == 255), edges) {
                self.shore(metre, path, edges, shore, colour);
            }
        }
        if let Some(hatch) = &rule.hatch {
            self.hatch(metre, path, hatch);
        }
        if let Some(pattern) = &rule.pattern
            && let Some(drawing) = self.icons.get(&pattern.icon)
        {
            let (size, spacing) = (self.scale.size(&pattern.size, metre), self.scale.size(&pattern.spacing, metre).max(4.0));
            let places = if size < 1.0 { Vec::new() } else { self.pattern_places(rings, size, spacing) };
            self.ops.extend(icon_ops(&drawing, &places, Some(self.style.rgba(&pattern.colour))));
        }
    }

    fn area_outline(&mut self, item: &Item) {
        if let (Visible::Area { path, .. }, Some(outline)) = (&item.visible, &item.rule.outline) {
            let width = self.scale.of(&outline.width, item);
            let dash = self.scale.dash(&outline.dash);
            let caps = if dash.is_empty() { Caps::Round } else { Caps::Flat };
            let colour = paler(self.style.rgba(&outline.colour), width / THINNEST);
            if colour[3] > 0 {
                self.ops.push(Op::Line { path: path.clone(), colour, stroke: Stroke { width: width.max(THINNEST), dash, phase: 0.0, caps } });
            }
        }
    }

    /// Lines along `edges`, in the area `water`, filled with a colour.
    fn shore(&mut self, metre: f64, water: &Arc<BezPath>, edges: &Arc<BezPath>, shore: &Shore, fill: Rgba) {
        let (width, colour) = (self.scale.size(&shore.width, metre), self.style.rgba(&shore.colour));
        self.ops.push(Op::Clip(water.clone()));
        for line in (1..=shore.lines).rev() {
            let distance = shore.distance(line, self.scale.zoom, metre / self.scale.pixels) * self.scale.pixels;
            let part = (shore.lines + 1 - line) as f64 / shore.lines as f64;
            self.ops.push(Op::Line { path: edges.clone(), colour: paler(colour, part), stroke: Stroke::solid(2.0 * distance + width) });
            self.ops.push(Op::Line { path: edges.clone(), colour: fill, stroke: Stroke::solid((2.0 * distance - width).max(0.0)) });
        }
        self.ops.push(Op::Unclip);
    }

    /// Where the picture starts on the map, in pixels of the picture.
    fn origin(&self) -> Vec2 {
        Vec2::new(self.view.left as f64, self.view.top as f64) * self.scale.pixels
    }

    fn hatch(&mut self, metre: f64, path: &Arc<BezPath>, hatch: &Hatch) {
        let (spacing, width) = (self.scale.size(&hatch.spacing, metre).max(2.0), self.scale.size(&hatch.width, metre));
        let colour = paler(self.style.rgba(&hatch.colour), width / THINNEST);
        if colour[3] == 0 {
            return;
        }
        let area = kurbo::Shape::bounding_box(&**path).intersect(self.near);
        let corners = [(area.x0, area.y0), (area.x1, area.y0), (area.x0, area.y1), (area.x1, area.y1)].map(Vec2::from);
        let mut lines = BezPath::new();
        for turn in [0.0, 90.0].into_iter().take(1 + hatch.crossed as usize) {
            let along = Vec2::from_angle((hatch.angle + turn).to_radians());
            let across = Vec2::new(-along.y, along.x);
            let range = |axis: Vec2| corners.iter().map(|corner| corner.dot(axis)).fold((f64::INFINITY, f64::NEG_INFINITY), |range, at| (range.0.min(at), range.1.max(at)));
            let ((start, end), (low, high)) = (range(along), range(across));
            let shift = self.origin().dot(across);
            let mut rank = ((low + shift) / spacing).ceil();
            while rank * spacing - shift <= high {
                let row = across * (rank * spacing - shift);
                lines.move_to((row + along * start).to_point());
                lines.line_to((row + along * end).to_point());
                rank += 1.0;
            }
        }
        self.ops.push(Op::Clip(path.clone()));
        self.ops.push(Op::Line { path: Arc::new(lines), colour, stroke: Stroke { caps: Caps::Flat, ..Stroke::solid(width.max(THINNEST)) } });
        self.ops.push(Op::Unclip);
    }

    /// Every other row is shifted; only whole symbols are kept.
    fn pattern_places(&self, rings: &[Vec<Point>], size: f64, spacing: f64) -> Vec<Affine> {
        let (origin, area) = (self.origin(), bounds(rings));
        let row_height = spacing * 0.75;
        let mut places = Vec::new();
        let mut row = ((area.y0 + origin.y) / row_height).ceil();
        while row * row_height - origin.y <= area.y1 {
            let y = row * row_height - origin.y;
            let shift = if row.rem_euclid(2.0) == 1.0 { 0.5 } else { 0.0 };
            // two pieces of the same area side by side are one
            let mut spans = spans(rings, y);
            spans.dedup_by(|next, before| {
                let touches = next.0 - before.1 < 1e-6;
                if touches {
                    before.1 = next.1;
                }
                touches
            });
            for (from, to) in spans {
                let mut column = ((from + size * 0.6 + origin.x) / spacing - shift).ceil();
                while (column + shift) * spacing - origin.x <= to - size * 0.6 {
                    places.push(Affine::translate(((column + shift) * spacing - origin.x, y)) * Affine::scale(size));
                    column += 1.0;
                }
            }
            row += 1.0;
        }
        places
    }

    fn stroke(&mut self, item: &Item, colour: Rgba, width: f64, dash: &[f64], caps: Option<Caps>) {
        if let Visible::Line(pieces) = &item.visible {
            self.stroke_pieces(pieces, colour, width, dash, caps);
        }
    }

    /// Lines, each with its distance from where its dashes start.
    fn stroke_pieces(&mut self, pieces: &[(Vec<Point>, f64)], colour: Rgba, width: f64, dash: &[f64], caps: Option<Caps>) {
        let colour = paler(colour, width / THINNEST);
        // a size of nothing at this zoom
        if colour[3] == 0 {
            return;
        }
        let stroke = Stroke { width: width.max(THINNEST), dash: self.scale.dash(dash), phase: 0.0, caps: caps.unwrap_or(if dash.is_empty() { Caps::Round } else { Caps::Flat }) };
        if dash.is_empty() {
            self.ops.push(Op::Line { path: Arc::new(path(pieces.iter().map(|piece| piece.0.as_slice()), false)), colour, stroke });
        } else {
            let period: f64 = stroke.dash.iter().sum::<f64>() * if stroke.dash.len() % 2 == 1 { 2.0 } else { 1.0 };
            for (piece, start) in pieces {
                let stroke = Stroke { phase: start % period, ..stroke.clone() };
                self.ops.push(Op::Line { path: Arc::new(path([piece.as_slice()], false)), colour, stroke });
            }
        }
    }

    /// The colour of a line, as if seen through the ground when it is in a tunnel.
    fn seen(&self, item: &Item, colour: &Colour) -> Rgba {
        let [r, g, b, a] = self.style.rgba(colour);
        if item.layer >= 0 {
            [r, g, b, a]
        } else if self.has_edges(item) {
            // not transparent: the dashes of its edges are under it
            let [ground_r, ground_g, ground_b, _] = self.style.rgba(&self.style.land);
            let mix = |own: u8, ground: u8| ((own as u16 * 2 + ground as u16 * 3) / 5) as u8;
            [mix(r, ground_r), mix(g, ground_g), mix(b, ground_b), a]
        } else {
            paler([r, g, b, a], 0.4)
        }
    }

    /// Around a thin line, its outline would be all one sees.
    fn has_edges(&self, item: &Item) -> bool {
        item.rule.outline.is_some() && self.line_width(item) > 1.2 * self.scale.pixels
    }

    fn line_width(&self, item: &Item) -> f64 {
        item.rule.line.as_ref().map_or(0.0, |line| self.scale.of(&line.width, item))
    }

    fn line_shadow(&mut self, item: &Item) {
        if let (Some(shadow), Visible::Line(pieces)) = (&item.rule.shadow, &item.visible) {
            let offset = self.scale.of(&shadow.offset, item);
            let mut moved = path(pieces.iter().map(|piece| piece.0.as_slice()), false);
            moved.apply_affine(Affine::translate((offset, offset)));
            let edge = item.rule.outline.as_ref().map_or(0.0, |outline| self.scale.of(&outline.width, item));
            let stroke = Stroke::solid((self.line_width(item) + 2.0 * edge).max(THINNEST));
            self.ops.push(Op::Line { path: Arc::new(moved), colour: self.style.rgba(&shadow.colour), stroke });
        }
    }

    fn line_outline(&mut self, item: &Item) {
        let Some(outline) = item.rule.outline.as_ref().filter(|_| self.has_edges(item)) else { return };
        let (width, edge) = (self.line_width(item), self.scale.of(&outline.width, item));
        let [r, g, b, a] = self.style.rgba(&outline.colour);
        if item.layer > 0 {
            // the parapets of a bridge, darker, stop where it does
            let darker = |channel: u8| (channel as f64 * 0.62) as u8;
            self.stroke(item, [darker(r), darker(g), darker(b), a], width + 2.4 * edge, &[], Some(Caps::Flat));
        } else if item.layer < 0 {
            self.stroke(item, [r, g, b, a], width + 2.0 * edge, &[4.0, 3.0], Some(Caps::Flat));
        } else {
            self.stroke(item, [r, g, b, a], width + 2.0 * edge, &outline.dash, None);
        }
    }

    fn line(&mut self, item: &Item) {
        let rule = item.rule;
        if let Some(line) = &rule.line {
            let colour = self.seen(item, &line.colour);
            self.stroke(item, colour, self.scale.of(&line.width, item), &line.dash, line.caps);
        }
        if let Some(centre) = &rule.centre {
            let colour = self.seen(item, &centre.colour);
            self.stroke(item, colour, self.scale.of(&centre.width, item), &centre.dash, None);
        }
        if let Some(ticks) = &rule.ticks {
            // a very short dash of a very wide line
            let (length, width, spacing) = (self.scale.of(&ticks.length, item), self.scale.of(&ticks.width, item), self.scale.of(&ticks.spacing, item));
            let dash = [width, (spacing - width).max(1.0)].map(|part| part / self.scale.pixels);
            self.stroke(item, self.seen(item, &ticks.colour), length, &dash, Some(Caps::Flat));
        }
        if let Some(symbols) = &rule.symbols
            && let Some(drawing) = self.icons.get(&symbols.icon)
        {
            self.along(item, &drawing, self.seen(item, &symbols.colour), &symbols.size, &symbols.spacing, false);
        }
        let backwards = match item.shape.tag("oneway") {
            Some("yes" | "1" | "true") => false,
            Some("-1" | "reverse") => true,
            _ => return,
        };
        if let Some(arrows) = &rule.arrows
            && let Some(drawing) = self.icons.get("shape/arrow")
        {
            self.along(item, &drawing, self.seen(item, &arrows.colour), &arrows.size, &arrows.spacing, backwards);
        }
    }

    /// Symbols at the same distance from each other, as far from both ends.
    fn along(&mut self, item: &Item, drawing: &Drawing, colour: Rgba, size: &Size, spacing: &Size, backwards: bool) {
        let (size, spacing) = (self.scale.of(size, item), self.scale.of(spacing, item).max(4.0));
        let mut places = Vec::new();
        if size < 1.0 {
            return;
        }
        for line in item.lines.iter().filter(|line| line.len() > 1) {
            let total = length(line);
            let count = (total / spacing).round();
            // not a single one on a short line
            if count < 1.0 {
                continue;
            }
            let track = Track::new(line.clone());
            for rank in 0..count as usize {
                let (place, along) = track.at(total * (rank as f64 + 0.5) / count);
                if self.near.contains(place) {
                    let turn = along.atan2() + if backwards { std::f64::consts::PI } else { 0.0 };
                    places.push(Affine::translate(place.to_vec2()) * Affine::rotate(turn) * Affine::scale(size));
                }
            }
        }
        self.ops.extend(icon_ops(drawing, &places, Some(colour)));
    }
}

/// What a rule's icon is for a shape. A point without any would be left out of the map: it gets a dot.
pub(crate) fn icon_of(icons: &Icons, icon: &Icon, shape: &Shape) -> Option<(Arc<Drawing>, f64)> {
    if icon.name != "auto" {
        return Some((icons.get(&icon.name)?, 1.0));
    }
    icons.of_shape(shape).map(|drawing| (drawing, 1.0)).or_else(|| (shape.geometry == Geometry::Point).then(|| icons.get("shape/dot").map(|dot| (dot, 0.4))).flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_too_short_to_be_seen_are_not_counted_by_millions() {
        let scale = Scale { zoom: 14, pixels: 2.0 };
        assert_eq!(scale.dash(&[6.0, 2.0]), [12.0, 4.0]);
        assert_eq!(scale.dash(&[0.0, 0.5]), [0.0, 1.0], "dots");
        assert_eq!(scale.dash(&[0.00001, 0.00001]), [0.5, 0.5]);
        assert_eq!(scale.dash(&[1e-310, 0.0]), [1.0, 0.0]);
    }
}
