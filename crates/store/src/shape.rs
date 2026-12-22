//! What is drawn: objects assembled into points, lines and areas, projected on the square of the web map, and simplified
//! for the zooms where they show. They are prepared when data arrive, so that drawing a tile only reads.
//!
//! Each shape is valid from the revision that made it until the one that replaced it, like the versions of objects.

mod coast;
mod cut;
mod follow;
pub(crate) mod meaning;
mod prepare;
mod redrawn;
mod rings;
pub(crate) mod build;
pub mod rules;
#[cfg(test)]
mod rebuild_tests;

pub use coast::OpenCoast;
pub use cut::is_cut;
pub(crate) use redrawn::merge;
pub use redrawn::Redrawn;
pub use rings::OpenRing;

use crate::query::Db;
use crate::types::*;
use crate::world::Base;
use crate::{blob, Error, Result};
use rusqlite::OptionalExtension;

/// A place on the square of the web map (Web Mercator): column and row, 2^32 across, row 0 in the north. One unit is
/// about 1 cm.
pub type Place = [u32; 2];

/// (first zoom, last zoom) of each band. A shape is stored once per band where it shows, simplified for the band's last
/// zoom; the last band is exact.
pub const BANDS: [(u8, u8); 5] = [(0, 5), (6, 8), (9, 11), (12, 13), (14, 20)];

/// Beyond, shapes are those of this zoom.
pub const LAST_ZOOM: u8 = BANDS[BANDS.len() - 1].1;

/// The band of a zoom.
fn band(zoom: u8) -> (u8, u8) {
    *BANDS.iter().find(|band| zoom <= band.1).unwrap_or(&BANDS[BANDS.len() - 1])
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Geometry {
    Point,
    Line,
    /// Its rings are closed, without repeating their first place; holes are what an even number of rings covers.
    Area,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shape {
    /// The object it comes from: what a click on the map finds. For land and sea, `natural=land` or `natural=sea`, a way
    /// of the coast; it has a line of its own too, and a large one comes in several pieces.
    pub kind: Kind,
    pub id: i64,
    pub geometry: Geometry,
    pub tags: Tags,
    /// By key of an invented tag, the one it is drawn like when a style does not know it (see dictionary.rs).
    pub models: Vec<(String, Tag)>,
    /// One place for a point, one list for a line, outer and inner rings together for an area.
    pub parts: Vec<Vec<Place>>,
}

impl Shape {
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.as_str())
    }
}

/// A box of places, bounds included.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Frame {
    pub min: Place,
    pub max: Place,
}

impl Frame {
    fn of(parts: &[Vec<Place>]) -> Frame {
        let empty = Frame { min: [u32::MAX; 2], max: [0; 2] };
        parts.iter().flatten().fold(empty, |frame, &place| frame.union(Frame { min: place, max: place }))
    }

    fn union(self, other: Frame) -> Frame {
        Frame { min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])], max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])] }
    }

    /// Its larger side.
    fn size(self) -> f64 {
        (self.max[0] - self.min[0]).max(self.max[1] - self.min[1]) as f64
    }

    /// The place of its centre along the Morton curve (see square.rs): neighbours mostly follow each other.
    fn morton(self) -> u64 {
        let spread = |axis: usize| {
            let mut value = (self.min[axis] as u64 + self.max[axis] as u64) / 2;
            for (shift, mask) in [(16, 0x0000_ffff_0000_ffff), (8, 0x00ff_00ff_00ff_00ff), (4, 0x0f0f_0f0f_0f0f_0f0f), (2, 0x3333_3333_3333_3333), (1, 0x5555_5555_5555_5555)] {
                value = (value | value << shift) & mask;
            }
            value
        };
        spread(0) | spread(1) << 1
    }

    /// min_x, max_x, min_y, max_y as the R*Trees hold them: signed, in the same order.
    fn to_tree(self) -> [i32; 4] {
        [self.min[0], self.max[0], self.min[1], self.max[1]].map(|value| (value ^ 1 << 31) as i32)
    }

    fn from_tree(bounds: [i32; 4]) -> Frame {
        let [min_x, max_x, min_y, max_y] = bounds.map(|value| value as u32 ^ 1 << 31);
        Frame { min: [min_x, min_y], max: [max_x, max_y] }
    }
}

