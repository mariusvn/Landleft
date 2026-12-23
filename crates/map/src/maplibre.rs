//! A style for MapLibre, made from one of ours: its layers, which draw the tiles of `TileLayers::Shapes`, and the sprite with its symbols.
//! See https://maplibre.org/maplibre-style-spec/.
//!
//! - A rule becomes one layer for each of its effects, whose filter says "one of the lists of this rule, and none of those of the next rules
//!   of its group", as in `Style::find`. The dictionary of the world is in the filters too: an invented tag that no rule names is added
//!   beside the one it is similar to.
//! - Zooms are one less than ours: MapLibre has tiles of 512 pixels.
//! - Metres are those of one place, the middle of the world: MapLibre has no width that follows the ground.
//! - Names use the fonts of the browser, since the style has no `glyphs`: MapLibre GL JS 5.11 or later.
//! - Hatching becomes a tint; shore lines are left out. `layer` does not order bridges between themselves.

use crate::cpu;
use crate::draw::{drawing_steps, halo_ops, icon_ops, ICON_HALO};
use crate::format::write_rgb;
use crate::icon::{Drawing, Icons, ALIASES, KEYS};
use crate::list::{DrawingList, Op, Rgba, Stroke};
use crate::style::{Caps, Colour, Condition, Group, Icon, Label, Place, Rule, Shield, Size, Style, Unit, Zooms, LAST_ZOOM, UNKNOWN};
use crate::view::pixels_per_metre;
use kurbo::{Affine, Point, Rect, RoundedRect, Shape as _};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use store::{Base, DictionaryEntry, Geometry, Tag};

/// The name of our tiles in the style.
const SOURCE: &str = "world";
/// Where sizes in metres stop growing: MapLibre goes on after our last zoom.
const FAR: u8 = 24;
const TRANSPARENT: &str = "rgba(0,0,0,0)";
/// In pixels: a larger symbol is enlarged by MapLibre.
const LARGEST_SYMBOL: f64 = 128.0;
/// Of the sprite, in pixels before it is made finer. A style with thousands of large symbols loses the last ones.
const SPRITE_WIDTH: u32 = 1024;
const SPRITE_HEIGHT: u32 = 4096;

pub struct MapLibre {
    layers: Vec<Value>,
    sprite: Sprite,
}

impl MapLibre {
    /// `row`: of `store::Place`, where a metre of the style is a metre on the ground.
    pub fn new(style: &Style, base: Base, icons: &Icons, dictionary: &[DictionaryEntry], row: u32) -> MapLibre {
        let models: Vec<(&Tag, &Tag)> = dictionary.iter().filter_map(|entry| Some((&entry.tag, store::models(entry, dictionary).last()?.0))).collect();
        let mut rules = with_models(style.rules(), &models);
        let own_rules = rules.len();
        let is_for_any = |rule: &Rule, geometry: Geometry| rule.geometry == geometry && rule.any_of.iter().any(Vec::is_empty);
        let missing = UNKNOWN.rules().iter().filter(|unknown| !style.rules().iter().any(|rule| is_for_any(rule, unknown.geometry)));
        // a rule of the style may have kept their names, although it is no longer for any tag; "/" is in none of a style
        rules.extend(missing.cloned().map(|rule| Rule { id: format!("built-in/{}", rule.id), ..rule }));
        let mut maker = Maker { style, icons, metre: Metre { row }, rules: &rules, models: &models, layers: Vec::new(), sprite: Sprite::default() };
        maker.ground(base);
        maker.areas();
        maker.lines();
        // the first ones get the places that are left
        (own_rules..rules.len()).chain(0..own_rules).filter(|&rank| !rules[rank].hidden).for_each(|rank| maker.names(rank));
        let Maker { layers, mut sprite, .. } = maker;
        sprite.arrange();
        MapLibre { layers, sprite }
    }

    /// The whole style. `tiles`: the address of those of `TileLayers::Shapes`; `sprite`: that of the sprite, without an ending; `view`: our
    /// zoom, the latitude and the longitude to start from; `credit`: as HTML, may be empty.
    pub fn style(&self, name: &str, tiles: &str, sprite: &str, view: [f64; 3], credit: &str) -> Value {
        let mut source = json!({ "type": "vector", "tiles": [tiles], "minzoom": 0, "maxzoom": crate::TileLayers::Shapes.last_zoom() });
        if !credit.is_empty() {
            source["attribution"] = credit.into();
        }
        let [zoom, lat, lon] = view;
        let mut style = json!({ "version": 8, "name": name, "center": [lon, lat], "zoom": (zoom - 1.0).max(0.0), "sources": { SOURCE: source }, "layers": self.layers });
        if !self.sprite.names.is_empty() {
            style["sprite"] = sprite.into();
        }
        style
    }

    /// What `sprite.json` says, or `sprite@2x.json` with a scale of 2.
    pub fn sprite_index(&self, scale: u32) -> Value {
        let describe = |(name, &rank): (&String, &usize)| {
            let Picture { list, at, stretch } = &self.sprite.pictures[rank];
            let mut entry = json!({ "x": at[0] * scale, "y": at[1] * scale, "width": list.width * scale, "height": list.height * scale, "pixelRatio": scale });
            if let Some([from, to]) = stretch {
                let part = json!([[from * scale, to * scale]]);
                (entry["stretchX"], entry["stretchY"]) = (part.clone(), part);
            }
            (name.clone(), entry)
        };
        self.sprite.names.iter().map(describe).collect()
    }

    pub fn sprite_png(&self, scale: u32) -> Vec<u8> {
        let up = Affine::scale(scale as f64);
        let pictures: Vec<_> = self.sprite.pictures.iter().map(|picture| (&picture.list, up * Affine::translate((picture.at[0] as f64, picture.at[1] as f64)))).collect();
        let [width, height] = self.sprite.size.map(|side| side.max(1) * scale);
        let rgba = cpu::draw_alone(&pictures, [width, height]);
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().and_then(|mut writer| writer.write_image_data(&rgba)).expect("a complete picture, written to memory");
        file
    }
}

// ---------------- the sprite ----------------

struct Picture {
    list: DrawingList,
    at: [u32; 2],
    /// The part that is stretched, on both sides, to go around a text.
    stretch: Option<[u32; 2]>,
}

#[derive(Default)]
struct Sprite {
    pictures: Vec<Picture>,
    /// Of each picture that has room.
    names: BTreeMap<String, usize>,
    size: [u32; 2],
}

impl Sprite {
    fn add(&mut self, name: String, [width, height]: [u32; 2], ops: Vec<Op>) -> usize {
        let rank = self.pictures.len();
        self.names.insert(name, rank);
        self.pictures.push(Picture { list: DrawingList { width, height, background: [0; 3], ops }, at: [0; 2], stretch: None });
        rank
    }

    /// In rows, the highest first.
    fn arrange(&mut self) {
        let mut order: Vec<usize> = (0..self.pictures.len()).collect();
        order.sort_by_key(|&rank| Reverse(self.pictures[rank].list.height));
        let (mut x, mut y, mut row_height) = (0, 0, 0);
        for rank in order {
            let picture = &mut self.pictures[rank];
            if x + picture.list.width > SPRITE_WIDTH {
                (x, y, row_height) = (0, y + row_height, 0);
            }
            picture.at = [x, y];
            x += picture.list.width;
            row_height = row_height.max(picture.list.height);
        }
        self.size = [SPRITE_WIDTH, (y + row_height).min(SPRITE_HEIGHT)];
        self.names.retain(|_, rank| self.pictures[*rank].at[1] + self.pictures[*rank].list.height <= SPRITE_HEIGHT);
    }
}

