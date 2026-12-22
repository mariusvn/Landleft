//! Where uploads changed the drawing: what a cache of tiles must draw again.

use super::{Frame, LAST_ZOOM};
use crate::query::Db;
use crate::types::Revision;
use crate::Result;

/// The drawing changed in this frame at these zooms, first and last included. The last zoom of all, 20, stands for those
/// beyond.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Redrawn {
    pub frame: Frame,
    pub first_zoom: u8,
    pub last_zoom: u8,
}

/// Frames kept for one upload, and given for any number of them.
const MAX_FRAMES: usize = 100;
/// Latest frames that a new one may join.
const NEIGHBOURS: usize = 8;

impl Redrawn {
    fn union(self, other: Redrawn) -> Redrawn {
        Redrawn { frame: self.frame.union(other.frame), first_zoom: self.first_zoom.min(other.first_zoom), last_zoom: self.last_zoom.max(other.last_zoom) }
    }

    /// Blocks of 2048 pixels to draw again, all zooms together.
    fn cost(self) -> f64 {
        let along = |axis: usize, block: f64| (self.frame.max[axis] - self.frame.min[axis]) as f64 / block + 1.0;
        (self.first_zoom..=self.last_zoom).map(|zoom| super::units_per_pixel(zoom) * 2048.0).map(|block| along(0, block) * along(1, block)).sum()
    }
}

/// Joins frames as long as it does not give more to draw, then more and more roughly until there are few.
pub fn merge(mut changes: Vec<Redrawn>) -> Vec<Redrawn> {
    // a little more than nothing, for the roundings
    let mut slack = 1.001;
    loop {
        let count = changes.len();
        changes.sort_by_cached_key(|change| change.frame.morton());
        let mut merged: Vec<(Redrawn, f64)> = Vec::new();
        for change in changes {
            let cost = change.cost();
            let joined = merged.iter_mut().rev().take(NEIGHBOURS).find_map(|place| {
                let union = change.union(place.0);
                let together = union.cost();
                (together <= slack * (place.1 + cost)).then_some((place, union, together))
            });
            match joined {
                Some((place, union, cost)) => *place = (union, cost),
                None => merged.push((change, cost)),
            }
        }
        changes = merged.into_iter().map(|(change, _)| change).collect();
        // what was joined may now join others
        if changes.len() == count {
            if count <= MAX_FRAMES {
                return changes;
            }
            slack *= 2.0;
        }
    }
}

impl Db {
    pub(crate) fn save_redrawn(&self, revision: Revision, changes: Vec<Redrawn>) -> Result<()> {
        let mut add = self.0.prepare_cached("INSERT INTO redrawn VALUES(?, ?, ?, ?, ?, ?, ?, ?)")?;
        for (number, Redrawn { frame: Frame { min, max }, first_zoom, last_zoom }) in merge(changes).into_iter().enumerate() {
            add.execute((revision, number as i64, min[0], min[1], max[0], max[1], first_zoom, last_zoom))?;
        }
        Ok(())
    }

    /// Where the drawing changed since a revision, by any upload after it: the frames of the shapes that came, went or
    /// changed, before and after. Several are joined when that costs little, so they may cover a bit more; a hundred at most.
    /// What a style draws outside of a shape's frame (width, name, icon) is for the caller to add.
    pub fn redrawn_since(&self, revision: Revision) -> Result<Vec<Redrawn>> {
        let changes = self.rows("SELECT min_x, min_y, max_x, max_y, first_zoom, last_zoom FROM redrawn WHERE revision>?", [revision], |row| {
            let frame = Frame { min: [row.get(0)?, row.get(1)?], max: [row.get(2)?, row.get(3)?] };
            Ok(Redrawn { frame, first_zoom: row.get(4)?, last_zoom: row.get::<_, u8>(5)?.min(LAST_ZOOM) })
        })?;
        Ok(merge(changes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covers(all: &[Redrawn], one: &Redrawn) -> bool {
        (one.first_zoom..=one.last_zoom).all(|zoom| all.iter().any(|r| (r.first_zoom..=r.last_zoom).contains(&zoom) && r.frame.union(one.frame) == r.frame))
    }

    #[test]
    fn joins_what_is_close() {
        let change = |x: u32, size: u32, first_zoom, last_zoom| Redrawn { frame: Frame { min: [x, 0], max: [x + size, size] }, first_zoom, last_zoom };
        // the bands of one object, then two houses of a street
        assert_eq!(merge(vec![change(0, 90, 14, 20), change(0, 90, 6, 8), change(0, 90, 9, 13)]), [change(0, 90, 6, 20)]);
        assert_eq!(merge(vec![change(0, 90, 14, 20), change(1000, 90, 14, 20)]).len(), 1);
        // two towns, and a country at low zooms with a house at high ones
        assert_eq!(merge(vec![change(0, 90, 14, 20), change(1 << 28, 90, 14, 20)]).len(), 2);
        assert_eq!(merge(vec![change(0, 1 << 29, 0, 5), change(0, 90, 14, 20)]).len(), 2);
        assert_eq!(merge(vec![]), []);
        // houses all over the world
        let many: Vec<Redrawn> = (0..5000u32).map(|i| change(i.wrapping_mul(2654435761) >> 1, 90, (i % 14) as u8, 20)).collect();
        let merged = merge(many.clone());
        assert!(merged.len() <= MAX_FRAMES && many.iter().all(|change| covers(&merged, change)), "{}", merged.len());
    }
}
