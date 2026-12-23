//! Vector tiles (Mapbox Vector Tile 2.1), for MapLibre, QGIS and others that draw by themselves: the shapes of the world in one
//! layer per subject, with all their tags. An invented tag keeps its own name, in the layer of the one it is similar to.
//!
//! `TileLayers` tells the other ways to sort the same shapes.

mod shortbread;

use crate::draw::is_ground;
use crate::geometry::{bounds, cut_ring, inside, middle, spans};
use kurbo::{Point, Rect};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use store::protobuf::{zigzag, Message};
use store::{is_known, names_things, units_per_pixel, Base, Db, Frame, Geometry, Place, Revision, Shape, LAST_ZOOM};

/// What the layers of a tile are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TileLayers {
    /// One per subject, with all the tags.
    Subjects,
    /// Points, lines and areas, with all the tags: for a style made from one of ours, see `maplibre`. Such a style sorts by tags, and an
    /// object that is several things must be in one place only.
    Shapes,
    /// Those of Shortbread 1.0, with its words, for the many styles made for it.
    Shortbread,
}

impl TileLayers {
    fn names(self) -> &'static [&'static str] {
        match self {
            TileLayers::Subjects => &LAYERS,
            TileLayers::Shapes => &SHAPE_LAYERS,
            TileLayers::Shortbread => &shortbread::LAYERS,
        }
    }

    /// Programs enlarge the tiles of this one for the next zooms.
    pub fn last_zoom(self) -> u8 {
        match self {
            TileLayers::Subjects => LAST_ZOOM,
            // these hold what shows one zoom later
            TileLayers::Shapes => LAST_ZOOM - 1,
            TileLayers::Shortbread => 14,
        }
    }

    /// The zoom whose shapes go in a tile. MapLibre draws a tile on 512 pixels, where ours have 256: what it shows at a zoom is what we
    /// show at the next one.
    pub(crate) fn zoom_to_read(self, zoom: u8) -> u8 {
        match self {
            TileLayers::Subjects => zoom,
            TileLayers::Shortbread if zoom >= self.last_zoom() => LAST_ZOOM,
            _ => (zoom + 1).min(LAST_ZOOM),
        }
    }
}

/// Units on the side of a tile.
const EXTENT: f64 = 4096.0;
/// What a tile holds beyond its sides, in the same units: half the width of a road.
const BUFFER: f64 = 64.0;

const LAYERS: [&str; 9] = ["water", "land", "buildings", "roads", "rail", "boundaries", "places", "points_of_interest", "invented_tags"];
/// The first three as in `Geometry`. `ground` is land and sea, in the order to paint them; `middles` has a point for each area, where its
/// name or its icon goes.
pub(crate) const SHAPE_LAYERS: [&str; 5] = ["points", "lines", "areas", "ground", "middles"];
const GROUND: usize = 3;
const MIDDLES: usize = 4;
const BOUNDARIES: usize = 5;
const INVENTED: usize = 8;

/// The layer of each key, the most telling first: a school that is a building is a building.
const LAYER_OF_KEY: &[(&str, usize)] = &[
    ("building", 2),
    ("building:part", 2),
    ("highway", 3),
    ("route", 3),
    ("railway", 4),
    ("aerialway", 4),
    ("aeroway", 4),
    ("power", 4),
    ("waterway", 0),
    ("water", 0),
    ("natural", 1),
    ("place", 6),
    ("amenity", 7),
    ("shop", 7),
    ("tourism", 7),
    ("historic", 7),
    ("leisure", 1),
    ("landuse", 1),
    ("barrier", 2),
];

const WATER: [(&str, &str); 11] = [
    ("natural", "sea"),
    ("natural", "water"),
    ("natural", "coastline"),
    ("natural", "wetland"),
    ("natural", "bay"),
    ("natural", "strait"),
    ("natural", "spring"),
    ("landuse", "reservoir"),
    ("landuse", "basin"),
    ("landuse", "salt_pond"),
    ("leisure", "swimming_pool"),
];