/// An icon in the middle of a picture that holds all of it.
fn icon_picture(drawing: &Drawing, colour: Option<Rgba>, halo: Option<Rgba>, size: f64) -> ([u32; 2], Vec<Op>) {
    let bounds = drawing.0.iter().map(|path| path.0.bounding_box()).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
    let half = |from: f64, to: f64| (from.abs().max(to.abs()) * size + ICON_HALO / 2.0 + 0.5).ceil().min(LARGEST_SYMBOL * 2.0);
    let (across, down) = (half(bounds.x0, bounds.x1), half(bounds.y0, bounds.y1));
    let ops = icon_ops(drawing, &[Affine::translate((across, down)) * Affine::scale(size)], colour);
    let under = halo.map_or(Vec::new(), |halo| halo_ops(&ops, halo, ICON_HALO));
    ([2 * across as u32, 2 * down as u32], [under, ops].concat())
}

// ---------------- expressions ----------------

fn number(value: f64) -> Value {
    ((value * 1000.0).round() / 1000.0).into()
}

fn css([r, g, b, a]: Rgba) -> String {
    if a == 255 { write_rgb([r, g, b]) } else { format!("rgba({r},{g},{b},{})", (a as f64 / 2.55).round() / 100.0) }
}

/// `["all", …]` or `["any", …]`, unless there is only one.
fn joined(word: &str, mut parts: Vec<Value>) -> Value {
    if parts.len() == 1 {
        return parts.remove(0);
    }
    parts.insert(0, word.into());
    parts.into()
}

fn not(expression: Value) -> Value {
    json!(["!", expression])
}

/// The tag is there, and is not "no".
fn says_yes(key: &str) -> Value {
    json!(["!=", ["coalesce", ["get", key], "no"], "no"])
}

fn has_one_of(key: &str, values: &BTreeSet<&str>) -> Value {
    if values.contains("*") {
        return says_yes(key);
    }
    match values.first() {
        Some(only) if values.len() == 1 => json!(["==", ["get", key], only]),
        _ => json!(["match", ["get", key], values, true, false]),
    }
}

/// Fulfils all the conditions of one of these lists, none of which is empty.
fn one_of<'c>(lists: impl IntoIterator<Item = &'c Vec<Condition>>) -> Value {
    // most lists have one condition: those on the same key are looked up at once
    let mut by_key: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut others = Vec::new();
    for list in lists {
        match &list[..] {
            [only] => by_key.entry(&only.key).or_default().extend(only.values.iter().map(String::as_str)),
            several => others.push(joined("all", several.iter().map(|condition| has_one_of(&condition.key, &condition.values.iter().map(String::as_str).collect())).collect())),
        }
    }
    joined("any", by_key.iter().map(|(key, values)| has_one_of(key, values)).chain(others).collect())
}

/// Whether a shape could fulfil both lists.
fn are_compatible(a: &[Condition], b: &[Condition]) -> bool {
    let share = |a: &Condition, b: &Condition| a.values.iter().any(|value| value == "*" || b.accepts(value)) || b.values.iter().any(|value| value == "*");
    a.iter().all(|a| b.iter().all(|b| a.key != b.key || share(a, b)))
}

fn is_in(zooms: Zooms) -> Value {
    let from = json!([">=", ["zoom"], zooms.first.saturating_sub(1)]);
    if zooms.last >= LAST_ZOOM { from } else { json!(["all", from, ["<", ["zoom"], zooms.last]]) }
}

fn common(a: Zooms, b: Zooms) -> Zooms {
    Zooms { first: a.first.max(b.first), last: a.last.min(b.last) }
}

/// The zooms that some of these have, cut where one of them begins or ends.
fn intervals(zooms: impl IntoIterator<Item = Zooms>) -> Vec<Zooms> {
    let all: Vec<Zooms> = zooms.into_iter().filter(|zooms| zooms.first <= zooms.last).collect();
    let cuts: BTreeSet<u8> = all.iter().flat_map(|zooms| [zooms.first, zooms.last + 1]).collect();
    let cuts: Vec<u8> = cuts.into_iter().collect();
    cuts.windows(2).map(|ends| Zooms { first: ends[0], last: ends[1] - 1 }).filter(|part| all.iter().any(|zooms| zooms.contains(part.first))).collect()
}

/// What a metre is, at the place chosen for all.
#[derive(Clone, Copy)]
struct Metre {
    row: u32,
}

impl Metre {
    /// A size in pixels.
    fn at(self, size: &Size, zoom: u8) -> f64 {
        size.at(zoom, pixels_per_metre(zoom, self.row))
    }

    fn largest(self, size: &Size, zooms: Zooms) -> f64 {
        (zooms.first..=zooms.last).map(|zoom| self.at(size, zoom)).fold(0.0, f64::max)
    }
}

/// The zooms where one of these sizes changes; one alone if none does.
fn stops(sizes: &[&Size]) -> Vec<u8> {
    if sizes.iter().any(|size| in_metres(size)) {
        return (0..=LAST_ZOOM).chain([FAR]).collect();
    }
    let changing = || sizes.iter().filter(|size| size.0.len() > 1).flat_map(|size| size.0.iter().map(|stop| stop.zoom));
    let (first, last) = (changing().min().unwrap_or(0), changing().max().unwrap_or(0));
    (first..=last).collect()
}

fn in_metres(size: &Size) -> bool {
    size.0.iter().any(|stop| stop.unit == Unit::Metres)
}

/// An expression that goes through this value at each zoom.
fn by_zoom(sizes: &[&Size], value: impl Fn(u8) -> Value) -> Value {
    let stops = stops(sizes);
    if let [only] = stops[..] {
        return value(only);
    }
    // what is in metres doubles at each zoom
    let curve = if sizes.iter().any(|size| in_metres(size)) { json!(["exponential", 2]) } else { json!(["linear"]) };
    let mut expression = vec![Value::from("interpolate"), curve, json!(["zoom"])];
    stops.iter().for_each(|&zoom| expression.extend([(zoom as i32 - 1).into(), value(zoom)]));
    expression.into()
}

/// For what has no value in between.
fn step_by_zoom(stops: &[u8], value: impl Fn(u8) -> Value) -> Value {
    if let [only] = stops[..] {
        return value(only);
    }
    let mut expression = vec![Value::from("step"), json!(["zoom"]), value(stops[0])];
    stops[1..].iter().for_each(|&zoom| expression.extend([(zoom as i32 - 1).into(), value(zoom)]));
    expression.into()
}

// ---------------- the layers ----------------

/// The rules, with the invented tags they do not name beside those they are similar to.
fn with_models(rules: &[Rule], models: &[(&Tag, &Tag)]) -> Vec<Rule> {
    let mut made = rules.to_vec();
    for (tag, model) in models {
        let names_it = |rule: &Rule| rule.any_of.iter().flatten().any(|condition| condition.key == tag.0 && condition.values.contains(&tag.1));
        for geometry in [Geometry::Point, Geometry::Line, Geometry::Area] {
            if rules.iter().any(|rule| rule.geometry == geometry && names_it(rule)) {
                continue;
            }
            for rule in made.iter_mut().filter(|rule| rule.geometry == geometry) {
                let mut added = Vec::new();
                for list in &mut rule.any_of {
                    let Some(at) = list.iter().position(|condition| condition.key == model.0 && condition.accepts(&model.1)) else { continue };
                    if list[at].key == tag.0 {
                        if !list[at].accepts(&tag.1) {
                            list[at].values.push(tag.1.clone());
                        }
                    } else {
                        let mut like = list.clone();
                        like[at] = Condition { key: tag.0.clone(), values: vec![tag.1.clone()] };
                        added.push(like);
                    }
                }
                rule.any_of.extend(added);
            }
        }
    }
    made
}

