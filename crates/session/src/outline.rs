//! The real geometry of objects, to be drawn over the map.

use crate::geometry::{from_place, MapSpot};
use crate::wire::wire;
use std::collections::HashSet;
use store::{Data, Db, Kind, Revision};

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Outline {
    pub lines: Vec<Vec<MapSpot>>,
    pub points: Vec<MapSpot>,
}
wire!(struct Outline { lines, points });

impl Outline {
    /// As it is, or as it was after an upload; as it was last if it is deleted then, and nothing if it never was. That of a
    /// relation holds all its members. Reads every node.
    pub(crate) fn of_object(db: &Db, kind: Kind, id: i64, at: Option<Revision>) -> store::Result<Outline> {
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
    pub fn corners(&self) -> Option<[MapSpot; 2]> {
        osm::bbox(self.lines.iter().flatten().chain(&self.points).copied()).map(|[left, top, right, bottom]| [[left, top], [right, bottom]])
    }

    fn count(&self) -> usize {
        self.lines.iter().map(Vec::len).sum::<usize>() + self.points.len()
    }

    /// Leaves out what is closer than `step` to the place kept before, and the lines that become a dot.
    fn thin(&mut self, step: f64) {
        for line in &mut self.lines {
            let end = line.last().copied();
            keep_apart(line, step);
            if let (Some(end), Some(&last)) = (end, line.last())
                && last != end
            {
                line.push(end);
            }
        }
        self.lines.retain(|line| line.len() > 2 || line.len() == 2 && is_apart(line[0], line[1], step));
        keep_apart(&mut self.points, step);
    }
}

fn is_apart(a: MapSpot, b: MapSpot, step: f64) -> bool {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) >= step
}

fn keep_apart(places: &mut Vec<MapSpot>, step: f64) {
    let mut last: Option<MapSpot> = None;
    places.retain(|&place| {
        let is_kept = last.is_none_or(|last| is_apart(last, place, step));
        if is_kept {
            last = Some(place);
        }
        is_kept
    });
}

/// What to ask of an outline from another computer: 320 KB.
pub const MOST_PLACES_FROM_AFAR: u32 = 20_000;
/// Half a metre at the equator.
const FINEST_STEP: f64 = 1.0 / (1u32 << 26) as f64;

/// Makes them coarser, all alike, until they hold at most `most_places` together.
pub(crate) fn lighten<'a>(outlines: impl Iterator<Item = &'a mut Outline>, most_places: u32) {
    let mut outlines: Vec<&mut Outline> = outlines.collect();
    let mut step = FINEST_STEP;
    while outlines.iter().map(|outline| outline.count()).sum::<usize>() > most_places as usize && step < 1.0 {
        outlines.iter_mut().for_each(|outline| outline.thin(step));
        step *= 2.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn a_country_is_made_light() {
        // a ring of 100,000 places, and a thousand houses in it
        let around = |centre: MapSpot, radius: f64, count: usize| -> Vec<MapSpot> {
            (0..=count).map(|i| (i % count) as f64 / count as f64 * std::f64::consts::TAU).map(|angle| [centre[0] + radius * angle.cos(), centre[1] + radius * angle.sin()]).collect()
        };
        let mut lines = vec![around([0.5, 0.5], 0.01, 100_000)];
        lines.extend((0..1000).map(|i| around([0.5 + i as f64 * 1e-6, 0.5], 1e-7, 4)));
        let country = Outline { lines, points: vec![[0.5, 0.5]] };
        let (mut whole, mut light) = (country.clone(), country.clone());
        lighten([&mut whole].into_iter(), u32::MAX);
        assert_eq!(whole, country);
        lighten([&mut light].into_iter(), 20_000);
        assert!((5_000..=20_000).contains(&light.count()), "{}", light.count());
        let ring = &light.lines[0];
        assert_eq!((ring[0], ring[ring.len() - 1]), (country.lines[0][0], country.lines[0][0]), "still closed");
        // more things than places: it ends all the same
        let mut points: Vec<Outline> = (0..10).map(|i| Outline { lines: vec![], points: vec![[i as f64 / 10.0, 0.0]] }).collect();
        lighten(points.iter_mut(), 3);
        assert_eq!(points.iter().map(Outline::count).sum::<usize>(), 10);
    }
}
