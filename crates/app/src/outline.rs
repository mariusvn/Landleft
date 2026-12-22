//! The real geometry of an object, drawn over the map.

use crate::view::{from_place, MapView, Spot};
use egui::{Color32, Painter, Pos2, Shape, Stroke};
use std::collections::HashSet;
use store::{Data, Db, Kind, Revision};

/// Of the selected object.
pub const SELECTED: Color32 = Color32::from_rgb(0x1f, 0x62, 0xd0);
const EDGE: Stroke = Stroke { width: 7.0, color: Color32::from_rgba_premultiplied(220, 220, 220, 220) };
const LINE_WIDTH: f32 = 3.0;

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Outline {
    pub lines: Vec<Vec<Spot>>,
    pub points: Vec<Spot>,
}

impl Outline {
    /// As it is, or as it was after an upload; as it was last if it is deleted then, and nothing if it never was. That of a
    /// relation holds all its members. Reads every node: not for the window's thread.
    pub fn of_object(db: &Db, kind: Kind, id: i64, at: Option<Revision>) -> store::Result<Outline> {
        let mut outline = Outline::default();
        let mut at = at.unwrap_or(Revision::MAX);
        if let Some(object) = db.object_at(kind, id, at)?.filter(|object| !object.visible) {
            at = object.revision - 1;
        }
        outline.add(db, kind, id, at, &mut HashSet::new())?;
        Ok(outline)
    }

    fn add(&mut self, db: &Db, kind: Kind, id: i64, at: Revision, seen: &mut HashSet<(Kind, i64)>) -> store::Result<()> {
        if !seen.insert((kind, id)) {
            return Ok(());
        }
        match db.object_at(kind, id, at)?.filter(|object| object.visible).map(|object| object.data) {
            Some(Data::Node { lat, lon }) => self.points.push(store::project(lat, lon).map(from_place)),
            Some(Data::Way(nodes)) => {
                let mut line = Vec::with_capacity(nodes.len());
                for node in nodes {
                    if let Some(Data::Node { lat, lon }) = db.object_at(Kind::Node, node, at)?.map(|node| node.data) {
                        line.push(store::project(lat, lon).map(from_place));
                    }
                }
                self.lines.push(line);
            }
            Some(Data::Relation(members)) => {
                for member in members {
                    self.add(db, member.kind, member.id, at, seen)?;
                }
            }
            None => {}
        }
        Ok(())
    }

    /// North-west and south-east; None when there is nothing.
    pub fn corners(&self) -> Option<[Spot; 2]> {
        osm::bbox(self.lines.iter().flatten().chain(&self.points).copied()).map(|[left, top, right, bottom]| [[left, top], [right, bottom]])
    }

    /// Over a light edge, to be seen on any map.
    pub fn draw(&self, painter: &Painter, view: &MapView, colour: Color32) {
        let pixels_per_point = painter.ctx().pixels_per_point();
        let lines: Vec<Vec<Pos2>> = self.lines.iter().flat_map(|line| visible_parts(line, view, pixels_per_point)).collect();
        for stroke in [EDGE, Stroke::new(LINE_WIDTH, colour)] {
            painter.extend(lines.iter().map(|line| Shape::line(line.clone(), stroke)));
        }
        for &spot in &self.points {
            let [x, y] = view.to_points(spot, pixels_per_point);
            let at = Pos2::new(x as f32, y as f32);
            if view.rect.expand(8.0).contains(at) {
                painter.circle_stroke(at, 7.0, EDGE);
                painter.circle_stroke(at, 7.0, Stroke::new(LINE_WIDTH, colour));
            }
        }
    }
}

/// What shows of a line in the window, without the places closer than a point to the one before: a country has a hundred
/// thousand of them. Cut before it becomes `f32`, which is too rough far from the window.
fn visible_parts(line: &[Spot], view: &MapView, pixels_per_point: f32) -> Vec<Vec<Pos2>> {
    let area = view.rect.expand(8.0);
    let mut places: Vec<[f64; 2]> = Vec::new();
    for (i, &spot) in line.iter().enumerate() {
        let place = view.to_points(spot, pixels_per_point);
        if i + 1 == line.len() || places.last().is_none_or(|last| (last[0] - place[0]).abs().max((last[1] - place[1]).abs()) >= 1.0) {
            places.push(place);
        }
    }
    let mut parts: Vec<Vec<Pos2>> = Vec::new();
    let mut last_end = None;
    for pair in places.windows(2) {
        let Some([start, end]) = cut([pair[0], pair[1]], [area.left() as f64, area.top() as f64], [area.right() as f64, area.bottom() as f64]) else { continue };
        let to_pos = |place: [f64; 2]| Pos2::new(place[0] as f32, place[1] as f32);
        match parts.last_mut().filter(|_| last_end == Some(start)) {
            Some(part) => part.push(to_pos(end)),
            None => parts.push(vec![to_pos(start), to_pos(end)]),
        }
        last_end = Some(end);
    }
    parts
}

