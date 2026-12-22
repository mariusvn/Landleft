//! Land and sea. Each closed ring of `natural=coastline` ways is one area, land or sea by turns: its depth is the number of
//! rings around it, and the base of the world is what surrounds those of depth 0. The direction of the ways never matters.
//!
//! **Broken rings.** A coastline that does not close fills nothing. But when an upload opens a ring, its last correct
//! shape is *kept*:
//! - a ring is kept if, after the upload, at least one of the ways it was made of is still a coastline and is in no ring
//!   (it is *loose*). A ring made with ways of a shape already kept is not: the older shape still stands for them;
//! - a kept shape goes as soon as none of the ways it was made of is loose: they are in rings again, whichever ones, or are
//!   not coastlines any more. Ways drawn later do not count;
//! - meanwhile it counts as a ring around others, but not around (or inside) those made with its own ways.
//!
//! **Rings that touch or cross.** Rings are joined at the ends of ways only. A ring is around another one when it is larger
//! (then: when its number is higher) and holds one chosen point inside the other: no two rings are each around the other,
//! and the answer depends on nothing but these two.

use super::prepare::{self, Coast, Prepared};
use super::redrawn::Redrawn;
use super::rings::{chain, join, loose_ends};
use super::{band, Frame, Geometry, Place, LAST_ZOOM};
use crate::query::Db;
use crate::types::*;
use crate::world::Base;
use crate::{blob, Result};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// `shape.kind` of land and sea, where the kinds of objects are 0 to 2. `object` is the lowest way of the ring.
pub const COAST: i64 = 3;
/// The same, for a shape that is kept.
pub const KEPT: i64 = 4;

/// A coastline that does not close.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct OpenCoast {
    /// The nodes to join.
    pub ends: [i64; 2],
    /// Between them, in metres.
    pub distance: f64,
}

/// A way that an upload may have made a coastline, changed or removed.
pub struct TouchedWay {
    pub id: i64,
    /// Its first and last nodes if it is a coastline now.
    pub ends: Option<[i64; 2]>,
    /// Its nodes are others, or elsewhere.
    pub is_redrawn: bool,
}

/// Ways one after the other, and whether each is taken backwards. Always the same for the same ways: from the lowest one,
/// in its direction.
pub type CoastRing = Vec<(i64, bool)>;

/// The rings of some coastlines. For the same answer as with those of the whole world, none may be missing that touches one
/// of these by an end.
pub fn rings_of(ways: &BTreeMap<i64, [i64; 2]>) -> Vec<CoastRing> {
    let (ids, ends): (Vec<i64>, Vec<[i64; 2]>) = ways.iter().unzip();
    let in_order = |mut ring: Vec<(usize, bool)>| {
        let lowest = (0..ring.len()).min_by_key(|&i| ring[i].0).unwrap_or(0);
        ring.rotate_left(lowest);
        if ring[0].1 {
            ring[1..].reverse();
            ring.iter_mut().for_each(|way| way.1 = !way.1);
        }
        ring.into_iter().map(|(way, backwards)| (ids[way], backwards)).collect()
    };
    join(&ends).0.into_iter().map(in_order).collect()
}

/// Whether a point is inside a ring. Its `y` is never a whole number, so no corner is at the same height.
pub fn is_inside(ring: &[Place], [x, y]: [f64; 2]) -> bool {
    crossings(ring, y).filter(|&crossing| crossing > x).count() % 2 == 1
}

/// Where a ring crosses a horizontal line.
pub fn crossings(ring: &[Place], y: f64) -> impl Iterator<Item = f64> {
    let next = ring.iter().cycle().skip(1);
    ring.iter().zip(next).filter_map(move |(&a, &b)| {
        // the same number whichever way the edge goes
        let (low, high) = if a[1] < b[1] { (a, b) } else { (b, a) };
        let ([low_x, low_y], [high_x, high_y]) = (low.map(f64::from), high.map(f64::from));
        (low_y < y && high_y > y).then(|| low_x + (y - low_y) / (high_y - low_y) * (high_x - low_x))
    })
}

/// A present row of `shape` that shows land or sea.
struct Row {
    id: i64,
    revision: Revision,
    zoom: u8,
    data: Vec<u8>,
}