/// What a shape is, and `BOUNDARIES` too if it also is one.
fn layers_of(shape: &Shape) -> impl Iterator<Item = usize> {
    let value = |key: &str| shape.tag(key).filter(|value| *value != "no");
    let models = || shape.models.iter().map(|model| (model.1.0.as_str(), model.1.1.as_str()));
    let value_or_model = |key: &str| value(key).or_else(|| models().find(|model| model.0 == key).map(|model| model.1));
    let own = LAYER_OF_KEY.iter().find_map(|&(key, layer)| {
        let value = value_or_model(key)?;
        // the model tells more than an invented value
        let is_water = WATER.contains(&(key, value)) || models().any(|model| WATER.contains(&model));
        Some(if is_water { 0 } else { layer })
    });
    let is_boundary = shape.geometry != Geometry::Point && (value_or_model("boundary").is_some() || value("admin_level").is_some());
    let is_invented = || shape.tags.iter().any(|(key, value)| !names_things(key) && !is_known(key, value));
    let other = || if is_invented() { INVENTED } else { 7 };
    let first = own.or_else(|| (!is_boundary).then(other));
    first.into_iter().chain(is_boundary.then_some(BOUNDARIES))
}

enum Value<'t> {
    Text(Cow<'t, str>),
    Whole(i64),
    Real(f32),
    Yes(bool),
}

impl Value<'_> {
    fn message(&self) -> Vec<u8> {
        let mut message = Message::default();
        match self {
            Value::Text(text) => message.bytes(1, text.as_bytes()),
            Value::Whole(number) => message.number(4, *number as u64),
            Value::Yes(is_so) => message.number(7, *is_so as u64),
            Value::Real(number) => {
                // field 2, on four bytes
                message.0.push(2 << 3 | 5);
                message.0.extend(number.to_le_bytes());
            }
        }
        message.0
    }
}

#[derive(Default)]
struct Layer {
    features: Message,
    keys: HashMap<String, u64>,
    values: HashMap<Vec<u8>, u64>,
    /// Of `keys` and `values`, in their order.
    key_list: Message,
    value_list: Message,
}

impl Layer {
    fn add<'t>(&mut self, id: u64, geometry: Geometry, commands: &[u64], attributes: impl Iterator<Item = (&'t str, Value<'t>)>) {
        let mut tags = Vec::new();
        for (key, value) in attributes {
            let next = self.keys.len() as u64;
            tags.push(*self.keys.entry(key.to_string()).or_insert_with(|| {
                self.key_list.bytes(3, key.as_bytes());
                next
            }));
            let (next, value) = (self.values.len() as u64, value.message());
            tags.push(*self.values.entry(value).or_insert_with_key(|value| {
                self.value_list.bytes(4, value);
                next
            }));
        }
        let mut feature = Message::default();
        feature.number(1, id);
        feature.packed(2, tags);
        feature.number(3, geometry as u64 + 1);
        feature.packed(4, commands.iter().copied());
        self.features.bytes(2, &feature.0);
    }

    fn add_shape(&mut self, shape: &Shape, geometry: Geometry, commands: &[u64]) {
        self.add(id_of(shape), geometry, commands, shape.tags.iter().map(|(key, value)| (key.as_str(), Value::Text(value.into()))));
    }

    fn write(&self, name: &str, tile: &mut Message) {
        let mut layer = Message::default();
        layer.bytes(1, name.as_bytes());
        layer.0.extend_from_slice(&self.features.0);
        layer.0.extend_from_slice(&self.key_list.0);
        layer.0.extend_from_slice(&self.value_list.0);
        layer.number(5, EXTENT as u64);
        layer.number(15, 2);
        tile.bytes(3, &layer.0);
    }
}

/// As Planetiler numbers them: the last figure tells a node (1), a way (2) or a relation (3).
fn id_of(shape: &Shape) -> u64 {
    shape.id as u64 * 10 + shape.kind as u64 + 1
}

/// Moves and lines, from wherever the last one stopped.
#[derive(Default)]
struct Pen {
    commands: Vec<u64>,
    at: [i64; 2],
}

impl Pen {
    fn go(&mut self, command: u64, places: &[[i64; 2]]) {
        self.commands.push(command | (places.len() as u64) << 3);
        for &place in places {
            self.commands.extend([0, 1].map(|axis| zigzag(place[axis] - self.at[axis])));
            self.at = place;
        }
    }

    fn line(&mut self, places: &[[i64; 2]]) {
        self.go(1, &places[..1]);
        self.go(2, &places[1..]);
    }

