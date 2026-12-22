//! Large areas cut into pieces: showing one bay of a continent must not read, nor changing it write, the whole coast.
//!
//! The world is cut in four, then each part that still has many places, and so on. Cuts are at whole pixels at every zoom
//! where the pieces are drawn, so two pieces side by side leave no seam. What is far from the coast is left as large squares.

use super::{units_per_pixel, Place};
use std::cmp::Ordering;

/// Places from which a piece is cut again.
const MANY_PLACES: usize = if cfg!(test) { 8 } else { 2_000 };
/// The smallest pieces, as a power of two: about 600 m, which is 64 pixels at zoom 14.
/// (In tests, a scribble of a few long lines must not make thousands.)
const SMALLEST_CUT: u32 = if cfg!(test) { 24 } else { 16 };
/// The smallest pieces of the other bands, in pixels of their first zoom.
const SMALLEST_PIXELS: f64 = 16.0;
/// Places from which the parts are cut at the same time.
const WORTH_A_CORE: usize = 10_000;

/// Whether an edge of `natural=land` or `natural=sea` is only where two pieces meet: there is no coast there. True as well
/// along the 180th meridian, which cuts the world. (A coast exactly on such a line would be missed: one straight edge in
/// tens of thousands, if it follows a meridian or a parallel.)
pub fn is_cut(a: Place, b: Place) -> bool {
    (0..2).any(|axis| a[axis] == b[axis] && a[axis].trailing_zeros() >= SMALLEST_CUT)
}

/// The pieces of a ring, for a band that starts at a zoom. Together, they cover what the ring does.
pub fn cut(ring: Vec<Place>, first_zoom: u8) -> Vec<Vec<Place>> {
    let smallest = SMALLEST_CUT.max((units_per_pixel(first_zoom) * SMALLEST_PIXELS).log2() as u32);
    let mut pieces = Vec::new();
    quarter(ring, [0; 2], 32, smallest, &mut pieces);
    pieces
}

/// `ring` is inside the square of side 2^`side` whose first corner is `corner`.
fn quarter(ring: Vec<Place>, corner: [u64; 2], side: u32, smallest: u32, pieces: &mut Vec<Vec<Place>>) {
    if ring.len() <= MANY_PLACES || side <= smallest {
        if ring.len() > 2 {
            pieces.push(ring);
        }
        return;
    }
    let half = 1 << (side - 1);
    let is_large = ring.len() > WORTH_A_CORE;
    let mut halves = halve(&ring, 0, corner[0] + half);
    drop(ring);
    let mut found: [Vec<Vec<Place>>; 4] = Default::default();
    let [first, second] = &mut found.as_chunks_mut::<2>().0 else { unreachable!("four are two pairs") };
    let on_side = |half_ring: Vec<Place>, x: u64, [above, below]: &mut [Vec<Vec<Place>>; 2]| {
        let [upper, lower] = halve(&half_ring, 1, corner[1] + half);
        drop(half_ring);
        let above = || quarter(upper, [x, corner[1]], side - 1, smallest, above);
        let below = || quarter(lower, [x, corner[1] + half], side - 1, smallest, below);
        both(is_large, above, below);
    };
    let (left, right) = (std::mem::take(&mut halves[0]), std::mem::take(&mut halves[1]));
    both(is_large, || on_side(left, corner[0], first), || on_side(right, corner[0] + half, second));
    pieces.extend(found.into_iter().flatten());
}

fn both(together: bool, a: impl FnOnce() + Send, b: impl FnOnce() + Send) {
    if together {
        rayon::join(a, b);
    } else {
        a();
        b();
    }
}

