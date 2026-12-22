//! Vector tiles (Mapbox Vector Tile 2.1), for MapLibre, QGIS and others that draw by themselves: the shapes of the world in one
//! layer per subject, with all their tags. An invented tag keeps its own name, in the layer of the one it is similar to.

use crate::geometry::{bounds, cut_ring, inside, spans};
use kurbo::{Point, Rect};
use std::collections::HashMap;
use std::io::Write;
use store::protobuf::{zigzag, Message};
use store::{is_known, names_things, units_per_pixel, Db, Frame, Geometry, Revision, Shape};

/// Units on the side of a tile.
const EXTENT: f64 = 4096.0;
/// What a tile holds beyond its sides, in the same units: half the width of a road.
const BUFFER: f64 = 64.0;

const LAYERS: [&str; 9] = ["water", "land", "buildings", "roads", "rail", "boundaries", "places", "points_of_interest", "invented_tags"];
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

#[derive(Default)]
struct Layer {
    features: Message,
    keys: HashMap<String, u64>,
    values: HashMap<String, u64>,
    /// Of `keys` and `values`, in their order.
    key_list: Message,
    value_list: Message,
}

impl Layer {
    fn add(&mut self, shape: &Shape, geometry: &[u64]) {
        let mut tags = Vec::with_capacity(shape.tags.len() * 2);
        for (key, value) in &shape.tags {
            let next = self.keys.len() as u64;
            tags.push(*self.keys.entry(key.clone()).or_insert_with(|| {
                self.key_list.bytes(3, key.as_bytes());
                next
            }));
            let next = self.values.len() as u64;
            tags.push(*self.values.entry(value.clone()).or_insert_with(|| {
                let mut text = Message::default();
                text.bytes(1, value.as_bytes());
                self.value_list.bytes(4, &text.0);
                next
            }));
        }
        let mut feature = Message::default();
        // as Planetiler numbers them: the last figure tells a node (1), a way (2) or a relation (3)
        feature.number(1, shape.id as u64 * 10 + shape.kind as u64 + 1);
        feature.packed(2, tags);
        feature.number(3, shape.geometry as u64 + 1);
        feature.packed(4, geometry.iter().copied());
        self.features.bytes(2, &feature.0);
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

/// The part of a shape in a tile, as commands; empty if there is none.
fn geometry(shape: &Shape, zoom: u8, x: u32, y: u32) -> Vec<u64> {
    let unit = units_per_pixel(zoom) * crate::TILE as f64 / EXTENT;
    let corner = [x, y].map(|axis| axis as f64 * EXTENT);
    let area = Rect::new(-BUFFER, -BUFFER, EXTENT + BUFFER, EXTENT + BUFFER);
    let lines = shape.parts.iter().map(|part| part.iter().map(|place| Point::new(place[0] as f64 / unit - corner[0], place[1] as f64 / unit - corner[1])).collect::<Vec<_>>());
    let mut pen = Pen::default();
    match shape.geometry {
        Geometry::Point => {
            let places: Vec<[i64; 2]> = lines.flatten().filter(|point| area.contains(*point)).flat_map(|point| rounded(&[point])).collect();
            if !places.is_empty() {
                pen.go(1, &places);
            }
        }
        Geometry::Line => lines.flat_map(|line| inside(&line, area)).map(|piece| rounded(&piece)).filter(|piece| piece.len() > 1).for_each(|piece| pen.line(&piece)),
        Geometry::Area => {
            let ring = |line| {
                let mut ring = rounded(&cut_ring(line, area));
                if ring.len() > 1 && ring.first() == ring.last() {
                    ring.pop();
                }
                ring
            };
            draw_area(lines.map(ring).collect(), &mut pen);
        }
    }
    pen.commands
}

/// As TileJSON and the containers describe them. Tags are free: none is announced.
pub fn vector_layers() -> serde_json::Value {
    LAYERS.map(|id| serde_json::json!({ "id": id, "fields": {} })).to_vec().into()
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

/// `shapes`: at least those of `frame`, as `Db::shapes` gives them. Empty: there is nothing there.
pub fn tile(shapes: &[Shape], zoom: u8, x: u32, y: u32) -> Vec<u8> {
    let mut layers: [Layer; LAYERS.len()] = Default::default();
    for shape in shapes {
        let geometry = geometry(shape, zoom, x, y);
        if !geometry.is_empty() {
            layers_of(shape).for_each(|layer| layers[layer].add(shape, &geometry));
        }
    }
    let mut tile = Message::default();
    for (layer, name) in layers.iter().zip(LAYERS).filter(|layer| !layer.0.features.0.is_empty()) {
        layer.write(name, &mut tile);
    }
    tile.0
}

/// In the order to draw them: land and sea first, as they come, then the largest areas, which may hold others.
pub fn read(db: &Db, frame: Frame, zoom: u8, at: Option<Revision>) -> store::Result<Vec<Shape>> {
    let (mut ground, mut others) = (Vec::new(), Vec::new());
    db.shapes(frame, zoom, at, &mut |shape| {
        if shape.geometry == Geometry::Area && matches!(shape.tag("natural"), Some("land" | "sea")) { ground.push(shape) } else { others.push(shape) }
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
pub fn vector_tile(db: &Db, zoom: u8, x: u32, y: u32) -> store::Result<Vec<u8>> {
    Ok(tile(&read(db, frame(zoom, x, y, 1), zoom, None)?, zoom, x, y))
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
            for feature in texts(2) {
                let feature = fields(feature);
                let list = |field: u64| feature.iter().find(|entry| entry.0 == field).map(|entry| numbers(entry.2)).unwrap_or_default();
                let tags = list(2).chunks(2).map(|tag| format!("{}={}", text(keys[tag[0] as usize]), text(fields(values[tag[1] as usize])[0].2))).collect();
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

    fn shape(geometry: Geometry, tags: &[(&str, &str)], parts: Vec<Vec<store::Place>>) -> Shape {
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
        let found = read_tile(&tile(&[road, lake, airship, canal, far], 1, 1, 1));
        let of = |layer: &str| found.iter().filter(|feature| feature.0 == layer).collect::<Vec<_>>();
        assert_eq!(of("roads"), [&("roads".to_string(), vec!["highway=primary".to_string(), "name=Rue é".into()], vec![vec![[-64, 100], [200, 100], [200, 300]]])]);
        assert_eq!((of("water").len(), of("boundaries").len(), of("invented_tags").len(), found.len()), (2, 1, 1, 5));
        assert_eq!(of("boundaries")[0].1, ["crystal=canal", "admin_level=4"]);
        let lake = &of("water").into_iter().find(|feature| feature.1 == ["natural=water"]).unwrap().2;
        assert_eq!(lake.iter().map(|ring| surface(ring) / 2).collect::<Vec<_>>(), [800 * 800, -600 * 600, 100 * 100]);
    }
}