    fn ring(&mut self, places: &[[i64; 2]]) {
        self.line(places);
        self.commands.push(7 | 1 << 3);
    }
}

/// On whole units, without two equal places in a row.
fn rounded(line: &[Point]) -> Vec<[i64; 2]> {
    let mut places: Vec<[i64; 2]> = line.iter().map(|point| [point.x.round() as i64, point.y.round() as i64]).collect();
    places.dedup();
    places
}

/// Twice its surface: positive when it turns to the right on the screen, as the outside of an area must.
fn surface(ring: &[[i64; 2]]) -> i64 {
    ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum()
}

struct Ring {
    places: Vec<[i64; 2]>,
    line: [Vec<Point>; 1],
    bounds: Rect,
    depth: usize,
    /// The ring just around it.
    parent: Option<usize>,
}

/// Each ring that is around something, followed by its holes.
fn draw_area(rings: Vec<Vec<[i64; 2]>>, pen: &mut Pen) {
    let mut rings: Vec<Vec<[i64; 2]>> = rings.into_iter().filter(|ring| ring.len() > 2 && surface(ring) != 0).collect();
    rings.sort_by_key(|ring| std::cmp::Reverse(surface(ring).abs()));
    let mut known: Vec<Ring> = Vec::with_capacity(rings.len());
    for places in rings {
        let line = [places.iter().map(|place| Point::new(place[0] as f64, place[1] as f64)).collect::<Vec<_>>()];
        let bounds = bounds(&line);
        let y = bounds.center().y.floor() + 0.5;
        let Some(&(from, to)) = spans(&line, y).iter().max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0))) else { continue };
        // somewhere inside, never at the height of a corner
        let point = Point::new((from + to) / 2.0, y);
        // the last one that is around it is the smallest
        let parent = known.iter().rposition(|other| other.bounds.contains(point) && spans(&other.line, y).iter().any(|span| span.0 < point.x && point.x < span.1));
        let depth = parent.map_or(0, |parent| known[parent].depth + 1);
        known.push(Ring { places, line, bounds, depth, parent });
    }
    let mut holes: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, ring) in known.iter().enumerate().filter(|ring| ring.1.depth % 2 == 1) {
        holes.entry(ring.parent.unwrap_or_default()).or_default().push(i);
    }
    let mut draw = |ring: &Ring, is_hole: bool| {
        let mut places = ring.places.clone();
        if (surface(&places) > 0) == is_hole {
            places.reverse();
        }
        pen.ring(&places);
    };
    for (i, ring) in known.iter().enumerate().filter(|ring| ring.1.depth % 2 == 0) {
        draw(ring, false);
        holes.get(&i).into_iter().flatten().for_each(|&hole| draw(&known[hole], true));
    }
}

/// The place of a tile.
#[derive(Clone, Copy)]
struct Square {
    zoom: u8,
    x: u32,
    y: u32,
}

fn point_of(place: Place) -> Point {
    Point::new(place[0] as f64, place[1] as f64)
}

impl Square {
    /// With what it holds beyond its sides.
    fn area(self) -> Rect {
        Rect::new(-BUFFER, -BUFFER, EXTENT + BUFFER, EXTENT + BUFFER)
    }

    /// From units of the world to those of the tile.
    fn local(self, place: Point) -> Point {
        let unit = units_per_pixel(self.zoom) * crate::TILE as f64 / EXTENT;
        Point::new(place.x / unit - self.x as f64 * EXTENT, place.y / unit - self.y as f64 * EXTENT)
    }

    fn line(self, part: &[Place]) -> Vec<Point> {
        part.iter().map(|&place| self.local(point_of(place))).collect()
    }

    /// The part of a ring in the tile, without its first place at the end.
    fn ring(self, part: &[Place]) -> Vec<[i64; 2]> {
        let mut ring = rounded(&cut_ring(self.line(part), self.area()));
        if ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        ring
    }

