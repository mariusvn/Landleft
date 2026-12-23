//! Places on the square of the web map, and real distances between them.

use store::Area;

/// From 0 to 1, starting at the north-west corner of the square.
pub type MapSpot = [f64; 2];

pub const EQUATOR_METRES: f64 = std::f64::consts::TAU * osm::EARTH_RADIUS_METRES;
/// Of the map projection for areas, as in JOSM's measurement plugin.
const AREA_EARTH_RADIUS_METRES: f64 = 6_367_000.0;

pub fn to_mercator(spot: MapSpot) -> [f64; 2] {
    [(spot[0] - 0.5) * EQUATOR_METRES, (0.5 - spot[1]) * EQUATOR_METRES]
}

/// From a column or a row of a `store::Place`.
pub fn from_place(axis: u32) -> f64 {
    axis as f64 / 4_294_967_296.0
}

pub fn lat_lon(spot: MapSpot) -> (f64, f64) {
    osm::mercator_to_latlon(to_mercator(spot))
}

/// North-west and south-east corners.
pub fn corners(area: Area) -> [MapSpot; 2] {
    let corner = |lat, lon| store::project(lat, lon).map(from_place);
    [corner(area.max_lat, area.min_lon), corner(area.min_lat, area.max_lon)]
}

/// Along a great circle, in metres.
pub fn distance(a: MapSpot, b: MapSpot) -> f64 {
    let ((lat, lon), (other_lat, other_lon)) = (lat_lon(a), lat_lon(b));
    let half = |degrees: f64| (degrees.to_radians() / 2.0).sin().powi(2);
    let h = half(other_lat - lat) + lat.to_radians().cos() * other_lat.to_radians().cos() * half(other_lon - lon);
    2.0 * osm::EARTH_RADIUS_METRES * h.sqrt().min(1.0).asin()
}

pub fn path_length(path: &[MapSpot]) -> f64 {
    path.windows(2).map(|pair| distance(pair[0], pair[1])).sum()
}

/// In square metres; the first spot may be repeated at the end or not.
pub fn ring_area(ring: &[MapSpot]) -> f64 {
    let projected = |spot: MapSpot| {
        let (lat, lon) = lat_lon(spot);
        [lon.to_radians() * lat.to_radians().cos() * AREA_EARTH_RADIUS_METRES, lat.to_radians() * AREA_EARTH_RADIUS_METRES]
    };
    let doubled: f64 = ring
        .iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(&a, &b)| {
            let (a, b) = (projected(a), projected(b));
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    (doubled / 2.0).abs()
}
