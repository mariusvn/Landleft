//! Where the window looks: a spot of the world's square, and a zoom that may stand between two levels of pictures.

use egui::{Pos2, Rect, Vec2};
use map::TILE;
use store::Area;

/// A place on the square of the web map, from 0 to 1 starting at its north-west corner.
pub type Spot = [f64; 2];

pub const LAST_ZOOM: f64 = 22.0;
/// Closer, pictures are only enlarged.
const LAST_LEVEL: f64 = store::LAST_ZOOM as f64;
/// As in rosm, a notch of the wheel or a press of `+` is half a level.
const STEPS_PER_LEVEL: f64 = 2.0;
/// How close a world of a single house is shown when it is opened.
const LAST_ZOOM_OF_FIT: f64 = 18.0;
const EQUATOR_METRES: f64 = std::f64::consts::TAU * osm::EARTH_RADIUS_METRES;

fn to_mercator(spot: Spot) -> [f64; 2] {
    [(spot[0] - 0.5) * EQUATOR_METRES, (0.5 - spot[1]) * EQUATOR_METRES]
}

/// From a column or a row of a `store::Place`.
pub fn from_place(axis: u32) -> f64 {
    axis as f64 / 4_294_967_296.0
}

pub fn spot_of(lat: f64, lon: f64) -> Spot {
    store::project((lat * store::DEGREE) as i32, (lon * store::DEGREE) as i32).map(from_place)
}

pub fn lat_lon(spot: Spot) -> (f64, f64) {
    osm::mercator_to_latlon(to_mercator(spot))
}