    /// The part of a shape in the tile, as commands; empty if there is none.
    fn geometry(self, shape: &Shape) -> Vec<u64> {
        let area = self.area();
        let lines = shape.parts.iter().map(|part| self.line(part));
        let mut pen = Pen::default();
        match shape.geometry {
            Geometry::Point => {
                let places: Vec<[i64; 2]> = lines.flatten().filter(|point| area.contains(*point)).flat_map(|point| rounded(&[point])).collect();
                if !places.is_empty() {
                    pen.go(1, &places);
                }
            }
            Geometry::Line => lines.flat_map(|line| inside(&line, area)).map(|piece| rounded(&piece)).filter(|piece| piece.len() > 1).for_each(|piece| pen.line(&piece)),
            Geometry::Area => draw_area(shape.parts.iter().map(|part| self.ring(part)).collect(), &mut pen),
        }
        pen.commands
    }

    /// A point for the name of an area, in the only tile that has it. Empty as well when the area is narrower than this, in units of the
    /// world.
    fn middle(self, shape: &Shape, narrowest: f64) -> Vec<u64> {
        let places = |axis: usize| shape.parts.iter().flatten().map(move |place| place[axis]);
        let min = [0, 1].map(|axis| places(axis).min().unwrap_or(0));
        let max = [0, 1].map(|axis| places(axis).max().unwrap_or(0));
        let whole = Rect::from_points(self.local(point_of(min)), self.local(point_of(max)));
        if ((max[0] - min[0]) as f64) < narrowest || !self.area().overlaps(whole) {
            return Vec::new();
        }
        // in units of the world: every tile finds the same place, to the last bit
        let rings: Vec<Vec<Point>> = shape.parts.iter().map(|ring| ring.iter().map(|&place| point_of(place)).collect()).collect();
        let mut pen = Pen::default();
        if let Some(point) = middle(&rings).map(|found| self.local(found.0)).filter(|point| self.area().contains(*point)) {
            pen.go(1, &rounded(&[point]));
        }
        pen.commands
    }

    /// The sea, as one area: what an odd number of coasts goes around, that of the world counting as one when it starts as an ocean.
    // shortcut: while a coast is broken, its last good shape may lie over another one, and what both cover is taken for sea
    fn ocean(self, base: Base, ground: &[&Shape]) -> Vec<u64> {
        let mut loops: Vec<Vec<[i64; 2]>> = ground.iter().flat_map(|shape| &shape.parts).map(|part| self.ring(part)).filter(|ring| ring.len() > 2).collect();
        if base == Base::Ocean {
            let (low, high) = (-BUFFER as i64, (EXTENT + BUFFER) as i64);
            loops.push(vec![[low, low], [high, low], [high, high], [low, high]]);
        }
        let mut pen = Pen::default();
        draw_area(merged(&loops), &mut pen);
        pen.commands
    }
}

/// The edge of what an odd number of loops cover. Along a row or a column, edges that cover each other vanish: those where two pieces of
/// the same land meet, and those that follow the side of the tile.
fn merged(loops: &[Vec<[i64; 2]>]) -> Vec<Vec<[i64; 2]>> {
    let mut edges: Vec<[[i64; 2]; 2]> = Vec::new();
    // (0 for a column, 1 for a row; which one) -> both ends of each edge
    let mut straight: BTreeMap<(usize, i64), Vec<i64>> = BTreeMap::new();
    for ring in loops {
        for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            match (0..2).find(|&axis| a[axis] == b[axis]) {
                Some(axis) => straight.entry((axis, a[axis])).or_default().extend([a[1 - axis], b[1 - axis]]),
                None => edges.push([a, b]),
            }
        }
    }
    for ((axis, at), mut ends) in straight {
        ends.sort_unstable();
        // each end changes whether the number of edges there is odd
        for pair in ends.as_chunks::<2>().0.iter().filter(|pair| pair[0] != pair[1]) {
            edges.push(pair.map(|end| if axis == 0 { [at, end] } else { [end, at] }));
        }
    }
    let mut leaving: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (rank, edge) in edges.iter().enumerate() {
        edge.iter().for_each(|&end| leaving.entry(end).or_default().push(rank));
    }
    // an even number of edges meets at each place: whoever follows them comes back
    let mut is_used = vec![false; edges.len()];
    let mut rings = Vec::new();
    for first in 0..edges.len() {
        if is_used[first] {
            continue;
        }
        let mut at = edges[first][0];
        let (mut line, mut seen) = (vec![at], HashMap::from([(at, 0)]));
        while let Some(next) = leaving.get_mut(&at).and_then(|edges| {
            while let Some(edge) = edges.pop() {
                if !is_used[edge] {
                    return Some(edge);
                }
            }
            None
        }) {
            is_used[next] = true;
            let [a, b] = edges[next];
            at = if a == at { b } else { a };
            if let Some(&start) = seen.get(&at) {
                let ring = line.split_off(start);
                for place in &ring {
                    seen.remove(place);
                }
                rings.push(ring);
            }
            seen.insert(at, line.len());
            line.push(at);
        }
    }
    rings
}