/// Only for land and sea, which are not among the other areas.
fn is_of_ground(rule: &Rule) -> bool {
    rule.any_of.iter().all(|list| matches!(&list[..], [only] if only.key == "natural" && only.values.iter().all(|value| value == "land" || value == "sea")))
}

/// Tunnels are drawn first, bridges last.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    Under,
    Ground,
    Over,
}

/// What a layer draws.
struct Subject {
    /// Unique in the style.
    id: String,
    /// Of the tile.
    layer: &'static str,
    zooms: Zooms,
    /// Conditions to fulfil together.
    filter: Vec<Value>,
}

struct Pencil<'p> {
    colour: String,
    /// Those that `width` and `dash` depend on.
    sizes: &'p [&'p Size],
    width: &'p dyn Fn(u8) -> f64,
    /// In pixels; empty: solid.
    dash: &'p dyn Fn(u8) -> Vec<f64>,
    /// None: round, or flat for dashes.
    caps: Option<Caps>,
}

struct Maker<'a> {
    style: &'a Style,
    icons: &'a Icons,
    metre: Metre,
    /// Those of the style, then the built-in ones for any tag if it has none.
    rules: &'a [Rule],
    /// Invented tags, and the one each is similar to.
    models: &'a [(&'a Tag, &'a Tag)],
    layers: Vec<Value>,
    sprite: Sprite,
}

impl<'a> Maker<'a> {
    fn css(&self, colour: &Colour) -> String {
        css(self.style.rgba(colour))
    }

    fn add(&mut self, subject: Subject, kind: &str, layout: Value, paint: Value) {
        let Subject { id, layer, zooms, filter } = subject;
        self.add_layer(json!({ "id": id, "type": kind, "source": SOURCE, "source-layer": layer, "filter": joined("all", filter), "layout": layout, "paint": paint }), zooms);
    }

    fn add_layer(&mut self, mut layer: Value, zooms: Zooms) {
        // our zoom 0 is before the first one of MapLibre
        if zooms.first > zooms.last || zooms.last == 0 {
            return;
        }
        if zooms.first > 1 {
            layer["minzoom"] = (zooms.first - 1).into();
        }
        if zooms.last < LAST_ZOOM {
            layer["maxzoom"] = zooms.last.into();
        }
        self.layers.push(layer);
    }

    fn add_line(&mut self, subject: Subject, Pencil { colour, sizes, width, dash, caps }: Pencil) {
        let is_dashed = !dash(LAST_ZOOM).is_empty();
        let caps = match caps.unwrap_or(if is_dashed { Caps::Flat } else { Caps::Round }) {
            Caps::Round => "round",
            Caps::Flat => "butt",
            Caps::Square => "square",
        };
        let mut paint = json!({ "line-color": colour, "line-width": by_zoom(sizes, |zoom| number(width(zoom))) });
        if is_dashed {
            // counted in widths of the line; an odd number of them goes on the other way round
            let pattern = |zoom: u8| {
                let lengths = dash(zoom);
                let turns = 1 + lengths.len() % 2;
                let widths: Vec<Value> = lengths.repeat(turns).iter().map(|length| number(length / width(zoom).max(0.1))).collect();
                json!(["literal", widths])
            };
            paint["line-dasharray"] = step_by_zoom(&stops(sizes), pattern);
        }
        self.add(subject, "line", json!({ "line-cap": caps, "line-join": "round" }), paint);
    }

    /// The conditions for these rules to know a shape: neighbours of one group, in their order.
    fn known_by(&self, ranks: &[usize]) -> Value {
        let lists_of = |rule: &'a Rule| rule.any_of.iter().filter(|list| !list.is_empty());
        let geometry = self.rules[ranks[0]].geometry;
        let named: Vec<&Vec<Condition>> = ranks.iter().flat_map(|&rank| lists_of(&self.rules[rank])).collect();
        let mut ways = Vec::new();
        if !named.is_empty() {
            ways.push(one_of(named));
        }
        if ranks.iter().any(|&rank| self.rules[rank].any_of.iter().any(Vec::is_empty)) {
            // any tag, but those that a rule knows
            let known: Vec<&Vec<Condition>> = self.rules.iter().filter(|rule| rule.geometry == geometry).flat_map(lists_of).collect();
            ways.push(if known.is_empty() { true.into() } else { not(one_of(known)) });
        }
        joined("any", ways)
    }

    /// The filter of what these rules draw: what they know, unless a later rule of their group knows it.
    fn drawn_by(&self, ranks: &[usize], zooms: Zooms) -> Vec<Value> {
        let rules = self.rules;
        let mut filter = vec![self.known_by(ranks)];
        let last = &rules[ranks[ranks.len() - 1]];
        let is_for_any = |rule: &Rule| rule.any_of.iter().any(Vec::is_empty);
        let own = || ranks.iter().flat_map(move |&rank| &rules[rank].any_of).filter(|list| !list.is_empty());
        let mut always: Vec<&Vec<Condition>> = Vec::new();
        for later in rules[ranks[ranks.len() - 1] + 1..].iter().filter(|later| later.geometry == last.geometry) {
            let shared = common(zooms, later.zooms);
            if shared.first > shared.last {
                continue;
            }
            if is_for_any(later) && is_for_any(last) {
                filter.push(not(is_in(later.zooms)));
            }
            if later.group != last.group {
                continue;
            }
            let lists = later.any_of.iter().filter(|list| !list.is_empty() && own().any(|own| are_compatible(own, list)));
            if shared == zooms {
                always.extend(lists);
            } else {
                let lists: Vec<_> = lists.collect();
                if !lists.is_empty() {
                    filter.push(not(json!(["all", is_in(later.zooms), one_of(lists)])));
                }
            }
        }
        if !always.is_empty() {
            filter.push(not(one_of(always)));
        }
        filter
    }

    fn subject(&self, rank: usize, effect: &str, layer: &'static str, zooms: Zooms) -> Subject {
        let zooms = common(self.rules[rank].zooms, zooms);
        Subject { id: format!("{}/{effect}", self.rules[rank].id), layer, zooms, filter: self.drawn_by(&[rank], zooms) }
    }

    // -------- areas

    /// The colour that covers everything, land and sea, then the coast.
    fn ground(&mut self, base: Base) {
        let rules = self.rules;
        let rule_for = |natural: &str| {
            let is_meant = |rule: &&Rule| rule.geometry == Geometry::Area && rule.any_of.iter().any(|list| matches!(&list[..], [only] if only.key == "natural" && only.accepts(natural)));
            rules.iter().rfind(is_meant).filter(|rule| !rule.hidden)
        };
        let (land, sea) = (rule_for("land"), rule_for("sea"));
        self.add_layer(json!({ "id": "background", "type": "background", "paint": { "background-color": self.css(self.style.background(base)) } }), Zooms::ALL);
        let (own, other) = if base == Base::Land { (land, sea) } else { (sea, land) };
        if let Some((rule, fill)) = own.and_then(|rule| Some((rule, rule.fill.as_ref()?))) {
            self.add_layer(json!({ "id": "base", "type": "background", "paint": { "background-color": self.css(&fill.colour) } }), rule.zooms);
        }
        let fill_of = |rule: Option<&Rule>, base: Base| self.css(rule.and_then(|rule| rule.fill.as_ref()).map_or(self.style.background(base), |fill| &fill.colour));
        let colour = json!(["match", ["get", "natural"], "land", fill_of(land, Base::Land), fill_of(sea, Base::Ocean)]);
        self.add(Subject { id: "ground".into(), layer: "ground", zooms: Zooms::ALL, filter: vec![json!(["has", "natural"])] }, "fill", json!({}), json!({ "fill-color": colour }));
        // the edges of land and sea also have those of the pieces they are kept in: the line of the coast has not
        let coast = [other, own].into_iter().flatten().find_map(|rule| Some((rule, rule.outline.as_ref()?)));
        if let Some((rule, outline)) = coast {
            let metre = self.metre;
            let subject = Subject { id: "coast".into(), layer: "lines", zooms: rule.zooms, filter: vec![json!(["==", ["get", "natural"], "coastline"])] };
            let pencil = Pencil { colour: self.css(&outline.colour), sizes: &[&outline.width], width: &|zoom| metre.at(&outline.width, zoom), dash: &|_| outline.dash.clone(), caps: None };
            self.add_line(subject, pencil);
        }
    }