/// North-west and south-east corners.
pub fn corners(area: Area) -> [Spot; 2] {
    let corner = |lat, lon| store::project(lat, lon).map(from_place);
    [corner(area.max_lat, area.min_lon), corner(area.min_lat, area.max_lon)]
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MapView {
    pub center: Spot,
    /// The whole world is 256 × 2^zoom points wide.
    pub zoom: f64,
    /// Where the map is in the window.
    pub rect: Rect,
}

impl MapView {
    /// As much of the world as shows without a border around it.
    pub fn whole_world(rect: Rect) -> MapView {
        let zoom = (rect.size().max_elem() as f64 / TILE as f64).log2();
        MapView { center: [0.5; 2], zoom: ((zoom * STEPS_PER_LEVEL).ceil() / STEPS_PER_LEVEL).clamp(0.0, LAST_ZOOM), rect }
    }

    /// Width of the whole world, in points.
    fn world_side(&self) -> f64 {
        TILE as f64 * self.zoom.exp2()
    }

    pub fn to_spot(self, at: Pos2) -> Spot {
        let from_center = at - self.rect.center();
        [self.center[0] + from_center.x as f64 / self.world_side(), self.center[1] + from_center.y as f64 / self.world_side()]
    }

    /// Where a spot is in the window, however far it is. The whole map moves by whole pixels, so that a picture at its own
    /// size stays sharp.
    pub fn to_points(&self, spot: Spot, pixels_per_point: f32) -> [f64; 2] {
        let scale = pixels_per_point as f64;
        let axis = |spot: f64, center: f64, screen_center: f32| {
            let start = (screen_center as f64 * scale - center * self.world_side() * scale).round();
            (spot * self.world_side() * scale + start) / scale
        };
        [axis(spot[0], self.center[0], self.rect.center().x), axis(spot[1], self.center[1], self.rect.center().y)]
    }

    /// Where a rectangle of the world is in the window.
    pub fn place(&self, [min, max]: [Spot; 2], pixels_per_point: f32) -> Rect {
        let place = |spot: Spot| {
            let [x, y] = self.to_points(spot, pixels_per_point);
            Pos2::new(x as f32, y as f32)
        };
        Rect::from_min_max(place(min), place(max))
    }

    fn set_center(&mut self, center: Spot) {
        self.center = center.map(|axis| axis.clamp(0.0, 1.0));
    }

    /// The spot under `anchor` stays there.
    pub fn zoom_to(&mut self, zoom: f64, anchor: Pos2) {
        let before = self.to_spot(anchor);
        self.zoom = zoom.clamp(0.0, LAST_ZOOM);
        let after = self.to_spot(anchor);
        self.set_center([self.center[0] + before[0] - after[0], self.center[1] + before[1] - after[1]]);
    }

    /// Notches of the wheel: they end on half levels, even after a pinch.
    pub fn zoom_by_steps(&mut self, steps: i32, anchor: Pos2) {
        self.zoom_to(((self.zoom * STEPS_PER_LEVEL).round() + steps as f64) / STEPS_PER_LEVEL, anchor);
    }

    /// Moves the map with the hand that holds it.
    pub fn pan(&mut self, delta: Vec2) {
        let side = self.world_side();
        self.set_center([self.center[0] - delta.x as f64 / side, self.center[1] - delta.y as f64 / side]);
    }

    /// The closest half level that shows the whole rectangle and a margin.
    pub fn fit(&mut self, [min, max]: [Spot; 2]) {
        self.set_center([(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0]);
        let side = |axis: usize, points: f32| points as f64 / 1.1 / (max[axis] - min[axis]).max(1e-12);
        let zoom = (side(0, self.rect.width()).min(side(1, self.rect.height())) / TILE as f64).log2();
        self.zoom = ((zoom * STEPS_PER_LEVEL).floor() / STEPS_PER_LEVEL).clamp(0.0, LAST_ZOOM_OF_FIT);
    }

    /// The level whose pictures are the nearest to their own size.
    pub fn level(&self) -> u8 {
        self.zoom.round().min(LAST_LEVEL) as u8
    }

    /// Those that show, or are less than `margin` points away, when the world is cut in `per_side` × `per_side` squares.
    /// The nearest to the centre first.
    pub fn squares(&self, per_side: u32, margin: f32) -> Vec<[u32; 2]> {
        let area = self.rect.expand(margin);
        let (min, max) = (self.to_spot(area.min), self.to_spot(area.max));
        let range = |axis: usize| {
            let square = |spot: f64| spot.clamp(0.0, 1.0) * per_side as f64;
            let first = (square(min[axis]) as u32).min(per_side - 1);
            first..=(square(max[axis]).ceil() as u32).saturating_sub(1).max(first)
        };
        let mut squares: Vec<[u32; 2]> = range(1).flat_map(|y| range(0).map(move |x| [x, y])).collect();
        let distance = |square: &[u32; 2]| {
            let axis = |i: usize| square[i] as f64 + 0.5 - self.center[i] * per_side as f64;
            axis(0).hypot(axis(1))
        };
        squares.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        squares
    }

    /// Real metres, at the centre of the view.
    pub fn metres_per_point(&self) -> f64 {
        EQUATOR_METRES / self.world_side() / osm::mercator_scale_factor(to_mercator(self.center))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(zoom: f64) -> MapView {
        MapView { center: spot_of(43.41, 3.7), zoom, rect: Rect::from_min_size(Pos2::new(36.0, 90.0), Vec2::new(1224.0, 846.0)) }
    }

    #[test]
    fn coordinates_go_there_and_back() {
        for (lat, lon) in [(0.0, 0.0), (43.413029, 3.713465), (-51.7, -179.9)] {
            let (lat_after, lon_after) = lat_lon(spot_of(lat, lon));
            assert!((lat - lat_after).abs() < 1e-6 && (lon - lon_after).abs() < 1e-6, "{lat_after} {lon_after}");
        }
        assert_eq!(spot_of(0.0, 0.0), [0.5, 0.5]);
        // 40,075 km on 256 points, less by the cosine of the latitude
        assert!((view(14.0).metres_per_point() - 6.94).abs() < 0.01, "{}", view(14.0).metres_per_point());
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer() {
        let anchor = Pos2::new(123.0, 777.0);
        for zoom in [0.7, 15.3, 22.0] {
            let mut view = view(14.0);
            let before = view.to_spot(anchor);
            view.zoom_to(zoom, anchor);
            if zoom > 3.0 {
                let after = view.to_spot(anchor);
                assert!((0..2).all(|i| (before[i] - after[i]).abs() < 1e-12), "{zoom}");
            }
            assert!((0..2).all(|i| (0.0..=1.0).contains(&view.center[i])));
        }
        let mut view = view(14.2);
        view.zoom_by_steps(1, anchor);
        assert_eq!(view.zoom, 14.5);
        view.zoom_by_steps(-100, anchor);
        assert_eq!(view.zoom, 0.0);
        view.zoom_by_steps(100, anchor);
        assert_eq!((view.zoom, view.level()), (22.0, 20));
    }

    #[test]
    fn the_map_follows_the_hand() {
        let mut view = view(15.5);
        let held = view.to_spot(Pos2::new(200.0, 300.0));
        view.pan(Vec2::new(35.0, -12.0));
        let after = view.to_spot(Pos2::new(235.0, 288.0));
        assert!((0..2).all(|i| (held[i] - after[i]).abs() < 1e-12));
        // the world cannot be lost
        view.pan(Vec2::splat(1e9));
        assert_eq!(view.center, [0.0, 0.0]);
    }

    #[test]
    fn fits_a_rectangle() {
        let mut view = view(3.0);
        let area = Area { min_lat: 433_000_000, min_lon: 36_000_000, max_lat: 434_000_000, max_lon: 38_000_000 };
        view.fit(corners(area));
        let placed = view.place(corners(area), 1.0);
        assert!(view.rect.contains_rect(placed) && placed.width() > view.rect.width() / 2.0, "{placed}");
        view.fit(corners(Area::point(0, 0)));
        assert_eq!((view.zoom, view.center), (18.0, [0.5, 0.5]));
        let world = MapView::whole_world(view.rect);
        assert!(world.zoom == 2.5 && world.place([[0.0; 2], [1.0; 2]], 1.0).contains_rect(view.rect));
    }

    #[test]
    fn squares_cover_the_window() {
        for zoom in [0.0, 1.5, 9.0, 14.5, 20.0] {
            let view = view(zoom);
            let per_side = (1u32 << view.level()).div_ceil(8);
            let squares = view.squares(per_side, 0.0);
            assert!(!squares.is_empty() && squares.len() <= 6, "{zoom}: {squares:?}");
            let covered = squares.iter().map(|&[x, y]| {
                let edge = |i: u32| i as f64 / per_side as f64;
                view.place([[edge(x), edge(y)], [edge(x + 1), edge(y + 1)]], 1.0).intersect(view.rect)
            });
            let world = view.place([[0.0; 2], [1.0; 2]], 1.0).intersect(view.rect);
            assert!((covered.map(|rect| rect.area()).sum::<f32>() - world.area()).abs() < world.area() * 1e-4, "{zoom}");
            // the centre is in the first one
            assert_eq!(squares[0], view.center.map(|axis| (axis * per_side as f64) as u32));
        }
        // a corner of the world
        let mut view = view(16.0);
        view.center = [1.0, 1.0];
        assert_eq!(view.squares(8192, 0.0)[0], [8191, 8191]);
    }

    #[test]
    fn a_picture_at_its_own_size_is_on_whole_pixels() {
        let edge = |x: u32| x as f64 / 8192.0;
        for pixels_per_point in [1.0, 2.0] {
            let placed = view(14.0).place([[edge(4180), edge(2990)], [edge(4181), edge(2991)]], pixels_per_point);
            assert_eq!(placed.size(), Vec2::splat(512.0));
            assert_eq!((placed.min.x * pixels_per_point).fract(), 0.0);
        }
    }
}