/// As TileJSON and the containers describe them. Tags are free: none is announced.
pub fn vector_layers(layers: TileLayers) -> serde_json::Value {
    layers.names().iter().map(|id| serde_json::json!({ "id": id, "fields": {} })).collect()
}

/// As a tile is stored in a container and sent.
pub fn packed(tile: &[u8]) -> store::Result<Vec<u8>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(tile)?;
    Ok(encoder.finish()?)
}

/// What to read from the world for a tile, or for a square of `tiles` on a side that starts with it.
pub fn frame(zoom: u8, x: u32, y: u32, tiles: u32) -> Frame {
    let side = units_per_pixel(zoom) * crate::TILE as f64;
    let margin = side * BUFFER / EXTENT;
    // `as` stops at the bounds of u32
    Frame { min: [x, y].map(|axis| (axis as f64 * side - margin) as u32), max: [x, y].map(|axis| ((axis + tiles) as f64 * side + margin) as u32) }
}

/// `shapes`: at least those of `frame` at `TileLayers::zoom_to_read`, as `read` gives them. Empty: there is nothing there.
pub fn tile(kind: TileLayers, base: Base, shapes: &[Shape], zoom: u8, x: u32, y: u32) -> Vec<u8> {
    let square = Square { zoom, x, y };
    let mut layers: Vec<Layer> = kind.names().iter().map(|_| Layer::default()).collect();
    match kind {
        TileLayers::Subjects => {
            for shape in shapes {
                let geometry = square.geometry(shape);
                if !geometry.is_empty() {
                    layers_of(shape).for_each(|layer| layers[layer].add_shape(shape, shape.geometry, &geometry));
                }
            }
        }
        TileLayers::Shapes => {
            // as in the pictures, nothing is written on what has fewer pixels
            let narrowest = 6.0 * units_per_pixel(kind.zoom_to_read(zoom));
            for shape in shapes {
                let (geometry, is_ground) = (square.geometry(shape), is_ground(shape));
                if !geometry.is_empty() {
                    layers[if is_ground { GROUND } else { shape.geometry as usize }].add_shape(shape, shape.geometry, &geometry);
                }
                // most buildings have no name, and nothing to tell
                let is_mute = is_ground || matches!(&shape.tags[..], [(key, _)] if key == "building");
                if shape.geometry == Geometry::Area && !is_mute {
                    let middle = square.middle(shape, narrowest);
                    if !middle.is_empty() {
                        layers[MIDDLES].add_shape(shape, Geometry::Point, &middle);
                    }
                }
            }
        }
        TileLayers::Shortbread => shortbread::fill(&mut layers, base, shapes, square),
    }
    let mut tile = Message::default();
    for (layer, name) in layers.iter().zip(kind.names()).filter(|layer| !layer.0.features.0.is_empty()) {
        layer.write(name, &mut tile);
    }
    tile.0
}

/// In the order to draw them: land and sea first, as they come, then the largest areas, which may hold others.
pub fn read(db: &Db, frame: Frame, zoom: u8, at: Option<Revision>) -> store::Result<Vec<Shape>> {
    let (mut ground, mut others) = (Vec::new(), Vec::new());
    db.shapes(frame, zoom, at, &mut |shape| {
        if is_ground(&shape) { ground.push(shape) } else { others.push(shape) }
        Ok(())
    })?;
    others.sort_by_cached_key(|shape: &Shape| {
        let size = |axis: usize| shape.parts.iter().flatten().map(|place| place[axis]).max().unwrap_or(0) as u64 - shape.parts.iter().flatten().map(|place| place[axis]).min().unwrap_or(0) as u64;
        (std::cmp::Reverse(if shape.geometry == Geometry::Area { size(0) * (size(1) / 2) } else { 0 }), shape.kind, shape.id)
    });
    ground.extend(others);
    Ok(ground)
}

