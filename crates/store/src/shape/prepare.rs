//! From an object and its places to what is stored for each band of zooms. The same for an upload and an import.

use super::meaning::Meanings;
use super::{coast, cut, rings, units_per_pixel, Frame, Geometry, Place, BANDS, LAST_ZOOM};
use crate::blob;
use crate::types::Tags;
use rayon::prelude::*;

/// Pixels an area must reach to be drawn.
const SMALLEST_AREA: f64 = 2.5;
/// Pixels a simplified shape may be away from the real one.
const TOLERANCE: f64 = 0.4;
/// Places from which the bands are worth preparing at the same time.
const MANY_PLACES: usize = 20_000;

/// A row of `shape`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Prepared {
    /// The first zoom of its band where it shows; it does until the last one.
    pub zoom: u8,
    pub frame: Frame,
    pub data: Vec<u8>,
}

pub fn of_node(tags: &Tags, place: Place, meanings: &Meanings) -> Vec<Prepared> {
    prepare(tags, meanings, Geometry::Point, vec![vec![place]], false)
}

/// The tags a way is drawn with. Relations know better than the ways of a border which divisions it separates, so
/// `border_level`, the lowest one of those that hold it, replaces its own `admin_level`. A way has one shape even when it is
/// a river and a border: a click finds one object, and the style sees all there is to know about it.
pub fn way_tags(mut tags: Tags, border_level: Option<u8>) -> Tags {
    if let Some(level) = border_level {
        tags.retain(|tag| tag.0 != "admin_level");
        tags.push(("admin_level".into(), level.to_string()));
    }
    tags
}

/// `tags` from `way_tags`, `places` those of its nodes.
pub fn of_way(tags: &Tags, nodes: &[i64], mut places: Vec<Place>, meanings: &Meanings) -> Vec<Prepared> {
    if nodes.len() > 3 && nodes.first() == nodes.last() && meanings.is_area(tags) {
        places.pop();
        prepare(tags, meanings, Geometry::Area, vec![places], false)
    } else {
        prepare(tags, meanings, Geometry::Line, vec![places], false)
    }
}

/// `is_whole`: the rings hold every node of every member way.
pub fn of_relation(tags: &Tags, rings: Vec<Vec<Place>>, is_whole: bool, meanings: &Meanings) -> Vec<Prepared> {
    prepare(tags, meanings, Geometry::Area, rings, is_whole)
}

/// A closed ring of coastlines.
#[derive(Clone)]
pub struct Coast {
    /// Without tags: whether it is land or sea depends on its depth. A large ring is cut into pieces (see cut.rs).
    pub rows: Vec<Prepared>,
    /// To compare it with others: an eighth of twice its surface, which fits 63 bits.
    pub area: i64,
    /// Somewhere inside, never on a whole row.
    pub point: [f64; 2],
}

/// The ways of the ring, in order, and whether each is taken backwards. None when it goes around nothing. Each way is
/// simplified alone: land ends exactly where the line of the coast is drawn, at every zoom.
pub fn of_coast(ways: &[(Vec<Place>, bool)]) -> Option<Coast> {
    let exact = rings::chain(ways.iter().map(|(way, backwards)| (&way[..], *backwards)));
    if !is_drawable(Geometry::Area, &exact) {
        return None;
    }
    let first = first_zoom_of_size(0, Frame::of(std::slice::from_ref(&exact)));
    let twice: i128 = exact.iter().zip(exact.iter().cycle().skip(1)).map(|(a, b)| a[0] as i128 * b[1] as i128 - b[0] as i128 * a[1] as i128).sum();
    let in_band = |&(from, to): &(u8, u8)| {
        if to < first {
            return Vec::new();
        }
        let ring = if to == LAST_ZOOM {
            exact.clone()
        } else {
            let simple: Vec<(Vec<Place>, bool)> = ways.par_iter().with_min_len(100).map(|(way, backwards)| (simplify(way, false, TOLERANCE * units_per_pixel(to)), *backwards)).collect();
            rings::chain(simple.iter().map(|(way, backwards)| (&way[..], *backwards)))
        };
        if !is_drawable(Geometry::Area, &ring) {
            return Vec::new();
        }
        let row = |piece: Vec<Place>| {
            let parts = [piece];
            Prepared { zoom: from.max(first), frame: Frame::of(&parts), data: blob::from_shape(Geometry::Area, false, &[], &parts) }
        };
        cut::cut(ring, from).into_par_iter().with_min_len(4).map(row).collect()
    };
    Some(Coast { rows: BANDS.par_iter().map(in_band).collect::<Vec<_>>().concat(), area: (twice.abs() / 8) as i64, point: inner_point(&exact) })
}