    fn areas(&mut self) {
        let rules = self.rules;
        let steps = drawing_steps(rules);
        let ranks: Vec<usize> = (0..rules.len()).filter(|&rank| rules[rank].geometry == Geometry::Area && !is_of_ground(&rules[rank])).collect();
        for together in ranks.chunk_by(|&a, &b| steps[a] == steps[b]) {
            let shown = || together.iter().copied().filter(move |&rank| !rules[rank].hidden);
            shown().for_each(|rank| self.area_shadow(rank));
            self.fills(together);
            shown().for_each(|rank| self.on_area(rank));
        }
    }

    fn area_shadow(&mut self, rank: usize) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        if let Some(shadow) = &rule.shadow {
            let offset = by_zoom(&[&shadow.offset], |zoom| moved(metre.at(&shadow.offset, zoom)));
            let paint = json!({ "fill-color": self.css(&shadow.colour), "fill-translate": offset, "fill-antialias": false });
            self.add(self.subject(rank, "shadow", "areas", rule.zooms), "fill", json!({}), paint);
        }
    }

    /// Those of rules that are drawn together, which come from the largest area to the smallest: in one layer for each part of the zooms.
    fn fills(&mut self, together: &[usize]) {
        let rules = self.rules;
        let fill_of = |rank: usize| rules[rank].fill.as_ref().filter(|_| !rules[rank].hidden);
        if let [rank] = *together {
            if let Some(fill) = fill_of(rank) {
                self.add(self.subject(rank, "fill", "areas", Zooms::ALL), "fill", json!({}), json!({ "fill-color": self.css(&fill.colour) }));
            }
            return;
        }
        for zooms in intervals(together.iter().map(|&rank| rules[rank].zooms)) {
            let present: Vec<usize> = together.iter().copied().filter(|&rank| rules[rank].zooms.contains(zooms.first)).collect();
            let painted: Vec<usize> = present.iter().copied().filter(|&rank| fill_of(rank).is_some()).collect();
            let Some(&first) = painted.first() else { continue };
            // the last rule that knows a shape draws it, be it with nothing
            let mut colour = vec![Value::from("case")];
            for &rank in present.iter().rev().filter(|rank| **rank >= first) {
                let paint = fill_of(rank).map_or_else(|| TRANSPARENT.to_string(), |fill| self.css(&fill.colour));
                colour.extend([self.known_by(&[rank]), paint.into()]);
            }
            colour.push(Value::from(TRANSPARENT));
            // the rules after these, in their group
            let mut filter = self.drawn_by(together, zooms);
            filter[0] = self.known_by(&painted);
            let subject = Subject { id: format!("{}/fills/{}", rules[together[0]].id, zooms.first), layer: "areas", zooms, filter };
            self.add(subject, "fill", json!({}), json!({ "fill-color": colour }));
        }
    }

    fn on_area(&mut self, rank: usize) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        if let Some(hatch) = &rule.hatch {
            // how much of the area its lines cover
            let part = |zoom: u8| (metre.at(&hatch.width, zoom) / metre.at(&hatch.spacing, zoom).max(2.0) * (1.0 + hatch.crossed as u8 as f64)).min(1.0);
            let paint = json!({ "fill-color": self.css(&hatch.colour), "fill-opacity": by_zoom(&[&hatch.width, &hatch.spacing], |zoom| number(part(zoom))), "fill-antialias": false });
            self.add(self.subject(rank, "hatch", "areas", rule.zooms), "fill", json!({}), paint);
        }
        self.pattern(rank);
        if let Some(outline) = &rule.outline {
            let pencil = Pencil { colour: self.css(&outline.colour), sizes: &[&outline.width], width: &|zoom| metre.at(&outline.width, zoom), dash: &|_| outline.dash.clone(), caps: None };
            self.add_line(self.subject(rank, "outline", "areas", rule.zooms), pencil);
        }
    }

    fn pattern(&mut self, rank: usize) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        let Some(pattern) = &rule.pattern else { return };
        let Some(drawing) = self.icons.get(&pattern.icon) else { return };
        // too small to be seen before
        let Some(first) = (rule.zooms.first..=rule.zooms.last).find(|&zoom| metre.at(&pattern.size, zoom) >= 1.0) else { return };
        let zooms: Vec<u8> = std::iter::once(first).chain(stops(&[&pattern.size, &pattern.spacing]).into_iter().filter(|&zoom| zoom > first && zoom <= rule.zooms.last)).collect();
        let colour = self.style.rgba(&pattern.colour);
        let name = |zoom: u8| format!("{}/pattern/{zoom}", rule.id);
        for &zoom in &zooms {
            let (size, spacing) = (metre.at(&pattern.size, zoom).min(LARGEST_SYMBOL), metre.at(&pattern.spacing, zoom).clamp(4.0, 2.0 * LARGEST_SYMBOL));
            // two rows, the second one shifted by half
            let sides = [spacing, 1.5 * spacing].map(f64::round);
            let places = [0.25, 0.75].map(|part| Affine::translate((sides[0] * part, sides[1] * part)) * Affine::scale(size));
            self.sprite.add(name(zoom), sides.map(|side| side as u32), icon_ops(&drawing, &places, Some(colour)));
        }
        let subject = self.subject(rank, "pattern", "areas", Zooms { first, ..Zooms::ALL });
        self.add(subject, "fill", json!({}), json!({ "fill-pattern": step_by_zoom(&zooms, |zoom| name(zoom).into()) }));
    }

    // -------- lines

    fn lines(&mut self) {
        let rules = self.rules;
        let ranks: Vec<usize> = (0..rules.len()).filter(|&rank| rules[rank].geometry == Geometry::Line && !rules[rank].hidden).collect();
        for level in [Level::Under, Level::Ground, Level::Over] {
            let here = || ranks.iter().copied().filter(move |&rank| level == Level::Ground || has_levels(&rules[rank]));
            // all the edges, then all the insides: roads open into each other
            here().for_each(|rank| self.line_shadow(rank, level));
            here().for_each(|rank| self.line_outline(rank, level));
            here().for_each(|rank| self.line(rank, level));
        }
    }

    fn on_line(&self, rank: usize, effect: &str, level: Level) -> Subject {
        let mut subject = self.subject(rank, effect, "lines", Zooms::ALL);
        if has_levels(&self.rules[rank]) {
            let (is_over, is_under) = (says_yes("bridge"), json!(["any", says_yes("tunnel"), says_yes("covered")]));
            subject.filter.push(match level {
                Level::Under => json!(["all", is_under, not(is_over)]),
                Level::Ground => json!(["==", is_over, is_under]),
                Level::Over => json!(["all", is_over, not(is_under)]),
            });
        }
        subject.id += ["/tunnel", "", "/bridge"][level as usize];
        subject
    }

    fn line_shadow(&mut self, rank: usize, level: Level) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        let (Some(shadow), Some(line)) = (&rule.shadow, &rule.line) else { return };
        let mut paint = json!({ "line-color": self.css(&shadow.colour), "line-translate": by_zoom(&[&shadow.offset], |zoom| moved(metre.at(&shadow.offset, zoom))) });
        paint["line-width"] = match &rule.outline {
            Some(outline) => by_zoom(&[&line.width, &outline.width], |zoom| number(metre.at(&line.width, zoom) + 2.0 * metre.at(&outline.width, zoom))),
            None => by_zoom(&[&line.width], |zoom| number(metre.at(&line.width, zoom))),
        };
        self.add(self.on_line(rank, "shadow", level), "line", json!({ "line-cap": "round", "line-join": "round" }), paint);
    }

    fn line_outline(&mut self, rank: usize, level: Level) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        let (Some(outline), Some(line)) = (&rule.outline, &rule.line) else { return };
        let edges = if level == Level::Over { 2.4 } else { 2.0 };
        let width = |zoom: u8| {
            let inside = metre.at(&line.width, zoom);
            // around a thin line, it would be all one sees
            if inside > 1.2 { inside + edges * metre.at(&outline.width, zoom) } else { 0.0 }
        };
        let [r, g, b, a] = self.style.rgba(&outline.colour);
        let darker = |channel: u8| (channel as f64 * 0.62) as u8;
        let (colour, dash, caps) = match level {
            Level::Under => ([r, g, b, a], vec![4.0, 3.0], Some(Caps::Flat)),
            Level::Ground => ([r, g, b, a], outline.dash.clone(), None),
            Level::Over => ([darker(r), darker(g), darker(b), a], Vec::new(), Some(Caps::Flat)),
        };
        self.add_line(self.on_line(rank, "outline", level), Pencil { colour: css(colour), sizes: &[&line.width, &outline.width], width: &width, dash: &|_| dash.clone(), caps });
    }

    /// The colour of what is on a line: seen through the ground in a tunnel.
    fn seen(&self, rule: &Rule, colour: &Colour, level: Level) -> Rgba {
        let [r, g, b, a] = self.style.rgba(colour);
        if level != Level::Under {
            return [r, g, b, a];
        }
        if rule.outline.is_none() {
            return [r, g, b, (a as f64 * 0.4).round() as u8];
        }
        let [ground_r, ground_g, ground_b, _] = self.style.rgba(&self.style.land);
        let mix = |own: u8, ground: u8| ((own as u16 * 2 + ground as u16 * 3) / 5) as u8;
        [mix(r, ground_r), mix(g, ground_g), mix(b, ground_b), a]
    }

    fn line(&mut self, rank: usize, level: Level) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        if let Some(line) = &rule.line {
            let pencil = Pencil { colour: css(self.seen(rule, &line.colour, level)), sizes: &[&line.width], width: &|zoom| metre.at(&line.width, zoom), dash: &|_| line.dash.clone(), caps: line.caps };
            self.add_line(self.on_line(rank, "line", level), pencil);
        }
        if let Some(centre) = &rule.centre {
            let pencil = Pencil { colour: css(self.seen(rule, &centre.colour, level)), sizes: &[&centre.width], width: &|zoom| metre.at(&centre.width, zoom), dash: &|_| centre.dash.clone(), caps: None };
            self.add_line(self.on_line(rank, "centre", level), pencil);
        }
        if let Some(ticks) = &rule.ticks {
            // a very short dash of a very wide line
            let dash = |zoom: u8| {
                let width = metre.at(&ticks.width, zoom);
                vec![width, (metre.at(&ticks.spacing, zoom) - width).max(1.0)]
            };
            let sizes = [&ticks.length, &ticks.width, &ticks.spacing];
            let pencil = Pencil { colour: css(self.seen(rule, &ticks.colour, level)), sizes: &sizes, width: &|zoom| metre.at(&ticks.length, zoom), dash: &dash, caps: Some(Caps::Flat) };
            self.add_line(self.on_line(rank, "ticks", level), pencil);
        }
        if let Some(symbols) = &rule.symbols
            && let Some(drawing) = self.icons.get(&symbols.icon)
        {
            let colour = self.seen(rule, &symbols.colour, level);
            self.along(self.on_line(rank, "symbols", level), &drawing, colour, &symbols.size, &symbols.spacing, 0.into());
        }
        if let Some(arrows) = &rule.arrows
            && let Some(drawing) = self.icons.get("shape/arrow")
        {
            let mut subject = self.on_line(rank, "arrows", level);
            subject.filter.push(json!(["match", ["get", "oneway"], ["yes", "1", "true", "-1", "reverse"], true, false]));
            let turn = json!(["match", ["get", "oneway"], ["-1", "reverse"], 180, 0]);
            self.along(subject, &drawing, self.seen(rule, &arrows.colour, level), &arrows.size, &arrows.spacing, turn);
        }
    }

    /// Symbols that follow a line, and never leave their place to a name.
    fn along(&mut self, subject: Subject, drawing: &Drawing, colour: Rgba, size: &Size, spacing: &Size, turn: Value) {
        let metre = self.metre;
        let largest = metre.largest(size, subject.zooms).clamp(1.0, LARGEST_SYMBOL);
        let (sides, ops) = icon_picture(drawing, Some(colour), None, largest);
        self.sprite.add(subject.id.clone(), sides, ops);
        let layout = json!({
            "symbol-placement": "line",
            "symbol-spacing": by_zoom(&[spacing], |zoom| number(metre.at(spacing, zoom).max(4.0))),
            "icon-image": subject.id,
            "icon-size": by_zoom(&[size], |zoom| number(metre.at(size, zoom) / largest)),
            "icon-rotate": turn,
            "icon-allow-overlap": true,
            "icon-ignore-placement": true,
        });
        self.add(subject, "symbol", layout, json!({}));
    }

    // -------- names and icons

    fn names(&mut self, rank: usize) {
        let rule = &self.rules[rank];
        if let Some(shield) = rule.shield.as_ref().filter(|_| rule.geometry == Geometry::Line) {
            self.shield(rank, shield);
        }
        let label = rule.label.as_ref();
        let is_along = rule.geometry == Geometry::Line && label.is_some_and(|label| label.place == Place::Along);
        if let Some(label) = label.filter(|_| is_along) {
            let mut subject = self.subject(rank, "label", "lines", label.zooms);
            subject.filter.push(json!(["has", label.tag]));
            let (mut layout, paint) = self.text(label);
            layout["symbol-placement"] = "line".into();
            layout["symbol-spacing"] = by_zoom(&[&label.every], |zoom| number(self.metre.at(&label.every, zoom).max(1.0)));
            self.add(subject, "symbol", layout, paint);
        }
        let label = label.filter(|_| !is_along);
        let icon = rule.icon.as_ref().and_then(|icon| Some((icon, self.icon_image(rule, icon)?)));
        let parts = [icon.as_ref().map(|icon| icon.0.zooms), label.map(|label| label.zooms)];
        for zooms in intervals(parts.into_iter().flatten().map(|zooms| common(zooms, rule.zooms))) {
            let icon = icon.as_ref().filter(|icon| icon.0.zooms.contains(zooms.first));
            self.spot(rank, zooms, icon, label.filter(|label| label.zooms.contains(zooms.first)));
        }
    }

    /// The icon of a point or an area, with its name around it, or one of the two.
    fn spot(&mut self, rank: usize, zooms: Zooms, icon: Option<&(&Icon, (Value, f64))>, label: Option<&Label>) {
        let (rule, metre) = (&self.rules[rank], self.metre);
        let layer = ["points", "lines", "middles"][rule.geometry as usize];
        let mut subject = self.subject(rank, &format!("spot/{}", zooms.first), layer, zooms);
        let (mut layout, paint) = label.map_or((json!({}), json!({})), |label| self.text(label));
        if rule.geometry == Geometry::Line {
            layout["symbol-placement"] = "line-center".into();
        }
        if rule.group == Group::Places {
            // the largest towns first
            layout["symbol-sort-key"] = json!(["-", ["to-number", ["get", "population"], 0]]);
        }
        if let Some((icon, (image, largest))) = icon {
            layout["icon-image"] = image.clone();
            layout["icon-size"] = by_zoom(&[&icon.size], |zoom| number(metre.at(&icon.size, zoom) / largest));
            if let Some(label) = label {
                // under, above, right, left
                layout["text-variable-anchor"] = json!(["top", "bottom", "left", "right"]);
                layout["text-radial-offset"] = by_zoom(&[&icon.size, &label.size], |zoom| number((metre.at(&icon.size, zoom) / 2.0 + 1.5) / metre.at(&label.size, zoom).max(1.0)));
                layout["text-justify"] = "auto".into();
                layout["text-optional"] = true.into();
            }
        } else if let Some(label) = label {
            subject.filter.push(json!(["has", label.tag]));
        }
        self.add(subject, "symbol", layout, paint);
    }

    /// The layout and the paint of a name.
    fn text(&self, label: &Label) -> (Value, Value) {
        let metre = self.metre;
        let name = json!(["get", label.tag]);
        let mut layout = json!({
            "text-field": if label.capitals { json!(["upcase", ["coalesce", name, ""]]) } else { name },
            "text-font": self.fonts(if label.fonts.is_empty() { &self.style.fonts } else { &label.fonts }, label.bold, label.italic),
            "text-size": by_zoom(&[&label.size], |zoom| number(metre.at(&label.size, zoom))),
            // for a name on one line, a width that none has
            "text-max-width": if label.wrap > 0.0 { label.wrap } else { 1000.0 },
            "text-line-height": 1.15,
        });
        if label.spacing != Size::pixels(0.0) {
            layout["text-letter-spacing"] = by_zoom(&[&label.spacing, &label.size], |zoom| number(metre.at(&label.spacing, zoom) / metre.at(&label.size, zoom).max(1.0)));
        }
        let mut paint = json!({ "text-color": self.css(&label.colour) });
        if let Some(halo) = &label.halo {
            paint["text-halo-color"] = self.css(halo).into();
            paint["text-halo-width"] = label.halo_width.into();
        }
        (layout, paint)
    }

    /// Without `glyphs`, these are families of CSS, tried one after the other; MapLibre reads the weight and the slant in the first name.
    fn fonts(&self, families: &[String], is_bold: bool, is_italic: bool) -> Vec<String> {
        let first = families.first().map_or("Noto Sans", String::as_str);
        let mut fonts = vec![format!("{first}{}{}", if is_bold { " Bold" } else { "" }, if is_italic { " Italic" } else { "" })];
        if is_bold || is_italic {
            fonts.push(first.to_string());
        }
        fonts.extend(families.iter().skip(1).cloned());
        if first.contains("Serif") {
            fonts.push("serif".into());
        }
        fonts
    }

    /// A road number in a box that is stretched around it.
    fn shield(&mut self, rank: usize, shield: &Shield) {
        let metre = self.metre;
        let mut subject = self.subject(rank, "shield", "lines", shield.zooms);
        let size = metre.largest(&shield.size, subject.zooms).clamp(1.0, LARGEST_SYMBOL / 2.0);
        let corner = (size * 0.25).ceil();
        let side = 2.0 * corner + 6.0;
        let board = Arc::new(RoundedRect::from_rect(Rect::from_center_size(Point::new(side / 2.0, side / 2.0), (side - 1.0, side - 1.0)), size * 0.25).to_path(0.05));
        let mut ops = vec![Op::Fill { path: board.clone(), colour: self.style.rgba(&shield.fill), even_odd: false }];
        ops.extend(shield.outline.as_ref().map(|outline| Op::Line { path: board, colour: self.style.rgba(outline), stroke: Stroke::solid(1.0) }));
        let picture = self.sprite.add(subject.id.clone(), [side as u32; 2], ops);
        self.sprite.pictures[picture].stretch = Some([corner as u32 + 1, corner as u32 + 5]);
        let [above, beside] = [0.15, 0.42].map(|part| number(size * part));
        let layout = json!({
            "symbol-placement": "line",
            "symbol-spacing": by_zoom(&[&shield.every], |zoom| number(metre.at(&shield.every, zoom).max(1.0))),
            // the first of several numbers
            "text-field": ["let", "numbers", ["to-string", ["get", shield.tag]], ["slice", ["var", "numbers"], 0, ["case", ["in", ";", ["var", "numbers"]], ["index-of", ";", ["var", "numbers"]], ["length", ["var", "numbers"]]]]],
            "text-font": self.fonts(&self.style.fonts, true, false),
            "text-size": by_zoom(&[&shield.size], |zoom| number(metre.at(&shield.size, zoom))),
            "text-line-height": 1.15,
            "text-rotation-alignment": "viewport",
            "icon-rotation-alignment": "viewport",
            "icon-image": subject.id,
            "icon-text-fit": "both",
            "icon-text-fit-padding": [above, beside, above, beside],
        });
        subject.filter.push(json!(["has", shield.tag]));
        self.add(subject, "symbol", layout, json!({ "text-color": self.css(&shield.colour) }));
    }

    /// Puts what an icon needs in the sprite. Gives the expression that names the picture for a shape, and the size it was drawn at. None: a
    /// symbol that is not there.
    fn icon_image(&mut self, rule: &Rule, icon: &Icon) -> Option<(Value, f64)> {
        let size = self.metre.largest(&icon.size, common(icon.zooms, rule.zooms)).clamp(1.0, LARGEST_SYMBOL);
        let (colour, halo) = (icon.colour.as_ref().map(|colour| self.style.rgba(colour)), icon.halo.as_ref().map(|halo| self.style.rgba(halo)));
        let mut add = |name: String, icon: &str, size: f64| {
            let drawing = self.icons.get(icon)?;
            let (sides, ops) = icon_picture(&drawing, colour, halo, size);
            Some(self.sprite.add(name, sides, ops))
        };
        if icon.name != "auto" {
            let name = format!("{}/icon", rule.id);
            add(name.clone(), &icon.name, size)?;
            return Some((name.into(), size));
        }
        let may_have = |key: &str, value: &str| rule.any_of.iter().flatten().any(|condition| condition.key == key && condition.accepts(value));
        // tag -> its icon; the later ones do not replace the first
        let mut tags: BTreeMap<(&str, &str), &str> = BTreeMap::new();
        let named = |name: &'a str| Some((name.split_once('/')?, name));
        let icons = self.icons;
        let aliases = ALIASES.iter().filter_map(|(alias, name)| Some((alias.split_once('/')?, *name)));
        for ((key, value), name) in icons.names().filter_map(named).chain(aliases) {
            if may_have(key, value) {
                tags.entry((key, value)).or_insert(name);
            }
        }
        for (tag, model) in self.models {
            if may_have(&tag.0, &tag.1)
                && let Some(&name) = tags.get(&(model.0.as_str(), model.1.as_str()))
            {
                tags.entry((tag.0.as_str(), tag.1.as_str())).or_insert(name);
            }
        }
        // by key, the values that have a picture
        let mut drawn: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for ((key, value), icon) in &tags {
            if add(format!("{}/{key}/{value}", rule.id), *icon, size).is_some() {
                drawn.entry(*key).or_default().insert(*value);
            }
        }
        // only pictures that are there are named: MapLibre complains of the others, even when it finds one after them
        let mut choices = vec![Value::from("case")];
        if may_have("amenity", "place_of_worship") {
            let mut religions = BTreeSet::new();
            for (_, religion) in icons.names().filter_map(|name| name.split_once('/')).filter(|tag| tag.0 == "religion") {
                if add(format!("{}/place_of_worship/{religion}", rule.id), &format!("religion/{religion}"), size).is_some() {
                    religions.insert(religion);
                }
            }
            if !religions.is_empty() {
                choices.push(json!(["all", ["==", ["get", "amenity"], "place_of_worship"], has_one_of("religion", &religions)]));
                choices.push(json!(["concat", format!("{}/place_of_worship/", rule.id), ["get", "religion"]]));
            }
        }
        let usual_first = KEYS.into_iter().filter(|key| drawn.contains_key(key));
        for key in usual_first.chain(drawn.keys().copied().filter(|key| !KEYS.contains(key))) {
            choices.push(has_one_of(key, &drawn[key]));
            choices.push(json!(["concat", format!("{}/{key}/", rule.id), ["get", key]]));
        }
        // a point without any would be left out of the map; an area has none, which an empty name says
        let dot = format!("{}/dot", rule.id);
        let last = if rule.geometry == Geometry::Point && add(dot.clone(), "shape/dot", size * 0.4).is_some() { dot } else { String::new() };
        if choices.len() == 1 {
            return (!last.is_empty()).then(|| (last.into(), size));
        }
        choices.push(last.into());
        Some((choices.into(), size))
    }
}