/// A tile as the world is now.
pub fn vector_tile(db: &Db, layers: TileLayers, zoom: u8, x: u32, y: u32) -> store::Result<Vec<u8>> {
    let shapes = read(db, frame(zoom, x, y, 1), layers.zoom_to_read(zoom), None)?;
    Ok(tile(layers, db.settings()?.base, &shapes, zoom, x, y))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use store::Kind;

    /// Numbers and bytes of the fields of a message.
    pub fn fields(mut bytes: &[u8]) -> Vec<(u64, u64, &[u8])> {
        fn number(bytes: &mut &[u8]) -> u64 {
            let mut value = 0;
            for shift in (0..).step_by(7) {
                let byte = bytes[0];
                *bytes = &bytes[1..];
                value |= ((byte & 127) as u64) << shift;
                if byte < 128 {
                    break;
                }
            }
            value
        }
        let mut found = Vec::new();
        while !bytes.is_empty() {
            let field = number(&mut bytes);
            if field & 7 == 5 {
                found.push((field >> 3, 0, bytes.split_off(..4).unwrap()));
                continue;
            }
            let value = number(&mut bytes);
            let content = if field & 7 == 2 { bytes.split_off(..value as usize).unwrap() } else { &[] };
            found.push((field >> 3, value, content));
        }
        found
    }

    fn numbers(bytes: &[u8]) -> Vec<u64> {
        // as fields of kind 0 whose number is ignored would need two; one byte at a time is enough here
        let (mut found, mut value, mut shift) = (Vec::new(), 0, 0);
        for byte in bytes {
            value |= ((byte & 127) as u64) << shift;
            shift += 7;
            if *byte < 128 {
                found.push(value);
                (value, shift) = (0, 0);
            }
        }
        found
    }

    /// Layer, tags and rings or lines of each feature.
    pub fn read_tile(tile: &[u8]) -> Vec<(String, Vec<String>, Vec<Vec<[i64; 2]>>)> {
        let mut found = Vec::new();
        for (_, _, layer) in fields(tile) {
            let layer = fields(layer);
            let texts = |field: u64| layer.iter().filter(|entry| entry.0 == field).map(|entry| entry.2).collect::<Vec<_>>();
            let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
            let (keys, values) = (texts(3), texts(4));
            let shown = |value: &[u8]| match fields(value)[0] {
                (1, _, bytes) => text(bytes),
                (2, _, bytes) => f32::from_le_bytes(bytes.try_into().unwrap()).to_string(),
                (7, number, _) => (number == 1).to_string(),
                (_, number, _) => number.to_string(),
            };
            for feature in texts(2) {
                let feature = fields(feature);
                let list = |field: u64| feature.iter().find(|entry| entry.0 == field).map(|entry| numbers(entry.2)).unwrap_or_default();
                let tags = list(2).chunks(2).map(|tag| format!("{}={}", text(keys[tag[0] as usize]), shown(values[tag[1] as usize]))).collect();
                let (mut parts, mut at) = (Vec::new(), [0i64; 2]);
                let mut commands = list(4).into_iter();
                while let Some(command) = commands.next() {
                    if command & 7 == 7 {
                        continue;
                    }
                    for _ in 0..command >> 3 {
                        for axis in &mut at {
                            let value = commands.next().unwrap();
                            *axis += (value >> 1) as i64 ^ -((value & 1) as i64);
                        }
                        if command & 7 == 1 {
                            parts.push(vec![]);
                        }
                        parts.last_mut().unwrap().push(at);
                    }
                }
                found.push((text(texts(1)[0]), tags, parts));
            }
        }
        found
    }

    pub fn shape(geometry: Geometry, tags: &[(&str, &str)], parts: Vec<Vec<store::Place>>) -> Shape {
        Shape { kind: Kind::Way, id: 7, geometry, tags: tags.iter().map(|tag| (tag.0.into(), tag.1.into())).collect(), models: vec![], parts }
    }

    #[test]
    fn a_road_an_island_and_what_is_invented() {
        // tile 1/1/1 starts in the middle of the world; one unit of the tile is 2^19 of the world
        let place = |x: i64, y: i64| [x, y].map(|axis| ((1i64 << 31) + (axis << 19)) as u32);
        let square = |from: i64, to: i64| vec![place(from, from), place(from, to), place(to, to), place(to, from)];
        let road = shape(Geometry::Line, &[("highway", "primary"), ("name", "Rue é")], vec![vec![place(-500, 100), place(200, 100), place(200, 300)]]);
        // a lake with an island that has a pond
        let lake = shape(Geometry::Area, &[("natural", "water")], vec![square(300, 400), square(100, 900), square(200, 800)]);
        let airship = shape(Geometry::Point, &[("airship", "dock")], vec![vec![place(5, 5)]]);
        let mut canal = shape(Geometry::Line, &[("crystal", "canal"), ("admin_level", "4")], vec![vec![place(0, 0), place(9, 9)]]);
        canal.models = vec![("crystal".into(), ("waterway".into(), "canal".into()))];
        let far = shape(Geometry::Point, &[("place", "city")], vec![vec![place(-900, 5)]]);
        let found = read_tile(&tile(TileLayers::Subjects, Base::Land, &[road, lake, airship, canal, far], 1, 1, 1));
        let of = |layer: &str| found.iter().filter(|feature| feature.0 == layer).collect::<Vec<_>>();
        assert_eq!(of("roads"), [&("roads".to_string(), vec!["highway=primary".to_string(), "name=Rue é".into()], vec![vec![[-64, 100], [200, 100], [200, 300]]])]);
        assert_eq!((of("water").len(), of("boundaries").len(), of("invented_tags").len(), found.len()), (2, 1, 1, 5));
        assert_eq!(of("boundaries")[0].1, ["crystal=canal", "admin_level=4"]);
        let lake = &of("water").into_iter().find(|feature| feature.1 == ["natural=water"]).unwrap().2;
        assert_eq!(lake.iter().map(|ring| surface(ring) / 2).collect::<Vec<_>>(), [800 * 800, -600 * 600, 100 * 100]);
    }

    #[test]
    fn the_sea_is_what_is_not_land() {
        let ground = |of: &str, x: i64, y: i64, side: i64| {
            let corners = [[x, y], [x + side, y], [x + side, y + side], [x, y + side]];
            // tile 2/1/1 starts at a quarter of the world; one unit of the tile is 2^18 of the world
            let place = |at: [i64; 2]| at.map(|axis| ((1i64 << 30) + (axis << 18)) as u32);
            shape(Geometry::Area, &[("natural", of)], vec![corners.map(place).to_vec()])
        };
        let square = Square { zoom: 2, x: 1, y: 1 };
        let sea = |base: Base, ground: &[Shape]| {
            let mut layer = Layer::default();
            layer.add(0, Geometry::Area, &square.ocean(base, &ground.iter().collect::<Vec<_>>()), std::iter::empty());
            let mut tile = Message::default();
            layer.write("ocean", &mut tile);
            read_tile(&tile.0)[0].2.iter().map(|ring| surface(ring) / 2).collect::<Vec<_>>()
        };
        let all = 4224 * 4224;
        assert_eq!(sea(Base::Ocean, &[]), [all]);
        assert!(sea(Base::Land, &[]).is_empty());
        // an island in four pieces, of which one is cut in two again, with a lagoon over two of them, and a rock in it
        let island = [ground("land", 0, 0, 512), ground("land", 512, 0, 512), ground("land", 0, 512, 512), ground("land", 512, 512, 256), ground("land", 768, 512, 256), ground("land", 512, 768, 256), ground("land", 768, 768, 256)];
        let lagoon = [&island[..], &[ground("sea", 400, 100, 200), ground("land", 450, 150, 50)]].concat();
        assert_eq!(sea(Base::Ocean, &island), [all, -1024 * 1024]);
        assert_eq!(sea(Base::Ocean, &lagoon), [all, -1024 * 1024, 200 * 200, -50 * 50]);
        // land that covers the tile, or its left half
        assert!(sea(Base::Ocean, &[ground("land", -1000, -1000, 9000)]).is_empty());
        assert_eq!(sea(Base::Ocean, &[ground("land", -1000, -1000, 3048), ground("land", -1000, 2048, 3048)]), [all / 2]);
    }
}