/// Latitudes beyond 85.0511° are brought back to the edge of the square.
pub fn project(lat: i32, lon: i32) -> Place {
    let (lat, lon) = ((lat as f64 / DEGREE).clamp(-85.051_128_78, 85.051_128_78).to_radians(), lon as f64 / DEGREE);
    let side = 4_294_967_296.0;
    let row = 0.5 - (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln() / std::f64::consts::TAU;
    // `as` stops at the bounds of u32
    [((lon / 360.0 + 0.5) * side) as u32, (row * side) as u32]
}

/// Units of `Place` per pixel, with tiles of 256 pixels.
pub fn units_per_pixel(zoom: u8) -> f64 {
    16_777_216.0 / (1u64 << zoom) as f64
}

const TOUCHES: &str = "b.max_x>=?1 AND b.min_x<=?2 AND b.max_y>=?3 AND b.min_y<=?4 AND b.min_zoom<=?5 AND b.max_zoom>=?5";

impl Db {
    /// The shapes to draw in a frame at a zoom, as they were at a revision or, with None, as they are now: those whose own
    /// frame touches it. In no particular order, but for land and sea, which come in the order to paint them: each one over
    /// those before, and all under the rest (see `is_cut` for their edges). In an `Edit`, those of the current upload come when it ends.
    pub fn shapes(&self, frame: Frame, zoom: u8, at: Option<Revision>, visit: &mut dyn FnMut(Shape) -> Result<()>) -> Result<()> {
        let [min_x, max_x, min_y, max_y] = frame.to_tree();
        let zoom = zoom.min(LAST_ZOOM);
        let base = self.settings()?.base;
        let mut coasts: Vec<(u8, Shape)> = Vec::new();
        let mut show = |kind: i64, id: i64, data: &[u8]| {
            let blob::Drawn { geometry, depth, tags, models, parts, .. } = blob::to_shape(data)?;
            if matches!(kind, coast::COAST | coast::KEPT) {
                let is_land = (depth % 2 == 0) == (base == Base::Ocean);
                let tags = vec![("natural".into(), if is_land { "land" } else { "sea" }.into())];
                coasts.push((depth, Shape { kind: Kind::Way, id, geometry, tags, models: Vec::new(), parts }));
                return Ok(());
            }
            let kind = *Kind::ALL.get(kind as usize).ok_or_else(|| Error::Damaged("kind of a shape".into()))?;
            visit(Shape { kind, id, geometry, tags, models, parts })
        };
        // CROSS JOIN: SQLite keeps this order, the tree first
        let mut statement = self.0.prepare_cached(&format!("SELECT s.kind, s.object, s.data FROM shape_box b CROSS JOIN shape s ON s.id=b.id WHERE {TOUCHES} AND s.revision<=?6"))?;
        let mut rows = statement.query((min_x, max_x, min_y, max_y, zoom, at.unwrap_or(Revision::MAX)))?;
        while let Some(row) = rows.next()? {
            show(row.get(0)?, row.get(1)?, row.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?)?;
        }
        if let Some(at) = at {
            let mut statement = self
                .0.prepare_cached(&format!("SELECT s.kind, s.object, s.data, s.until FROM old_shape_box b CROSS JOIN old_shape s ON s.id=b.id WHERE {TOUCHES} AND b.first_revision<=?6 AND b.last_revision>=?6"))?;
            let mut rows = statement.query((min_x, max_x, min_y, max_y, zoom, at))?;
            while let Some(row) = rows.next()? {
                let (kind, id) = (row.get(0)?, row.get(1)?);
                show(kind, id, &self.old_shape_data(kind, id, zoom, row.get(3)?, row.get(2)?)?)?;
            }
        }
        coasts.sort_by_key(|coast| coast.0);
        coasts.into_iter().try_for_each(|coast| visit(coast.1))
    }

    /// What is drawn of one object from the last band of zooms on, its exact geometry, at a revision or, with None, now.
    pub fn shape(&self, kind: Kind, id: i64, at: Option<Revision>) -> Result<Option<Shape>> {
        let (zoom, at) = (band(LAST_ZOOM).0, at.unwrap_or(Revision::MAX));
        let read = |row: &rusqlite::Row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Revision>(1)?));
        let data = match self.first("SELECT data, 0 FROM shape WHERE kind=? AND object=? AND zoom>=? AND revision<=?", (kind as i64, id, zoom, at), read)? {
            Some((data, _)) => data,
            None => match self.first("SELECT data, until FROM old_shape WHERE kind=?1 AND object=?2 AND zoom>=?3 AND revision<=?4 AND until>?4", (kind as i64, id, zoom, at), read)? {
                Some((data, until)) => self.old_shape_data(kind as i64, id, LAST_ZOOM, until, data)?,
                None => return Ok(None),
            },
        };
        let blob::Drawn { geometry, tags, models, parts, .. } = blob::to_shape(&data)?;
        Ok(Some(Shape { kind, id, geometry, tags, models, parts }))
    }

    /// The blob of an ended shape, which may only say how it differs from the one that replaced it in `until`, which may
    /// itself...
    fn old_shape_data(&self, kind: i64, id: i64, zoom: u8, mut until: Revision, mut data: Vec<u8>) -> Result<Vec<u8>> {
        let (first, last) = band(zoom);
        let mut splices = Vec::new();
        while blob::is_splice(&data) {
            splices.push(data);
            (data, until) = self
                .0
                .prepare_cached(
                    "SELECT data, until FROM old_shape WHERE kind=?1 AND object=?2 AND revision=?3 AND zoom BETWEEN ?4 AND ?5
                     UNION ALL SELECT data, 0 FROM shape WHERE kind=?1 AND object=?2 AND revision=?3 AND zoom BETWEEN ?4 AND ?5",
                )?
                .query_row((kind, id, until, first, last), |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?
                .ok_or_else(|| Error::Damaged(format!("no shape after an old one of {kind} {id}")))?;
        }
        splices.iter().rev().try_fold(data, |new, splice| blob::unsplice(splice, &new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_like_web_maps() {
        assert_eq!(project(0, 0), [1 << 31, 1 << 31]);
        assert_eq!((project(900_000_000, -1_800_000_000)[0], project(-900_000_000, 1_800_000_000)), (0, [u32::MAX, u32::MAX]));
        // from the formula of the OpenStreetMap wiki, written with asinh: tile 16/33473/23928 holds the centre of Montpellier
        let place = project(436_110_000, 38_770_000);
        assert_eq!((place[0] >> 16, place[1] >> 16), (33473, 23928));
        assert_eq!(units_per_pixel(16) * 256.0, 65536.0);
    }

    #[test]
    fn frames_fit_the_trees() {
        let frame = Frame { min: [0, 1 << 31], max: [(1 << 31) - 1, u32::MAX] };
        assert_eq!(frame.to_tree(), [i32::MIN, -1, 0, i32::MAX]);
        assert_eq!(Frame::from_tree(frame.to_tree()), frame);
        assert_eq!((band(0), band(5), band(6), band(14), band(30)), ((0, 5), (0, 5), (6, 8), (14, 20), (14, 20)));
    }
}