/// `[across, down]`, for a shadow.
fn moved(offset: f64) -> Value {
    json!(["literal", [number(offset), number(offset)]])
}

/// Whether bridges and tunnels are told apart: those of a border are not.
fn has_levels(rule: &Rule) -> bool {
    matches!(rule.group, Group::Water | Group::Roads | Group::Rail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::SHAPE_LAYERS;
    use store::{project, Kind, Shape};

    /// What MapLibre makes of an expression for these tags.
    fn value(expression: &Value, tags: &[(&str, &str)], zoom: f64) -> Value {
        let Some(parts) = expression.as_array() else { return expression.clone() };
        let of = |at: usize| value(&parts[at], tags, zoom);
        let is = |at: usize| of(at) == true;
        let tag = || tags.iter().find(|tag| parts[1] == tag.0);
        match parts[0].as_str().unwrap() {
            "all" => (1..parts.len()).all(is).into(),
            "any" => (1..parts.len()).any(is).into(),
            "!" => (!is(1)).into(),
            "==" => (of(1) == of(2)).into(),
            "!=" => (of(1) != of(2)).into(),
            ">=" => (of(1).as_f64() >= of(2).as_f64()).into(),
            "<" => (of(1).as_f64() < of(2).as_f64()).into(),
            "zoom" => zoom.into(),
            "get" => tag().map_or(Value::Null, |tag| tag.1.into()),
            "has" => tag().is_some().into(),
            "concat" => (1..parts.len()).map(|at| of(at).as_str().unwrap_or_default().to_string()).collect::<String>().into(),
            "coalesce" => (1..parts.len()).map(of).find(|value| !value.is_null()).unwrap_or_default(),
            "match" => of(if parts[2].as_array().unwrap().contains(&of(1)) { 3 } else { 4 }),
            "case" => of((1..parts.len() - 1).step_by(2).find(|&at| is(at)).map_or(parts.len() - 1, |at| at + 1)),
            other => panic!("{other} is not known here"),
        }
    }

    fn made(style: &Style, dictionary: &[DictionaryEntry]) -> MapLibre {
        MapLibre::new(style, Base::Ocean, &Icons::default(), dictionary, project(0, 0)[1])
    }

    /// The layers that draw a shape at one of our zooms.
    fn drawing<'m>(made: &'m MapLibre, tile_layer: &str, tags: &[(&str, &str)], zoom: u8) -> Vec<&'m Value> {
        let zoom = zoom as f64 - 1.0;
        let is_shown = |layer: &&Value| layer["source-layer"] == tile_layer && layer["minzoom"].as_f64().unwrap_or(0.0) <= zoom && layer["maxzoom"].as_f64().unwrap_or(99.0) > zoom;
        made.layers.iter().filter(is_shown).filter(|layer| value(&layer["filter"], tags, zoom) == true).collect()
    }

    /// The rule of a layer, and which of its effects this is.
    fn origin(layer: &Value) -> (&str, &str) {
        let mut parts = layer["id"].as_str().unwrap().split('/');
        (parts.next().unwrap(), parts.next().unwrap_or_default())
    }

    #[test]
    fn filters_choose_the_rules_the_style_chooses() {
        let shapes: [(Geometry, &[&[(&str, &str)]]); 3] = [
            (
                Geometry::Line,
                &[
                    &[("highway", "motorway")],
                    &[("highway", "motorway"), ("bridge", "yes")],
                    &[("highway", "residential"), ("tunnel", "yes")],
                    &[("highway", "proposed")],
                    &[("highway", "of_dragons")],
                    &[("railway", "rail")],
                    &[("railway", "rail"), ("service", "yard")],
                    &[("waterway", "river"), ("admin_level", "2")],
                    &[("highway", "primary"), ("railway", "tram")],
                    &[("man_made", "pipeline"), ("location", "underground")],
                    &[("natural", "coastline")],
                    &[("magic", "yes")],
                ],
            ),
            (
                Geometry::Area,
                &[
                    &[("building", "yes")],
                    &[("building", "church")],
                    &[("building", "yes"), ("shop", "bakery")],
                    &[("natural", "glacier")],
                    &[("landuse", "forest"), ("leisure", "pitch")],
                    &[("boundary", "national_park")],
                    &[("magic", "yes")],
                ],
            ),
            (
                Geometry::Point,
                &[&[("place", "city")], &[("amenity", "pub")], &[("shop", "bakery"), ("tourism", "hotel")], &[("highway", "crossing")], &[("natural", "peak")], &[("magic", "yes")]],
            ),
        ];
        for (_, style) in crate::built_in_styles() {
            let made = made(&style, &[]);
            for (geometry, samples) in shapes {
                let (tile_layer, effect) = (SHAPE_LAYERS[geometry as usize], ["spot", "line", "outline"][geometry as usize]);
                for tags in samples {
                    let tags = [&[("name", "Ys")][..], *tags].concat();
                    let shape = Shape { kind: Kind::Way, id: 1, geometry, tags: tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect(), models: vec![], parts: vec![] };
                    for zoom in 1..=LAST_ZOOM {
                        let has_effect = |rule: &&Rule| match geometry {
                            Geometry::Line => rule.line.is_some(),
                            Geometry::Area => rule.outline.is_some(),
                            Geometry::Point => rule.icon.as_ref().is_some_and(|icon| icon.zooms.contains(zoom)) || rule.label.as_ref().is_some_and(|label| label.zooms.contains(zoom)),
                        };
                        let expected: BTreeSet<&str> = style.rules_for(&shape, zoom).into_iter().filter(has_effect).map(|rule| rule.id.as_str()).collect();
                        let found: Vec<&str> = drawing(&made, tile_layer, &tags, zoom).into_iter().map(origin).filter(|origin| origin.1 == effect).map(|origin| origin.0).collect();
                        assert!(found.len() == expected.len() && found.iter().all(|id| expected.contains(id)), "{}, {tags:?} at {zoom}: {found:?}, not {expected:?}", style.name);
                    }
                }
            }
        }
    }

    #[test]
    fn the_last_rule_paints_the_ground() {
        let style = Style::atlas();
        let made = made(&style, &[]);
        let colour = |tags: &[(&str, &str)], zoom: u8| {
            let fills: Vec<&Value> = drawing(&made, "areas", tags, zoom).into_iter().filter(|layer| layer["paint"].get("fill-color").is_some()).collect();
            assert!(fills.len() < 2, "{fills:?}");
            fills.first().map(|layer| value(&layer["paint"]["fill-color"], tags, 0.0).as_str().unwrap().to_string())
        };
        let named = |name: &str| Some(css(style.rgba(&Colour::named(name))));
        assert_eq!(colour(&[("landuse", "residential")], 12), named("residential"));
        assert_eq!(colour(&[("landuse", "residential"), ("natural", "wood")], 12), named("forest"));
        assert_eq!(colour(&[("landuse", "residential"), ("leisure", "park")], 9), named("residential"), "parks come at zoom 10");
        assert_eq!(colour(&[("leisure", "playground")], 12), None);
    }

    #[test]
    fn an_invented_tag_is_drawn_like_the_one_it_is_similar_to() {
        let entry = |tag: (&str, &str), like: (&str, &str)| DictionaryEntry { similar_to: Some((like.0.into(), like.1.into())), ..DictionaryEntry::new((tag.0.into(), tag.1.into()), Geometry::Line) };
        let dictionary = [entry(("highway", "canal_street"), ("highway", "residential")), entry(("crystal", "row"), ("waterway", "river")), entry(("highway", "steps"), ("highway", "motorway"))];
        let made = made(&Style::atlas(), &dictionary);
        let rule = |tags: &[(&str, &str)]| drawing(&made, "lines", tags, 16).into_iter().map(origin).filter(|origin| origin.1 == "line").map(|origin| origin.0.to_string()).collect::<Vec<_>>();
        assert_eq!((rule(&[("highway", "canal_street")]), rule(&[("crystal", "row")])), (vec!["residential-road".to_string()], vec!["river".to_string()]));
        // the style names it
        assert_eq!(rule(&[("highway", "steps")]), ["steps"]);
    }

    #[test]
    fn everything_a_style_names_is_there() {
        for (_, style) in crate::built_in_styles() {
            let made = made(&style, &[]);
            let whole = made.style("W", "http://h/{z}/{x}/{y}.mvt", "http://h/sprite", [5.0, 1.0, 2.0], "");
            let layers = whole["layers"].as_array().unwrap();
            let ids: BTreeSet<&str> = layers.iter().map(|layer| layer["id"].as_str().unwrap()).collect();
            assert!(ids.len() == layers.len() && layers.len() > 50, "{}: {} layers, {} names", style.name, layers.len(), ids.len());
            let sprite = made.sprite_index(1);
            for layer in layers {
                assert!(["background", "fill", "line", "symbol"].iter().any(|kind| layer["type"] == *kind));
                assert!(layer["type"] == "background" || layer["source"] == SOURCE && SHAPE_LAYERS.iter().any(|known| layer["source-layer"] == *known), "{layer}");
                assert!(layer["minzoom"].as_u64().unwrap_or(0) < layer["maxzoom"].as_u64().unwrap_or(24), "{layer}");
                let image = &layer["layout"]["icon-image"];
                assert!(!image.is_string() || sprite.get(image.as_str().unwrap()).is_some(), "{image}");
            }
            let png = made.sprite_png(2);
            let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as u64;
            let ends = |place: &str, size: &str| sprite.as_object().unwrap().values().map(|entry| entry[place].as_u64().unwrap() + entry[size].as_u64().unwrap()).max().unwrap();
            assert!(sprite.get("food/amenity/pub").is_some() || style.name != "Atlas");
            assert!(ends("x", "width") * 2 <= side(16) && ends("y", "height") * 2 <= side(20), "{}", style.name);
        }
    }

    #[test]
    fn a_rule_that_is_no_longer_for_any_tag_leaves_its_name_to_no_other() {
        for (_, mut style) in crate::built_in_styles() {
            for rule in style.rules_mut().iter_mut().filter(|rule| rule.any_of.iter().any(Vec::is_empty)) {
                rule.any_of = vec![vec![Condition { key: "crystal".into(), values: vec!["*".into()] }]];
            }
            let made = made(&style, &[]);
            let ids: BTreeSet<&str> = made.layers.iter().map(|layer| layer["id"].as_str().unwrap()).collect();
            assert_eq!(ids.len(), made.layers.len(), "{}", style.name);
            // what nothing knows is still drawn
            let lines = |tags: &[(&str, &str)]| drawing(&made, "lines", tags, 16).into_iter().map(|layer| layer["id"].as_str().unwrap()).filter(|id| id.ends_with("/line")).collect::<Vec<_>>();
            assert_eq!((lines(&[("crystal", "row")]), lines(&[("magic", "yes")])), (vec!["unknown-line/line"], vec!["built-in/unknown-line/line"]), "{}", style.name);
        }
    }

    #[test]
    fn a_symbol_is_only_asked_for_when_it_is_there() {
        let made = made(&Style::atlas(), &[]);
        let sprite = made.sprite_index(1);
        let icon = |tile_layer: &str, tags: &[(&str, &str)]| {
            let shown = drawing(&made, tile_layer, tags, 19).into_iter().map(|layer| &layer["layout"]["icon-image"]).find(|image| !image.is_null());
            let name = value(shown.unwrap(), tags, 0.0).as_str().unwrap().to_string();
            assert!(name.is_empty() || sprite.get(&name).is_some(), "{name}");
            name
        };
        assert_eq!(icon("points", &[("amenity", "pub")]), "food/amenity/pub");
        assert_eq!(icon("points", &[("shop", "books")]), "shop-point/shop/books", "the picture of another tag");
        assert_eq!(icon("points", &[("shop", "of_dragons")]), "shop-point/dot");
        assert_eq!(icon("points", &[("amenity", "place_of_worship"), ("religion", "muslim")]), "civic/place_of_worship/muslim");
        assert_eq!(icon("middles", &[("building", "church")]), "");
        assert_eq!(icon("middles", &[("building", "yes"), ("shop", "bakery")]), "building-shop/shop/bakery");
    }

    #[test]
    fn sizes_are_those_of_the_next_zoom() {
        let width = |line: &str| {
            let (style, errors) = Style::parse(&format!("rule r R\n  for line highway=*\n  line #123456, {line}"));
            assert!(errors.is_empty(), "{errors:?}");
            made(&style, &[]).layers.iter().find(|layer| layer["id"] == "r/line").unwrap()["paint"].clone()
        };
        assert_eq!(width("width 3, dash 6 2")["line-width"], 3.0);
        assert_eq!(width("width 3, dash 6 2")["line-dasharray"], json!(["literal", [2.0, 0.667]]));
        assert_eq!(width("width 9:1 11:4")["line-width"], json!(["interpolate", ["linear"], ["zoom"], 8, 1.0, 9, 2.0, 10, 4.0]));
        // 12 m on the equator, where a pixel of our zoom 16 is 2.389 m
        let metres = width("width 12m")["line-width"].clone();
        let at = |zoom: i32| {
            let place = metres.as_array().unwrap().iter().position(|part| *part == zoom - 1).unwrap();
            metres[place + 1].as_f64().unwrap()
        };
        assert_eq!(metres[1], json!(["exponential", 2]));
        assert!((at(16) - 12.0 / 2.389).abs() < 0.01 && (at(24) / at(16) - 256.0).abs() < 0.5, "{metres}");
    }
}
