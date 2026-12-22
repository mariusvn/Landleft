//! What is under the pointer, found from what is drawn.

use crate::view::{from_place, MapView, Spot};
use map::{Rule, Style};
use store::{Db, Frame, Geometry, Kind, Revision, Shape};

/// Points around the pointer where something thin or small is still reached.
const REACH: f64 = 5.0;
/// The widest thing whose middle is looked for, in points from the pointer.
const FARTHEST: f64 = 40.0;

#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    pub kind: Kind,
    pub id: i64,
    pub name: Option<String>,
}

/// Points, then lines, then areas, the smallest first; the topmost first among the others.
#[derive(PartialEq, PartialOrd)]
struct Rank {
    geometry: u8,
    size: f64,
    below_top: usize,
    distance: f64,
}

/// The objects drawn at a spot, the one a click means first. Land and sea are not among them: they belong to no object.
/// Reads the world: not for the window's thread.
pub fn objects_at(db: &Db, style: &Style, view: &MapView, spot: Spot, at: Option<Revision>) -> store::Result<Vec<Found>> {
    let points_per_unit = view.to_points([1.0, 0.0], 1.0)[0] - view.to_points([0.0, 0.0], 1.0)[0];
    let around = |side: f64| spot.map(|axis| ((axis + side * FARTHEST / points_per_unit) * 4_294_967_296.0) as u32);
    let mut found: Vec<(Rank, Found)> = Vec::new();
    db.shapes(Frame { min: around(-1.0), max: around(1.0) }, view.level(), at, &mut |shape| {
        if shape.geometry == Geometry::Area && matches!(shape.tag("natural"), Some("land" | "sea")) {
            return Ok(());
        }
        let rules = style.rules_for(&shape, view.level());
        if let Some(top) = rules.first()
            && let Some((size, distance)) = hit(&shape, &rules, view, |place| [0, 1].map(|axis| (from_place(place[axis]) - spot[axis]) * points_per_unit))
        {
            // those that are not in the style draw over the others
            let below_top = style.rules().iter().rev().position(|rule| std::ptr::eq(rule, *top)).map_or(0, |rank| rank + 1);
            found.push((Rank { geometry: shape.geometry as u8, size, below_top, distance }, Found { kind: shape.kind, id: shape.id, name: shape.tag("name").map(str::to_string) }));
        }
        Ok(())
    })?;
    found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Ok(found.into_iter().map(|found| found.1).collect())
}

/// The size of a shape that is under the pointer, 0 but for areas, and how far it is. `to_points`: from the pointer.
fn hit(shape: &Shape, rules: &[&Rule], view: &MapView, to_points: impl Fn(store::Place) -> [f64; 2]) -> Option<(f64, f64)> {
    let origin = [0.0; 2];
    let enlarged = (view.zoom - view.level() as f64).exp2();
    let size_of = |size: &map::style::Size| size.at(view.level(), 1.0 / (view.metres_per_point() * enlarged)) * enlarged / 2.0;
    let parts: Vec<Vec<[f64; 2]>> = shape.parts.iter().map(|part| part.iter().map(|&place| to_points(place)).collect()).collect();
    if shape.geometry == Geometry::Point {
        let distance = parts.first()?.first()?.iter().fold(0.0f64, |sum, axis| sum.hypot(*axis));
        let radius = rules.iter().filter_map(|rule| rule.icon.as_ref()).map(|icon| size_of(&icon.size)).fold(REACH + 2.0, f64::max);
        return (distance <= radius).then_some((0.0, distance));
    }
    let is_area = shape.geometry == Geometry::Area;
    let is_filled = is_area && rules.iter().any(|rule| rule.fill.is_some() || rule.hatch.is_some() || rule.pattern.is_some());
    let size = if is_area { parts.iter().map(|ring| surface(ring)).fold(0.0, f64::max) } else { 0.0 };
    if is_filled && parts.iter().filter(|ring| osm::point_in_ring(origin, ring)).count() % 2 == 1 {
        return Some((size, 0.0));
    }
    let width = rules.iter().filter_map(|rule| rule.line.as_ref()).map(|line| size_of(&line.width)).fold(REACH, f64::max).min(FARTHEST);
    let distance = parts
        .iter()
        .flat_map(|part| part.windows(2).map(|pair| [pair[0], pair[1]]).chain(is_area.then(|| [part[part.len() - 1], part[0]])))
        .map(|[a, b]| osm::distance_to_segment(origin, a, b).0)
        .fold(f64::INFINITY, f64::min);
    (distance <= width).then_some((size, distance))
}

fn surface(ring: &[[f64; 2]]) -> f64 {
    let doubled: f64 = ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
    doubled.abs() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::spot_of;
    use egui::{pos2, vec2, Rect};

    #[test]
    fn the_small_and_the_topmost_first() {
        let directory = tempfile::tempdir().unwrap();
        let world = store::World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Land, owner: "mvan" }).unwrap();
        let file = directory.path().join("town.osm");
        // a wood of 2 km, a house in it, a road through the house, a pharmacy on the road, and a path nobody draws at this zoom
        let square = |id: i64, half: f64, tags: &str| {
            let corners = [(-half, -half), (-half, half), (half, half), (half, -half)];
            let nodes: String = corners.iter().enumerate().map(|(i, (lat, lon))| format!("<node id='{}' version='1' lat='{lat}' lon='{lon}'/>", id * 10 + i as i64)).collect();
            (nodes, format!("<way id='{id}' version='1'>{}<nd ref='{}'/>{tags}</way>", (0..4).map(|i| format!("<nd ref='{}'/>", id * 10 + i)).collect::<String>(), id * 10))
        };
        let (wood, house) = (square(1, 0.01, "<tag k='natural' v='wood'/>"), square(2, 0.0002, "<tag k='building' v='yes'/><tag k='name' v='Mairie'/>"));
        let road = "<node id='1' version='1' lat='0' lon='-0.02'/><node id='2' version='1' lat='0' lon='0.02'/>";
        let shop = "<node id='3' version='1' lat='0' lon='0'><tag k='amenity' v='pharmacy'/></node>";
        let road_way = "<way id='3' version='1'><nd ref='1'/><nd ref='2'/><tag k='highway' v='primary'/></way>";
        std::fs::write(&file, format!("<osm version='0.6'>{road}{shop}{}{}{}{}{road_way}</osm>", wood.0, house.0, wood.1, house.1)).unwrap();
        world.import(&file, 1, &mut |_, _| true).unwrap();
        let db = world.read().unwrap();
        let view = MapView { center: [0.5; 2], zoom: 17.5, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0)) };
        let at = |lat: f64, lon: f64| -> Vec<(Kind, i64)> { objects_at(&db, &Style::atlas(), &view, spot_of(lat, lon), None).unwrap().iter().map(|found| (found.kind, found.id)).collect() };
        assert_eq!(at(0.0, 0.0), [(Kind::Node, 3), (Kind::Way, 3), (Kind::Way, 2), (Kind::Way, 1)]);
        assert_eq!(at(0.00015, 0.0001), [(Kind::Way, 2), (Kind::Way, 1)]);
        assert_eq!(at(0.005, 0.005), [(Kind::Way, 1)]);
        assert_eq!(at(0.05, 0.05), []);
        let found = objects_at(&db, &Style::atlas(), &view, spot_of(0.00015, 0.0001), None).unwrap();
        assert_eq!(found[0].name.as_deref(), Some("Mairie"));
    }
}