/// The part of a segment inside a rectangle (Liang and Barsky).
fn cut([a, b]: [[f64; 2]; 2], min: [f64; 2], max: [f64; 2]) -> Option<[[f64; 2]; 2]> {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for axis in 0..2 {
        let along = b[axis] - a[axis];
        if along == 0.0 {
            if !(min[axis]..=max[axis]).contains(&a[axis]) {
                return None;
            }
            continue;
        }
        let (enter, leave) = ((min[axis] - a[axis]) / along, (max[axis] - a[axis]) / along);
        (from, to) = (from.max(enter.min(leave)), to.min(enter.max(leave)));
    }
    let at = |part: f64| if part == 0.0 { a } else if part == 1.0 { b } else { [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part] };
    (from <= to).then(|| [at(from), at(to)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect};
    use store::{Action, Change, Member, World};

    /// A way of two nodes, then moved, then deleted: revisions 1, 2 and 3.
    fn world_with_history(directory: &std::path::Path) -> World {
        let world = World::create(&directory.join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let send = |changes: &[Change]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, changes).unwrap();
            edit.commit().unwrap();
        };
        let node = |lat, lon| Data::Node { lat, lon };
        let change = |action, id, version, data| Change { action, id, version, tags: vec![], data };
        let members = vec![Member { kind: Kind::Way, id: -1, role: String::new() }, Member { kind: Kind::Node, id: -1, role: String::new() }];
        send(&[
            change(Action::Create, -1, 0, node(0, 0)),
            change(Action::Create, -2, 0, node(0, 900_000_000)),
            change(Action::Create, -1, 0, Data::Way(vec![-1, -2])),
            change(Action::Create, -1, 0, Data::Relation(members)),
        ]);
        send(&[change(Action::Modify, 2, 1, node(0, 450_000_000))]);
        send(&[change(Action::Delete { if_unused: false }, 1, 1, Data::Relation(vec![])), change(Action::Delete { if_unused: false }, 1, 1, Data::Way(vec![]))]);
        world
    }

    #[test]
    fn follows_the_object_through_time() {
        let directory = tempfile::tempdir().unwrap();
        let world = world_with_history(directory.path());
        let db = world.read().unwrap();
        let way = |at| Outline::of_object(&db, Kind::Way, 1, at).unwrap().lines;
        assert_eq!(way(Some(1)), [[[0.5, 0.5], [0.75, 0.5]]]);
        assert_eq!(way(Some(2)), [[[0.5, 0.5], [0.625, 0.5]]]);
        assert_eq!(way(None), way(Some(2)), "deleted: as it was last");
        let relation = Outline::of_object(&db, Kind::Relation, 1, Some(1)).unwrap();
        assert_eq!(relation.corners(), Some([[0.5, 0.5], [0.75, 0.5]]));
        assert_eq!((relation.lines, relation.points), (way(Some(1)), vec![[0.5, 0.5]]));
        assert_eq!(Outline::of_object(&db, Kind::Way, 9, None).unwrap().corners(), None);
    }

    #[test]
    fn only_what_shows_is_drawn() {
        let view = MapView { center: [0.5, 0.5], zoom: 22.0, rect: Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(800.0, 600.0)) };
        // across the window, from a side of the world to the other
        let across = visible_parts(&[[0.0, 0.5], [1.0, 0.5]], &view, 1.0);
        assert_eq!(across, [[pos2(-8.0, 300.0), pos2(808.0, 300.0)]]);
        assert!(visible_parts(&[[0.0, 0.4], [1.0, 0.4]], &view, 1.0).is_empty());
        // out and in again
        let bay = [[0.5, 0.5], [0.6, 0.5], [0.6, 0.5000001], [0.5, 0.5000001]];
        assert_eq!(visible_parts(&bay, &view, 1.0).len(), 2);
        // seen from afar, a street is a dot
        let far = MapView { zoom: 2.0, ..view };
        let street: Vec<Spot> = (0..1000).map(|i| [0.5 + i as f64 * 1e-7, 0.5]).collect();
        assert_eq!(visible_parts(&street, &far, 1.0).iter().map(Vec::len).collect::<Vec<_>>(), [2]);
    }
}
