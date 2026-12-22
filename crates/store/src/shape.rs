//! What is drawn: objects assembled into points, lines and areas, projected on the square of the web map, and simplified
//! for the zooms where they show. They are prepared when data arrive, so that drawing a tile only reads.
//!
//! Each shape is valid from the revision that made it until the one that replaced it, like the versions of objects.

use crate::query::Db;
use crate::types::*;
use crate::Result;

/// A place on the square of the web map (Web Mercator): column and row, 2^32 across, row 0 in the north. One unit is
/// about 1 cm.
pub type Place = [u32; 2];

/// (first zoom, last zoom) of each band. A shape is stored once per band where it shows, simplified for the band's last
/// zoom; the last band is exact.
pub const BANDS: [(u8, u8); 5] = [(0, 5), (6, 8), (9, 11), (12, 13), (14, 20)];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Geometry {
    Point,
    Line,
    /// Its rings are closed, without repeating their first place; holes are what an even number of rings covers.
    Area,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shape {
    /// The object it comes from: what a click on the map finds.
    pub kind: Kind,
    pub id: i64,
    pub geometry: Geometry,
    pub tags: Tags,
    /// One place for a point, one list for a line, outer and inner rings together for an area.
    pub parts: Vec<Vec<Place>>,
}

impl Shape {
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.as_str())
    }
}

/// A box of places, bounds included.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Frame {
    pub min: Place,
    pub max: Place,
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

impl Db {
    /// The shapes to draw in a frame at a zoom, as they were at a revision or, with None, as they are now: those whose own
    /// frame touches it. In no particular order.
    pub fn shapes(&self, _frame: Frame, _zoom: u8, _at: Option<Revision>, _visit: &mut dyn FnMut(Shape) -> Result<()>) -> Result<()> {
        todo!("block D1")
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
}