/// A row of `coast_ring`.
#[derive(Clone, Copy)]
struct Known {
    way: i64,
    is_kept: bool,
    depth: usize,
    area: i64,
    point: [f64; 2],
}

fn kind_of(is_kept: bool) -> i64 {
    if is_kept { KEPT } else { COAST }
}

const KNOWN: &str = "way, kept, depth, area, x, y FROM coast_ring";

fn known(row: &rusqlite::Row) -> Result<Known> {
    Ok(Known { way: row.get(0)?, is_kept: row.get(1)?, depth: row.get::<_, i64>(2)? as usize, area: row.get(3)?, point: [row.get(4)?, row.get(5)?] })
}

impl Db {
    /// The coastlines that do not close, in the whole world.
    pub fn open_coasts(&self) -> Result<Vec<OpenCoast>> {
        let loose = self.rows("SELECT first, last FROM coast_way WHERE ring IS NULL ORDER BY way", [], |row| Ok([row.get(0)?, row.get(1)?]))?;
        let mut open = Vec::new();
        for ends in loose_ends(&loose) {
            let mut places = [(0.0, 0.0); 2];
            for (node, place) in ends.iter().zip(&mut places) {
                if let Some(Object { data: Data::Node { lat, lon }, .. }) = self.object(Kind::Node, *node)? {
                    *place = ((lat as f64 / DEGREE).to_radians(), (lon as f64 / DEGREE).to_radians());
                }
            }
            let [(lat, lon), (other_lat, other_lon)] = places;
            let half = |angle: f64| (angle / 2.0).sin().powi(2);
            let distance = 2.0 * 6_371_008.8 * (half(other_lat - lat) + lat.cos() * other_lat.cos() * half(other_lon - lon)).sqrt().min(1.0).asin();
            open.push(OpenCoast { ends, distance });
        }
        Ok(open)
    }