/// The middle of the widest part of a ring at half its height.
fn inner_point(ring: &[Place]) -> [f64; 2] {
    let Frame { min, max } = Frame::of(&[ring.to_vec()]);
    let y = ((min[1] as u64 + max[1] as u64) / 2) as f64 + 0.5;
    let mut crossings: Vec<f64> = coast::crossings(ring, y).collect();
    crossings.sort_unstable_by(f64::total_cmp);
    let widest = crossings.chunks_exact(2).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])));
    // a flat ring has none
    widest.map_or([ring[0][0] as f64, ring[0][1] as f64 + 0.5], |pair| [(pair[0] + pair[1]) / 2.0, y])
}

/// The first zoom where an area of this size is large enough to be drawn, from `first`.
fn first_zoom_of_size(mut first: u8, frame: Frame) -> u8 {
    while first < LAST_ZOOM && frame.size() < SMALLEST_AREA * units_per_pixel(first) {
        first += 1;
    }
    first
}

/// Whether anything is left to draw: a line goes somewhere, a ring goes around something.
fn is_drawable(geometry: Geometry, part: &[Place]) -> bool {
    let Some(first) = part.first() else { return false };
    let mut others = part.iter().filter(|place| *place != first);
    match geometry {
        Geometry::Point => true,
        Geometry::Line => others.next().is_some(),
        Geometry::Area => others.next().is_some_and(|second| others.any(|place| place != second)),
    }
}

fn prepare(tags: &Tags, meanings: &Meanings, geometry: Geometry, mut parts: Vec<Vec<Place>>, is_whole: bool) -> Vec<Prepared> {
    let Some(mut first) = meanings.first_zoom(tags, geometry) else { return Vec::new() };
    let tags = meanings.with_models(tags);
    let count = parts.len();
    parts.retain(|part| is_drawable(geometry, part));
    if parts.is_empty() {
        return Vec::new();
    }
    let is_whole = is_whole && parts.len() == count;
    if geometry == Geometry::Area {
        first = first_zoom_of_size(first, Frame::of(&parts));
    }
    let in_band = |&(from, to): &(u8, u8)| {
        let row = |parts: &[Vec<Place>], is_whole| Prepared { zoom: from.max(first), frame: Frame::of(parts), data: blob::from_shape(geometry, is_whole, &tags, parts) };
        if to < first {
            return None;
        }
        if to == LAST_ZOOM {
            return Some(row(&parts, is_whole));
        }
        let pixel = units_per_pixel(to);
        let simple: Vec<Vec<Place>> = parts
            .iter()
            .filter(|part| geometry != Geometry::Area || Frame::of(std::slice::from_ref(part)).size() > pixel)
            .map(|part| simplify(part, geometry == Geometry::Area, TOLERANCE * pixel))
            .filter(|part| is_drawable(geometry, part))
            .collect();
        (!simple.is_empty()).then(|| row(&simple, false))
    };
    if parts.iter().map(Vec::len).sum::<usize>() < MANY_PLACES { BANDS.iter().filter_map(in_band).collect() } else { BANDS.par_iter().filter_map(in_band).collect() }
}

/// Douglas and Peucker's: leaves out the places that are less than `tolerance` away from the line without them. The first
/// place stays, and the last one of a line.
fn simplify(part: &[Place], is_ring: bool, tolerance: f64) -> Vec<Place> {
    if part.len() < 3 {
        return part.to_vec();
    }
    // a ring comes back to its first place
    let end = part.len() - !is_ring as usize;
    let mut keep = vec![false; end + 1];
    (keep[0], keep[end]) = (true, true);
    mark(part, (0, end), &mut keep[1..end], tolerance, 0);
    part.iter().zip(keep).filter(|(_, keep)| *keep).map(|(place, _)| *place).collect()
}