/// The parts of a ring before and after a line (Sutherland and Hodgman's): each goes along the line where the ring is on
/// the other side.
fn halve(ring: &[Place], axis: usize, line: u64) -> [Vec<Place>; 2] {
    let line = line as u32;
    let mut parts = [Vec::new(), Vec::new()];
    let side = |place: &Place| place[axis].cmp(&line);
    let mut at = 0;
    while at < ring.len() {
        // almost all the places come in long runs on the same side, copied at once
        let here = side(&ring[at]);
        let run = &ring[at..];
        let run = &run[..run.iter().position(|place| side(place) != here).unwrap_or(run.len())];
        match here {
            Ordering::Less => parts[0].extend_from_slice(run),
            Ordering::Greater => parts[1].extend_from_slice(run),
            Ordering::Equal => run.iter().for_each(|&place| parts.iter_mut().for_each(|part| add(part, place, axis, line))),
        }
        at += run.len();
        let (a, b) = (run[run.len() - 1], ring[at % ring.len()]);
        if side(&a) != Ordering::Equal && side(&a) == side(&b).reverse() {
            // the same place whichever way the edge goes
            let (low, high) = if a[axis] < b[axis] { (a, b) } else { (b, a) };
            let other = 1 - axis;
            let along = (line - low[axis]) as f64 / (high[axis] - low[axis]) as f64;
            let mut place = [line; 2];
            place[other] = (low[other] as f64 + along * (high[other] as f64 - low[other] as f64)).round() as u32;
            parts.iter_mut().for_each(|part| add(part, place, axis, line));
        }
    }
    for part in &mut parts {
        // the same around the first place
        while part.len() > 1 && part.first() == part.last() {
            part.pop();
        }
        while part.len() > 2 && is_useless(part[part.len() - 2], part[part.len() - 1], part[0], axis, line) {
            part.pop();
        }
        while part.len() > 2 && is_useless(part[part.len() - 1], part[0], part[1], axis, line) {
            part.remove(0);
        }
    }
    parts
}

/// Whether going from `a` to `c` without `b` covers the same: all three are on the line that cuts.
fn is_useless(a: Place, b: Place, c: Place, axis: usize, line: u32) -> bool {
    [a, b, c].iter().all(|place| place[axis] == line)
}

fn add(part: &mut Vec<Place>, place: Place, axis: usize, line: u32) {
    if let [.., a, b] = part[..]
        && is_useless(a, b, place, axis, line)
    {
        part.pop();
    }
    if part.last() != Some(&place) {
        part.push(place);
    }
}

#[cfg(test)]
mod tests {
    use super::super::coast::is_inside;
    use super::*;

    #[test]
    fn pieces_cover_the_ring() {
        let mut state = 11u64;
        let mut random = |limit: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % limit
        };
        for turn in 0..200 {
            // any scribble, sometimes with corners exactly on the cuts
            let step = if turn % 2 == 0 { 1 << 25 } else { 3_212_345 };
            let ring: Vec<Place> = (0..6 + random(60)).map(|_| [(1u32 << 31) + (random(40) * step) as u32, (3u32 << 29) + (random(40) * step) as u32]).collect();
            let pieces = cut(ring.clone(), 14);
            for _ in 0..50 {
                let point = [(1u64 << 31) as f64 + random(40 * step) as f64 + 0.25, (3u64 << 29) as f64 + random(40 * step) as f64 + 0.5];
                let holding = pieces.iter().filter(|piece| is_inside(piece, point)).count();
                // corners of the pieces are at whole places: a point may be that close to a side
                let is_close = [[-1.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.0, -1.0]].iter().any(|away| is_inside(&ring, point) != is_inside(&ring, [point[0] + away[0], point[1] + away[1]]));
                assert!(is_close || holding == is_inside(&ring, point) as usize, "{holding} pieces at {point:?} for {ring:?}");
            }
        }
    }

    #[test]
    fn cuts_are_told_from_coasts() {
        // a square island around a cut, with 2,000 times more places than it needs
        let side = 3 << 28;
        let corner = [(1u32 << 31) - 384_000_001, (1u32 << 31) - 358_000_003];
        let along = |i: u32| i * (side / 2000);
        let ring: Vec<Place> = (0..2000)
            .map(|i| [corner[0] + along(i), corner[1]])
            .chain((0..2000).map(|i| [corner[0] + along(2000), corner[1] + along(i)]))
            .chain((0..2000).map(|i| [corner[0] + along(2000 - i), corner[1] + along(2000)]))
            .chain((0..2000).map(|i| [corner[0], corner[1] + along(2000 - i)]))
            .collect();
        let pieces = cut(ring, 14);
        assert!(pieces.len() > 8);
        let edges = pieces.iter().flat_map(|piece| piece.iter().zip(piece.iter().cycle().skip(1)));
        let coast: u64 = edges.filter(|(a, b)| !is_cut(**a, **b)).map(|(a, b)| a[0].abs_diff(b[0]) as u64 + a[1].abs_diff(b[1]) as u64).sum();
        assert_eq!(coast, 4 * along(2000) as u64);
        // seen from afar, one piece per 16 pixels at most
        assert!(cut(vec![[0, 0], [1 << 31, 5], [1 << 31, 1 << 31], [9, 1 << 31], [7, 9], [3, 8]], 0).iter().flatten().flatten().all(|side| side % (1 << 28) < 10));
    }
}