    /// The ways of closed coasts that do not have the land on their left, as OpenStreetMap wants it.
    pub(crate) fn coasts_to_reverse(&self) -> Result<HashSet<i64>> {
        let ways = self.rows("SELECT way, first, last FROM coast_way WHERE ring IS NOT NULL", [], |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?])))?;
        let is_ocean = self.settings()?.base == Base::Ocean;
        let mut wrong = HashSet::new();
        for ring in rings_of(&ways.into_iter().collect()) {
            // one that goes around nothing has no depth
            let Some(Known { depth, .. }) = self.known_ring(ring[0].0, false)? else { continue };
            let is_land = (depth % 2 == 0) == is_ocean;
            let places = self.coast_places(&ring)?;
            let places = chain(places.iter().map(|(way, backwards)| (&way[..], *backwards)));
            let twice: i128 = places.iter().zip(places.iter().cycle().skip(1)).map(|(a, b)| a[0] as i128 * b[1] as i128 - b[0] as i128 * a[1] as i128).sum();
            // rows go down: a negative surface turns to the left, around the land
            let is_right = (twice < 0) == is_land;
            wrong.extend(ring.into_iter().filter(|&(_, backwards)| backwards == is_right).map(|way| way.0));
        }
        Ok(wrong)
    }

    /// Land and sea after an upload, once the shapes of the ways themselves are written.
    pub(super) fn update_coasts(&self, revision: Revision, touched: Vec<TouchedWay>, redrawn: &mut Vec<Redrawn>) -> Result<()> {
        let mut moved = BTreeSet::new();
        // the ways to join again, with the ring each one was in; the nodes where to look for others
        let mut ring_before: BTreeMap<i64, Option<i64>> = BTreeMap::new();
        let mut nodes: Vec<i64> = Vec::new();
        for way in touched {
            let before = self.first("SELECT first, last, ring FROM coast_way WHERE way=?", [way.id], |row| Ok(([row.get(0)?, row.get(1)?], row.get(2)?)))?;
            if before.is_some() && way.is_redrawn {
                moved.insert(way.id);
            }
            if before.map(|before| before.0) == way.ends {
                continue;
            }
            ring_before.insert(way.id, before.and_then(|before| before.1));
            nodes.extend([before.map(|before| before.0), way.ends].into_iter().flatten().flatten());
            match way.ends {
                Some([first, last]) => self.0.prepare_cached("INSERT INTO coast_way VALUES(?, ?, ?, NULL) ON CONFLICT DO UPDATE SET first=excluded.first, last=excluded.last")?.execute((way.id, first, last))?,
                None => self.0.prepare_cached("DELETE FROM coast_way WHERE way=?")?.execute([way.id])?,
            };
        }
        if ring_before.is_empty() && moved.is_empty() {
            return Ok(());
        }

        // everything that holds by the ends to what changed
        let mut together: BTreeMap<i64, [i64; 2]> = BTreeMap::new();
        let mut seen: BTreeSet<i64> = nodes.iter().copied().collect();
        while let Some(node) = nodes.pop() {
            for (way, ends, ring) in self.rows("SELECT way, first, last, ring FROM coast_way WHERE first=?1 OR last=?1", [node], |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?], row.get(3)?)))? {
                if together.insert(way, ends).is_none() {
                    ring_before.entry(way).or_insert(ring);
                    nodes.extend(ends.into_iter().filter(|&end| seen.insert(end)));
                }
            }
        }
        let rings_now = rings_of(&together);
        let mut ring_now: HashMap<i64, i64> = HashMap::new();
        for ring in &rings_now {
            ring_now.extend(ring.iter().map(|way| (way.0, ring[0].0)));
        }
        let mut before: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
        for (&way, &ring) in &ring_before {
            if let Some(ring) = ring {
                before.entry(ring).or_default().insert(way);
            }
            let now = ring_now.get(&way);
            if together.contains_key(&way) && now != ring.as_ref() {
                self.0.prepare_cached("UPDATE coast_way SET ring=? WHERE way=?")?.execute((now, way))?;
            }
        }

        // rings whose depth may be another one: (way, is kept)
        let mut affected: BTreeSet<(i64, bool)> = BTreeSet::new();
        // shapes that go, unless the ring of the same way takes their place: (kind, way)
        let mut going: BTreeSet<(i64, i64)> = BTreeSet::new();
        let kept = self.rows("SELECT way FROM coast_ring WHERE kept=1", [], |row| Ok(row.get::<_, i64>(0)?))?;
        for ring in kept {
            let is_loose = "SELECT 1 FROM kept_way k CROSS JOIN coast_way w ON w.way=k.way WHERE k.ring=? AND w.ring IS NULL LIMIT 1";
            if !self.0.prepare_cached(is_loose)?.exists([ring])? {
                self.0.prepare_cached("DELETE FROM kept_way WHERE ring=?")?.execute([ring])?;
                going.insert((KEPT, ring));
            }
        }
        for (&ring, ways) in &before {
            if rings_now.iter().any(|now| now[0].0 == ring && now.len() == ways.len() && now.iter().all(|way| ways.contains(&way.0))) {
                continue;
            }
            let is_open = ways.iter().any(|way| together.contains_key(way) && !ring_now.contains_key(way));
            let mut has_kept = self.0.prepare_cached("SELECT 1 FROM kept_way WHERE way=?")?;
            let mut is_free = true;
            for way in ways {
                is_free &= !has_kept.exists([way])?;
            }
            if is_open && is_free && self.known_ring(ring, false)?.is_some() {
                // the shape kept until now under the same number goes first
                if going.remove(&(KEPT, ring)) {
                    self.end_coast(revision, KEPT, ring, redrawn, &mut affected)?;
                }
                self.0.prepare_cached("UPDATE shape SET kind=? WHERE kind=? AND object=?")?.execute((KEPT, COAST, ring))?;
                self.0.prepare_cached("UPDATE coast_ring SET kept=1 WHERE kept=0 AND way=?")?.execute([ring])?;
                for way in ways {
                    self.0.prepare_cached("INSERT INTO kept_way VALUES(?, ?)")?.execute((way, ring))?;
                }
            } else {
                going.insert((COAST, ring));
            }
        }

        let mut to_draw: Vec<CoastRing> = Vec::new();
        for ring in rings_now {
            let is_same = before.get(&ring[0].0).is_some_and(|ways| ways.len() == ring.len() && ring.iter().all(|way| ways.contains(&way.0)));
            if !is_same || ring.iter().any(|way| moved.contains(&way.0)) {
                to_draw.push(ring);
            }
        }
        // the rings where nodes only moved
        let mut only_moved = BTreeSet::new();
        for way in moved.iter().filter(|way| !together.contains_key(way)) {
            only_moved.extend(self.first("SELECT ring FROM coast_way WHERE way=?", [way], |row| Ok(row.get::<_, Option<i64>>(0)?))?.flatten());
        }
        for ring in only_moved {
            let ways = self.rows("SELECT way, first, last FROM coast_way WHERE ring=?", [ring], |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?])))?;
            to_draw.extend(rings_of(&ways.into_iter().collect()));
        }

        for ring in to_draw {
            let way = ring[0].0;
            let mut old = self.coast_rows(COAST, way)?;
            let mut last_known = self.known_ring(way, false)?;
            if going.remove(&(KEPT, way)) {
                let kept = self.coast_rows(KEPT, way)?;
                self.0.prepare_cached("UPDATE shape SET kind=? WHERE kind=? AND object=?")?.execute((COAST, KEPT, way))?;
                old.extend(kept);
                last_known = last_known.or(self.known_ring(way, true)?);
                self.forget_ring(way, true)?;
            }
            going.remove(&(COAST, way));
            let drawn = prepare::of_coast(&self.coast_places(&ring)?);
            let depth = last_known.map_or(0, |known| known.depth);
            let (rows, areas) = match drawn {
                Some(Coast { rows, area, point }) => {
                    self.save_ring(way, depth, area, point)?;
                    affected.insert((way, false));
                    (rows, last_known.map(|known| (known.area.min(area), known.area.max(area))))
                }
                None => {
                    self.forget_ring(way, false)?;
                    (Vec::new(), None)
                }
            };
            let changed = self.replace_coast(revision, way, old, rows, depth, redrawn)?;
            self.find_rings_in(changed, &mut affected)?;
            if let Some((smallest, largest)) = areas.filter(|areas| areas.0 < areas.1) {
                affected.extend(self.rows("SELECT way, kept FROM coast_ring WHERE area BETWEEN ? AND ?", (smallest, largest), |row| Ok((row.get(0)?, row.get(1)?)))?);
            }
        }
        for (kind, way) in going {
            self.end_coast(revision, kind, way, redrawn, &mut affected)?;
        }
        // these ignore each other, as long as they share ways
        affected.extend(self.rows("SELECT way, kept FROM coast_ring WHERE kept=1", [], |row| Ok((row.get(0)?, row.get(1)?)))?);
        affected.extend(self.rows("SELECT DISTINCT w.ring, 0 FROM kept_way k CROSS JOIN coast_way w ON w.way=k.way WHERE w.ring IS NOT NULL", [], |row| Ok((row.get(0)?, row.get(1)?)))?);
        for (way, is_kept) in affected {
            if let Some(ring) = self.known_ring(way, is_kept)? {
                self.settle_depth(revision, ring, redrawn)?;
            }
        }
        Ok(())
    }

    fn end_coast(&self, revision: Revision, kind: i64, way: i64, redrawn: &mut Vec<Redrawn>, affected: &mut BTreeSet<(i64, bool)>) -> Result<()> {
        self.forget_ring(way, kind == KEPT)?;
        let changed = self.replace_coast(revision, way, self.coast_rows(kind, way)?, Vec::new(), 0, redrawn)?;
        self.find_rings_in(changed, affected)
    }

    /// Where the nodes of each way of a ring are, from the exact shape that each one has just been given: thousands of rows
    /// instead of a million nodes.
    fn coast_places(&self, ring: &CoastRing) -> Result<Vec<(Vec<Place>, bool)>> {
        let mut blobs = Vec::with_capacity(ring.len());
        for &(way, _) in ring {
            blobs.push(self.first("SELECT data FROM shape WHERE kind=? AND object=? AND zoom>=?", (Kind::Way as i64, way, band(LAST_ZOOM).0), |row| Ok(row.get::<_, Vec<u8>>(0)?))?);
        }
        let from_shape = |data: Vec<u8>| -> Result<Vec<Place>> {
            let mut drawn = blob::to_shape(&data)?;
            let mut places = drawn.parts.pop().unwrap_or_default();
            if drawn.geometry == Geometry::Area {
                places.extend(places.first().copied());
            }
            Ok(places)
        };
        let mut found = blobs.into_par_iter().map(|data| data.map(from_shape).transpose()).collect::<Result<Vec<_>>>()?;
        // all its nodes at the same place: it has no shape
        for (places, &(way, _)) in found.iter_mut().zip(ring) {
            if places.is_none()
                && let Some(Object { data: Data::Way(nodes), .. }) = self.object(Kind::Way, way)?
            {
                *places = Some(self.places(&nodes)?);
            }
        }
        Ok(found.into_iter().map(Option::unwrap_or_default).zip(ring.iter().map(|way| way.1)).collect())
    }

    fn coast_rows(&self, kind: i64, way: i64) -> Result<Vec<Row>> {
        self.rows("SELECT id, revision, zoom, data FROM shape WHERE kind=? AND object=?", (kind, way), |row| Ok(Row { id: row.get(0)?, revision: row.get(1)?, zoom: row.get(2)?, data: row.get(3)? }))
    }

    fn known_ring(&self, way: i64, is_kept: bool) -> Result<Option<Known>> {
        self.first(&format!("SELECT {KNOWN} WHERE kept=? AND way=?"), (is_kept, way), known)
    }

    pub(super) fn save_ring(&self, way: i64, depth: usize, area: i64, [x, y]: [f64; 2]) -> Result<()> {
        self.0.prepare_cached("INSERT OR REPLACE INTO coast_ring(way, kept, depth, area, x, y) VALUES(?, 0, ?, ?, ?, ?)")?.execute((way, depth as i64, area, x, y))?;
        Ok(())
    }

    fn forget_ring(&self, way: i64, is_kept: bool) -> Result<()> {
        self.0.prepare_cached("DELETE FROM coast_ring WHERE kept=? AND way=?")?.execute((is_kept, way))?;
        Ok(())
    }

    /// The rings whose chosen point is in a frame.
    fn find_rings_in(&self, frame: Option<Frame>, found: &mut BTreeSet<(i64, bool)>) -> Result<()> {
        let Some(Frame { min, max }) = frame else { return Ok(()) };
        found.extend(self.rows("SELECT way, kept FROM coast_ring WHERE y BETWEEN ? AND ? AND x BETWEEN ? AND ?", (min[1], max[1], min[0], max[0]), |row| Ok((row.get(0)?, row.get(1)?)))?);
        Ok(())
    }

    /// Writes the pieces of a ring that are not among `old`, and ends those of `old` that are no more. Returns where it changed.
    fn replace_coast(&self, revision: Revision, way: i64, old: Vec<Row>, new: Vec<Prepared>, depth: usize, redrawn: &mut Vec<Redrawn>) -> Result<Option<Frame>> {
        let mut new: HashMap<(u8, Vec<u8>), Frame> = new.into_iter().map(|piece| ((piece.zoom, blob::with_depth(piece.data, depth)), piece.frame)).collect();
        let mut old: Vec<Row> = old.into_iter().filter_map(|row| {
            let key = (row.zoom, row.data);
            new.remove(&key).is_none().then_some(Row { id: row.id, revision: row.revision, zoom: key.0, data: key.1 })
        }).collect();
        let mut new: Vec<Prepared> = new.into_iter().map(|((zoom, data), frame)| Prepared { zoom, frame, data }).collect();
        // neighbours take the place of neighbours in the file, always in the same order
        new.sort_unstable_by(|a, b| (band(b.zoom), b.frame.morton(), &b.data).cmp(&(band(a.zoom), a.frame.morton(), &a.data)));
        old.sort_unstable_by_key(|row| (band(row.zoom), row.id));
        let mut changed: Option<Frame> = None;
        let mut redraw = |frame: Frame, zoom: u8| {
            redrawn.push(Redrawn { frame, first_zoom: zoom, last_zoom: band(zoom).1 });
            if band(zoom).1 == LAST_ZOOM {
                changed = Some(changed.map_or(frame, |changed| changed.union(frame)));
            }
        };
        for row in old {
            redraw(self.archive_shape(revision, COAST, way, row.id, row.revision, row.zoom, &row.data)?, row.zoom);
            match new.pop_if(|next| band(next.zoom) == band(row.zoom)) {
                Some(next) => {
                    redraw(next.frame, next.zoom);
                    self.put_shape(revision, row.id, &next)?;
                }
                None => self.remove_shape(row.id)?,
            }
        }
        for next in new {
            redraw(next.frame, next.zoom);
            self.add_shape(revision, COAST, way, &next)?;
        }
        Ok(changed)
    }

    /// Counts again the rings around one, and writes its shapes if they are now of the other kind, or painted later.
    fn settle_depth(&self, revision: Revision, ring: Known, redrawn: &mut Vec<Redrawn>) -> Result<()> {
        let [x, y] = ring.point;
        // the pieces of a ring do not overlap: at most one holds the point
        let around = self.rows(
            "SELECT s.data, r.way, r.kept, r.area FROM shape_box b CROSS JOIN shape s ON s.id=b.id CROSS JOIN coast_ring r ON r.way=s.object AND r.kept=(s.kind=4)
             WHERE b.max_x>=?1 AND b.min_x<=?2 AND b.max_y>=?3 AND b.min_y<=?4 AND b.max_zoom=?5 AND s.kind>=3",
            (tree(x.ceil()), tree(x.floor()), tree(y.ceil()), tree(y.floor()), LAST_ZOOM),
            |row| {
                let (way, is_kept, area) = (row.get(1)?, row.get(2)?, row.get(3)?);
                if (area, way, is_kept) <= (ring.area, ring.way, ring.is_kept) {
                    return Ok(None);
                }
                let drawn = blob::to_shape(row.get_ref(0)?.as_blob().map_err(rusqlite::Error::from)?)?;
                let is_around = drawn.parts.iter().filter(|part| is_inside(part, ring.point)).count() % 2 == 1;
                Ok(is_around.then_some((way, is_kept)))
            },
        )?;
        let mut depth = 0;
        for (way, is_kept) in around.into_iter().flatten() {
            let share = |kept: i64, other: i64| Ok::<bool, crate::Error>(self.0.prepare_cached("SELECT 1 FROM kept_way k CROSS JOIN coast_way w ON w.way=k.way WHERE k.ring=? AND w.ring=? LIMIT 1")?.exists((kept, other))?);
            let are_strangers = match (is_kept, ring.is_kept) {
                (true, false) => !share(way, ring.way)?,
                (false, true) => !share(ring.way, way)?,
                _ => true,
            };
            depth += are_strangers as usize;
        }
        if depth == ring.depth {
            return Ok(());
        }
        self.0.prepare_cached("UPDATE coast_ring SET depth=? WHERE kept=? AND way=?")?.execute((depth as i64, ring.is_kept, ring.way))?;
        for row in self.coast_rows(kind_of(ring.is_kept), ring.way)? {
            // what this same upload wrote was never seen
            if row.revision != revision {
                let frame = self.archive_shape(revision, kind_of(ring.is_kept), ring.way, row.id, row.revision, row.zoom, &row.data)?;
                redrawn.push(Redrawn { frame, first_zoom: row.zoom, last_zoom: band(row.zoom).1 });
            }
            self.0.prepare_cached("UPDATE shape SET revision=?, data=? WHERE id=?")?.execute((revision, blob::with_depth(row.data, depth), row.id))?;
        }
        Ok(())
    }

    /// The depths of all the rings, whose shapes were written as if there were none around.
    pub(super) fn settle_depths(&self, revision: Revision) -> Result<()> {
        for ring in self.rows(&format!("SELECT {KNOWN}"), [], known)? {
            self.settle_depth(revision, ring, &mut Vec::new())?;
        }
        Ok(())
    }
}

/// A coordinate as the R*Trees hold it.
fn tree(value: f64) -> i64 {
    value as i64 - (1 << 31)
}