/// Marks the places to keep between two that are kept: `between` has one mark for each place strictly between them.
fn mark(part: &[Place], ends: (usize, usize), between: &mut [bool], tolerance: f64, depth: usize) {
    let at = |i: usize| part[i % part.len()].map(f64::from);
    let mut waiting = vec![(ends, between)];
    while let Some(((from, to), between)) = waiting.pop() {
        let (start, stop) = (at(from), at(to));
        let (dx, dy) = (stop[0] - start[0], stop[1] - start[1]);
        let length = dx * dx + dy * dy;
        let (mut farthest, mut split) = (tolerance * tolerance, None);
        for i in from + 1..to {
            let place = at(i);
            let (x, y) = (place[0] - start[0], place[1] - start[1]);
            let along = if length == 0.0 { 0.0 } else { ((x * dx + y * dy) / length).clamp(0.0, 1.0) };
            let distance = (along * dx - x).powi(2) + (along * dy - y).powi(2);
            if distance > farthest {
                (farthest, split) = (distance, Some(i));
            }
        }
        let Some(split) = split else { continue };
        let (left, right) = between.split_at_mut(split - from - 1);
        let (kept, right) = right.split_first_mut().expect("the split is between the ends");
        *kept = true;
        // the border of a country is shared between the cores; not too deep, or a strange line would fill the stack
        if to - from > MANY_PLACES / 10 && depth < 30 {
            rayon::join(|| mark(part, (from, split), left, tolerance, depth + 1), || mark(part, (split, to), right, tolerance, depth + 1));
        } else {
            waiting.extend([((from, split), left), ((split, to), right)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of_node(tags: &Tags, place: Place) -> Vec<Prepared> {
        super::of_node(tags, place, &Meanings::default())
    }

    fn of_way(tags: &Tags, nodes: &[i64], places: Vec<Place>) -> Vec<Prepared> {
        super::of_way(tags, nodes, places, &Meanings::default())
    }

    fn of_relation(tags: &Tags, rings: Vec<Vec<Place>>, is_whole: bool) -> Vec<Prepared> {
        super::of_relation(tags, rings, is_whole, &Meanings::default())
    }

    fn tags(key: &str, value: &str) -> Tags {
        vec![(key.into(), value.into())]
    }

    /// First zoom of each row, and its parts.
    fn rows(prepared: Vec<Prepared>) -> Vec<(u8, Vec<Vec<Place>>)> {
        prepared
            .into_iter()
            .map(|row| {
                let parts = blob::to_shape(&row.data).unwrap().parts;
                assert_eq!(row.frame, Frame::of(&parts));
                (row.zoom, parts)
            })
            .collect()
    }

    fn square(x: u32, size: u32) -> Vec<Place> {
        vec![[x, 0], [x + size, 0], [x + size, size], [x, size]]
    }

    #[test]
    fn areas_wait_for_their_size() {
        let first = |size: u32| rows(of_relation(&tags("landuse", "forest"), vec![square(0, size)], true))[0].0;
        for zoom in [0, 3, 11, 19] {
            let enough = (SMALLEST_AREA * units_per_pixel(zoom)) as u32;
            assert_eq!((first(enough), first(enough - 1)), (zoom, zoom + 1));
        }
        assert_eq!(first(1), LAST_ZOOM);
        // large ones still wait for their kind
        assert_eq!(rows(of_relation(&tags("building", "yes"), vec![square(0, 1 << 30)], true))[0].0, 14);
    }

    #[test]
    fn a_row_per_band() {
        let zooms = |prepared| rows(prepared).into_iter().map(|row| row.0).collect::<Vec<u8>>();
        assert_eq!(zooms(of_node(&tags("place", "town"), [5, 5])), [8, 9, 12, 14]);
        assert_eq!(zooms(of_node(&tags("natural", "tree"), [5, 5])), [17]);
        assert_eq!(zooms(of_node(&tags("source", "me"), [5, 5])), []);
        assert_eq!(zooms(of_way(&tags("highway", "motorway"), &[1, 2], vec![[0, 0], [9, 9]])), [5, 6, 9, 12, 14]);
    }

    #[test]
    fn nothing_collapses_into_garbage() {
        let road = tags("highway", "residential");
        for nowhere in [vec![], vec![[5, 5]], vec![[5, 5], [5, 5]]] {
            assert_eq!(of_way(&road, &vec![1; nowhere.len()], nowhere), []);
        }
        // a way that goes and comes back is not an area
        assert_eq!(of_way(&tags("landuse", "forest"), &[1, 2, 3, 1], vec![[0, 0], [90, 0], [0, 0], [0, 0]]), []);
        // a roundabout of 2 m vanishes from zoom 13, a short road does not
        let roundabout = vec![[0, 0], [100, 100], [200, 0], [0, 0]];
        assert_eq!(rows(of_way(&road, &[1, 2, 3, 1], roundabout.clone())), [(14, vec![roundabout])]);
        assert_eq!(rows(of_way(&road, &[1, 2], vec![[0, 0], [100, 0]])).len(), 2);
        // a wood 10 cm wide has no surface until its last band
        let thin = vec![vec![[0, 0], [1 << 20, 0], [1 << 20, 10], [0, 10]]];
        assert_eq!(rows(of_relation(&tags("landuse", "forest"), thin.clone(), true)), [(14, thin)]);
    }

    #[test]
    fn small_rings_leave_with_the_zoom() {
        let (island, islet) = (square(0, 1 << 22), square(1 << 23, 1 << 10));
        let found = rows(of_relation(&tags("natural", "wood"), vec![island.clone(), islet.clone()], true));
        assert_eq!(found[0], (3, vec![island.clone()]));
        assert_eq!(found.last().unwrap(), &(14, vec![island, islet]));
    }

    #[test]
    fn simplified_shapes_stay_close() {
        // a wavy circle
        let ring: Vec<Place> = (0..2000).map(|i| i as f64 * std::f64::consts::TAU / 2000.0).map(|a| [(a, 0.0), (a, 1.0)].map(|(a, axis)| (1e8 + (3e7 + 1e5 * (a * 40.0).sin()) * (a - axis * std::f64::consts::FRAC_PI_2).cos()) as u32)).collect();
        for is_ring in [false, true] {
            let mut last = usize::MAX;
            for tolerance in [1e3, 1e4, 1e5, 1e6] {
                let simple = simplify(&ring, is_ring, tolerance);
                assert!(simple.len() < last && simple.len() >= 3 && simple[0] == ring[0]);
                last = simple.len();
                let ends: Vec<Place> = simple.iter().chain(is_ring.then_some(&simple[0])).copied().collect();
                for place in &ring {
                    let distance = |a: Place, b: Place| {
                        let ([ax, ay], [bx, by], [x, y]) = (a.map(f64::from), b.map(f64::from), place.map(f64::from));
                        let (dx, dy) = (bx - ax, by - ay);
                        let along = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                        (ax + along * dx - x).hypot(ay + along * dy - y)
                    };
                    assert!(ends.windows(2).any(|pair| distance(pair[0], pair[1]) <= tolerance * 1.000001));
                }
            }
        }
    }

    #[test]
    fn tags_and_borders() {
        let river = vec![("waterway".into(), "river".into()), ("admin_level".into(), "8".into())];
        assert_eq!(way_tags(river.clone(), None), river);
        assert_eq!(way_tags(river, Some(4)), [("waterway".to_string(), "river".to_string()), ("admin_level".into(), "4".into())]);
        let geometry = |nodes: &[i64], key: &str| blob::to_shape(&of_way(&tags(key, "x"), nodes, square(0, 1000).into_iter().chain([[0, 0]]).collect()).last().unwrap().data).unwrap();
        // a closed way repeats its first node, an area does not
        let closed = geometry(&[1, 2, 3, 4, 1], "landuse");
        assert_eq!((closed.geometry, closed.parts[0].len()), (Geometry::Area, 4));
        assert_eq!(geometry(&[1, 2, 3, 4, 1], "highway").parts[0].len(), 5);
        assert_eq!(geometry(&[1, 2, 3, 4, 5], "landuse").geometry, Geometry::Line);
    }
}
