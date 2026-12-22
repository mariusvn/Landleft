//! Which rules draw what is in the window. Reads the world: not for the window's thread.

use crate::outline::Outline;
use crate::pick::objects_at;
use crate::view::{from_place, MapView, Spot};
use map::Style;
use std::collections::HashSet;
use store::{Frame, Geometry, Revision, Shape, World};

/// Beyond, an outline tells no more, and drawing it would slow the window.
const MOST_PLACES: usize = 200_000;

/// All that decides what the window draws.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moment {
    pub view: MapView,
    /// `WorldStyles::version`.
    pub style: u64,
    pub revision: Revision,
    pub past: Option<Revision>,
}

pub enum Picked {
    Rule(String),
    /// By those of the program for what a style does not know.
    BuiltIn,
    Nothing,
}

fn frame_of(view: &MapView) -> Frame {
    let place = |at| view.to_spot(at).map(|axis| (axis.clamp(0.0, 1.0) * u32::MAX as f64) as u32);
    Frame { min: place(view.rect.min), max: place(view.rect.max) }
}

pub fn rules_used(world: &World, style: &Style, moment: &Moment) -> store::Result<HashSet<String>> {
    let mut used = HashSet::new();
    let level = moment.view.level();
    world.read()?.shapes(frame_of(&moment.view), level, moment.past, &mut |shape| {
        for rule in style.rules_for(&shape, level) {
            if !used.contains(&rule.id) {
                used.insert(rule.id.clone());
            }
        }
        Ok(())
    })?;
    Ok(used)
}

pub fn outline_of(world: &World, style: &Style, rule: &str, moment: &Moment) -> store::Result<Outline> {
    let (mut outline, mut places) = (Outline::default(), 0);
    let level = moment.view.level();
    world.read()?.shapes(frame_of(&moment.view), level, moment.past, &mut |shape| {
        if places > MOST_PLACES || !style.rules_for(&shape, level).iter().any(|found| found.id == rule) {
            return Ok(());
        }
        for part in &shape.parts {
            places += part.len();
            let mut line: Vec<Spot> = part.iter().map(|place| place.map(from_place)).collect();
            match shape.geometry {
                Geometry::Point => outline.points.append(&mut line),
                Geometry::Line => outline.lines.push(line),
                Geometry::Area => {
                    line.extend(line.first().copied());
                    outline.lines.push(line);
                }
            }
        }
        Ok(())
    })?;
    Ok(outline)
}

/// The rule that draws the thing at a spot, the topmost one; that of the land or of the sea where there is nothing else.
pub fn rule_at(world: &World, style: &Style, view: &MapView, spot: Spot, past: Option<Revision>) -> store::Result<Picked> {
    let db = world.read()?;
    let level = view.level();
    let picked = |shape: &Shape| {
        let rule = style.rules_for(shape, level).first().map(|rule| rule.id.clone())?;
        Some(if style.rules().iter().any(|own| own.id == rule) { Picked::Rule(rule) } else { Picked::BuiltIn })
    };
    for found in objects_at(&db, style, view, spot, past)? {
        if let Some(rule) = db.shape(found.kind, found.id, past)?.as_ref().and_then(picked) {
            return Ok(rule);
        }
    }
    // the smallest that is around the spot: an island in a sea
    let mut ground: Option<(f64, Shape)> = None;
    let place = spot.map(|axis| (axis * u32::MAX as f64) as u32);
    db.shapes(Frame { min: place, max: place }, level, past, &mut |shape| {
        if shape.geometry == Geometry::Area && matches!(shape.tag("natural"), Some("land" | "sea")) {
            let rings: Vec<Vec<Spot>> = shape.parts.iter().map(|ring| ring.iter().map(|place| place.map(from_place)).collect()).collect();
            let width = osm::bbox(rings.iter().flatten().copied()).map_or(0.0, |[left, _, right, _]| right - left);
            if rings.iter().filter(|ring| osm::point_in_ring(spot, ring)).count() % 2 == 1 && ground.as_ref().is_none_or(|ground| width < ground.0) {
                ground = Some((width, shape));
            }
        }
        Ok(())
    })?;
    Ok(ground.as_ref().and_then(|ground| picked(&ground.1)).unwrap_or(Picked::Nothing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::spot_of;
    use egui::{pos2, vec2, Rect};
    use store::{Action, Change, Data};

    #[test]
    fn rules_are_found_from_the_map() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        let create = |id, tag: Option<(&str, &str)>, data| Change { action: Action::Create, id, version: 0, tags: tag.into_iter().map(|(key, value)| (key.into(), value.into())).collect(), data };
        // an island of 0.02 degrees, its coast with the land on the left, and a road from west to east
        let corners = [(0, 0), (0, 200_000), (200_000, 200_000), (200_000, 0), (100_000, 50_000), (100_000, 150_000)];
        let mut changes: Vec<Change> = (1..).zip(corners).map(|(id, (lat, lon))| create(-id, None, Data::Node { lat, lon })).collect();
        changes.push(create(-1, Some(("natural", "coastline")), Data::Way(vec![-1, -2, -3, -4, -1])));
        changes.push(create(-2, Some(("highway", "primary")), Data::Way(vec![-5, -6])));
        edit.upload(changeset, &changes).unwrap();
        edit.commit().unwrap();

        let style = Style::atlas();
        let view = MapView { center: spot_of(0.01, 0.01), zoom: 14.0, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)) };
        let moment = Moment { view, style: 0, revision: 1, past: None };
        let used = rules_used(&world, &style, &moment).unwrap();
        assert!(used.contains("primary") && used.contains("land") && !used.contains("motorway"), "{used:?}");
        let rule = |lat, lon| match rule_at(&world, &style, &view, spot_of(lat, lon), None).unwrap() {
            Picked::Rule(rule) => rule,
            Picked::BuiltIn => "built in".into(),
            Picked::Nothing => "nothing".into(),
        };
        assert_eq!([rule(0.01, 0.01), rule(0.005, 0.01), rule(-0.01, 0.01)], ["primary", "land", "nothing"]);
        let outline = outline_of(&world, &style, "primary", &moment).unwrap();
        assert_eq!((outline.lines.len(), outline.lines[0].len(), outline.points.len()), (1, 2, 0));
        assert!(outline_of(&world, &style, "motorway", &moment).unwrap().corners().is_none());
    }
}
