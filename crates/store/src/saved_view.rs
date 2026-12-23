//! Places kept to look at, and those a world suggests by itself.

use crate::edit::Edit;
use crate::query::Db;
use crate::shape::{Frame, Geometry, Place};
use crate::types::*;
use crate::{square, Result};
use std::collections::HashMap;

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`.
pub(crate) const TABLES: &str = "CREATE TABLE IF NOT EXISTS saved_view(rank INTEGER PRIMARY KEY, name TEXT NOT NULL, zoom REAL NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL);";

#[derive(Clone, PartialEq, Debug)]
pub struct SavedView {
    pub name: String,
    pub zoom: f64,
    /// The middle, in degrees.
    pub lat: f64,
    pub lon: f64,
}

/// Places worth looking at while a style changes, in degrees. None where the world has nothing of the kind.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Sights {
    /// Where the most nodes are.
    pub densest: Option<[f64; 2]>,
    /// The coast with the most around it.
    pub coast: Option<[f64; 2]>,
    /// Where the most and the largest roads meet.
    pub crossing: Option<[f64; 2]>,
}

/// Coasts looked at, taken all along those of the world.
const COASTS: usize = 200;
/// Large roads only show from here on.
const ZOOM_OF_ROADS: u8 = 10;

fn degrees(lat: i32, lon: i32) -> [f64; 2] {
    [lat as f64 / DEGREE, lon as f64 / DEGREE]
}

fn degrees_of(place: Place) -> [f64; 2] {
    let part = |axis: u32| axis as f64 / 4_294_967_296.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * part(place[1]))).sinh().atan().to_degrees();
    [lat, part(place[0]) * 360.0 - 180.0]
}

impl Db {
    /// None: nobody has kept, changed or removed any yet.
    pub fn saved_views(&self) -> Result<Option<Vec<SavedView>>> {
        if self.first("SELECT 1 FROM setting WHERE name='views_kept'", [], |_| Ok(()))?.is_none() {
            return Ok(None);
        }
        self.rows("SELECT name, zoom, lat, lon FROM saved_view ORDER BY rank", [], |row| Ok(SavedView { name: row.get(0)?, zoom: row.get(1)?, lat: row.get(2)?, lon: row.get(3)? })).map(Some)
    }

    /// Reads all the nodes: a second for millions of them.
    pub fn sights(&self) -> Result<Sights> {
        let fullest = self.first("SELECT square FROM node WHERE visible GROUP BY square ORDER BY count(*) DESC, square LIMIT 1", [], |row| Ok(row.get::<_, i64>(0)?))?;
        let densest = match fullest {
            Some(square) => self.first("SELECT avg(lat), avg(lon) FROM node WHERE visible AND square=?", [square], |row| Ok(degrees(row.get::<_, f64>(0)? as i32, row.get::<_, f64>(1)? as i32)))?,
            None => None,
        };
        Ok(Sights { densest, coast: self.busiest_coast()?, crossing: self.largest_crossing()? })
    }

    fn busiest_coast(&self) -> Result<Option<[f64; 2]>> {
        let ways = self.rows("SELECT first FROM coast_way ORDER BY way", [], |row| Ok(row.get::<_, i64>(0)?))?;
        let mut best = None;
        for &node in ways.iter().step_by(ways.len().div_ceil(COASTS).max(1)) {
            let Some(Data::Node { lat, lon }) = self.object(Kind::Node, node)?.map(|node| node.data) else { continue };
            // about two kilometres around
            let first = square::of(lat, lon) & !0xf;
            let around = self.first("SELECT count(*) FROM node WHERE visible AND square BETWEEN ? AND ?", [first, first | 0xf], |row| Ok(row.get::<_, i64>(0)?))?.unwrap_or(0);
            if best.is_none_or(|(most, _)| around > most) {
                best = Some((around, degrees(lat, lon)));
            }
        }
        Ok(best.map(|best| best.1))
    }

    fn largest_crossing(&self) -> Result<Option<[f64; 2]>> {
        // how many roads leave from each end of one, and their rank
        let mut ends: HashMap<Place, (u32, u32)> = HashMap::new();
        self.shapes(Frame { min: [0; 2], max: [u32::MAX; 2] }, ZOOM_OF_ROADS, None, &mut |shape| {
            let rank = match shape.tag("highway") {
                Some("motorway") => 6,
                Some("trunk") => 5,
                Some("primary") => 4,
                Some("secondary") => 3,
                Some("tertiary") => 2,
                _ => return Ok(()),
            };
            if shape.geometry == Geometry::Line {
                for line in &shape.parts {
                    for &end in line.first().into_iter().chain(line.last()) {
                        let end = ends.entry(end).or_default();
                        *end = (end.0 + 1, end.1 + rank);
                    }
                }
            }
            Ok(())
        })?;
        let best = ends.into_iter().filter(|(_, (roads, _))| *roads >= 3).max_by_key(|&(place, (_, rank))| (rank, place));
        Ok(best.map(|(place, _)| degrees_of(place)))
    }
}

impl Edit<'_> {
    /// All of them, in order, in place of the ones before.
    pub fn set_saved_views(&mut self, views: &[SavedView]) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO setting VALUES('views_kept', 1)", [])?;
        self.0.execute("DELETE FROM saved_view", [])?;
        let mut add = self.0.prepare("INSERT INTO saved_view(name, zoom, lat, lon) VALUES(?, ?, ?, ?)")?;
        for view in views {
            add.execute((&view.name, view.zoom, view.lat, view.lon))?;
        }
        Ok(())
    }

    /// After the others.
    pub fn add_saved_view(&mut self, view: &SavedView) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO setting VALUES('views_kept', 1)", [])?;
        self.0.execute("INSERT INTO saved_view(name, zoom, lat, lon) VALUES(?, ?, ?, ?)", (&view.name, view.zoom, view.lat, view.lon))?;
        Ok(())
    }

    /// The one at this place, whatever its name is now; if there are several there, the one with this name.
    fn rank_of(&self, view: &SavedView) -> Result<Option<i64>> {
        self.first("SELECT rank FROM saved_view WHERE zoom=? AND lat=? AND lon=? ORDER BY name<>?, rank LIMIT 1", (view.zoom, view.lat, view.lon, &view.name), |row| Ok(row.get(0)?))
    }

    /// False: it is no longer there.
    pub fn rename_saved_view(&mut self, view: &SavedView, name: &str) -> Result<bool> {
        let Some(rank) = self.rank_of(view)? else { return Ok(false) };
        self.0.execute("UPDATE saved_view SET name=? WHERE rank=?", (name, rank))?;
        Ok(true)
    }

    /// Nothing happens if it is no longer there.
    pub fn remove_saved_view(&mut self, view: &SavedView) -> Result<()> {
        if let Some(rank) = self.rank_of(view)? {
            self.0.execute("DELETE FROM saved_view WHERE rank=?", [rank])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Base, Change, NewWorld, World};

    #[test]
    fn views_are_kept_and_places_are_found() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Ocean, owner: "mvan" }).unwrap();
        assert_eq!((world.read().unwrap().sights().unwrap(), world.read().unwrap().saved_views().unwrap()), (Sights::default(), None));

        let create = |id: i64, tag: Option<(&str, &str)>, data| Change { action: Action::Create, id, version: 0, tags: tag.into_iter().map(|(key, value)| (key.into(), value.into())).collect(), data };
        let mut changes = Vec::new();
        // three roads that meet at 10, 10, and a crowd at 20, 20
        for (id, (lat, lon)) in [(1, (100_000_000, 100_000_000)), (2, (101_000_000, 100_000_000)), (3, (100_000_000, 101_000_000)), (4, (99_000_000, 99_000_000))] {
            changes.push(create(-id, None, Data::Node { lat, lon }));
        }
        changes.extend([2, 3, 4].map(|end| create(-end, Some(("highway", "primary")), Data::Way(vec![-1, -end]))));
        changes.extend((10..30).map(|id| create(-id, None, Data::Node { lat: 200_000_000 + id as i32, lon: 200_000_000 })));
        changes.push(create(-40, None, Data::Node { lat: 300_000_000, lon: 300_000_000 }));
        changes.push(create(-41, None, Data::Node { lat: 301_000_000, lon: 300_000_000 }));
        changes.push(create(-9, Some(("natural", "coastline")), Data::Way(vec![-40, -41])));
        let mut edit = world.write().unwrap();
        let changeset = edit.open_changeset(1, &vec![]).unwrap();
        edit.upload(changeset, &changes).unwrap();
        edit.commit().unwrap();
        let sights = world.read().unwrap().sights().unwrap();
        for (found, [lat, lon]) in [(sights.densest, [20.0, 20.0]), (sights.coast, [30.0, 30.0]), (sights.crossing, [10.0, 10.0])] {
            let found = found.unwrap();
            assert!((found[0] - lat).abs() < 0.001 && (found[1] - lon).abs() < 0.001, "{sights:?}");
        }

        let views = [("b", 14.5), ("a", 3.0)].map(|(name, zoom)| SavedView { name: name.into(), zoom, lat: 43.4, lon: -3.7 });
        for views in [&views[..], &views[1..], &[]] {
            let mut edit = world.write().unwrap();
            edit.set_saved_views(views).unwrap();
            edit.commit().unwrap();
            assert_eq!(world.read().unwrap().saved_views().unwrap().as_deref(), Some(views));
        }
    }
}
