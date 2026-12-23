//! What is under the pointer, found from what is drawn.

use crate::view::MapView;
use map::{Rule, Style};
use session::{NearShape, FARTHEST};
use store::{Geometry, Kind};

/// Points around the pointer where something thin or small is still reached.
const REACH: f64 = 5.0;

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

/// The objects under a spot, the one a click means first. `near`: what the session found around it.
pub fn hits(near: &[NearShape], style: &Style, view: &MapView) -> Vec<Found> {
    let mut found: Vec<(Rank, Found)> = Vec::new();
    for near in near {
        let shape = &near.shape;
        let rules = style.rules_for(shape, view.level());
        if let Some(top) = rules.first()
            && let Some((size, distance)) = hit(near, &rules, view)
        {
            // those that are not in the style draw over the others
            let below_top = style.rules().iter().rev().position(|rule| std::ptr::eq(rule, *top)).map_or(0, |rank| rank + 1);
            found.push((Rank { geometry: shape.geometry as u8, size, below_top, distance }, Found { kind: shape.kind, id: shape.id, name: shape.tag("name").map(str::to_string) }));
        }
    }
    found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    found.into_iter().map(|found| found.1).collect()
}

/// The size of a shape that is under the spot, 0 but for areas, and how far it is.
fn hit(near: &NearShape, rules: &[&Rule], view: &MapView) -> Option<(f64, f64)> {
    let enlarged = (view.zoom - view.level() as f64).exp2();
    let size_of = |size: &map::style::Size| size.at(view.level(), 1.0 / (view.metres_per_point() * enlarged)) * enlarged / 2.0;
    if near.shape.geometry == Geometry::Point {
        let radius = rules.iter().filter_map(|rule| rule.icon.as_ref()).map(|icon| size_of(&icon.size)).fold(REACH + 2.0, f64::max);
        return (near.distance <= radius).then_some((0.0, near.distance));
    }
    let is_filled = rules.iter().any(|rule| rule.fill.is_some() || rule.hatch.is_some() || rule.pattern.is_some());
    if near.is_inside && is_filled {
        return Some((near.size, 0.0));
    }
    let width = rules.iter().filter_map(|rule| rule.line.as_ref()).map(|line| size_of(&line.width)).fold(REACH, f64::max).min(FARTHEST);
    (near.distance <= width).then_some((near.size, near.distance))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::spot_of;
    use egui::{pos2, vec2, Rect};
    use session::{shapes_near, FindNear};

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
        let found_at = |lat: f64, lon: f64| hits(&shapes_near(&db, &FindNear { spot: spot_of(lat, lon), zoom: view.zoom, at: None, is_for_name: false }).unwrap(), &Style::atlas(), &view);
        let at = |lat: f64, lon: f64| -> Vec<(Kind, i64)> { found_at(lat, lon).iter().map(|found| (found.kind, found.id)).collect() };
        assert_eq!(at(0.0, 0.0), [(Kind::Node, 3), (Kind::Way, 3), (Kind::Way, 2), (Kind::Way, 1)]);
        assert_eq!(at(0.00015, 0.0001), [(Kind::Way, 2), (Kind::Way, 1)]);
        assert_eq!(at(0.005, 0.005), [(Kind::Way, 1)]);
        assert_eq!(at(0.05, 0.05), []);
        assert_eq!(found_at(0.00015, 0.0001)[0].name.as_deref(), Some("Mairie"));
        let named = shapes_near(&db, &FindNear { spot: spot_of(0.0, 0.0), zoom: view.zoom, at: None, is_for_name: true }).unwrap();
        assert_eq!(hits(&named, &Style::atlas(), &view).iter().map(|found| found.id).collect::<Vec<_>>(), [2], "the others have no name");
    }
}
