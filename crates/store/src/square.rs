//! Places as numbers: the world cut in 65,536 × 65,536 squares, numbered so that neighbours mostly follow each other
//! (Morton order; openstreetmap.org calls them quadtiles). A box is a few runs of consecutive numbers, which an ordinary
//! index finds.

use crate::types::Area;

fn spread(value: u32) -> u32 {
    let mut value = value & 0xffff;
    for (shift, mask) in [(8, 0x00ff_00ff), (4, 0x0f0f_0f0f), (2, 0x3333_3333), (1, 0x5555_5555)] {
        value = (value | value << shift) & mask;
    }
    value
}

/// Column and row of a place.
fn cell(lat: i32, lon: i32) -> (u32, u32) {
    let along = |value: i32, half_turn: i64| ((value as i64 + half_turn).clamp(0, 2 * half_turn) * 65535 / (2 * half_turn)) as u32;
    (along(lon, 1_800_000_000), along(lat, 900_000_000))
}

pub fn of(lat: i32, lon: i32) -> u32 {
    let (x, y) = cell(lat, lon);
    spread(x) | spread(y) << 1
}

/// Beyond this many runs, whole squares are taken instead of being cut further: more rows to look at, fewer searches.
const MAX_RUNS: usize = 64;

/// Runs of squares that cover the area (and possibly a little more), first and last included.
pub fn runs(area: Area) -> Vec<(u32, u32)> {
    let (min_x, min_y) = cell(area.min_lat, area.min_lon);
    let (max_x, max_y) = cell(area.max_lat, area.max_lon);
    // squares of the same size, cut in four level after level
    let mut whole: Vec<(u32, u32)> = Vec::new();
    let mut cut = vec![(0u32, 0u32)];
    for level in (0..=16).rev() {
        let size = 1u64 << level;
        let run = |x: u32, y: u32| {
            let first = spread(x) | spread(y) << 1;
            (first, (first as u64 + size * size - 1) as u32)
        };
        let is_last = level == 0 || whole.len() + cut.len() * 4 > MAX_RUNS;
        let mut next = Vec::new();
        for (x, y) in cut {
            let (end_x, end_y) = ((x as u64 + size - 1) as u32, (y as u64 + size - 1) as u32);
            if end_x < min_x || x > max_x || end_y < min_y || y > max_y {
                continue;
            }
            if is_last || (x >= min_x && end_x <= max_x && y >= min_y && end_y <= max_y) {
                whole.push(run(x, y));
            } else {
                let half = (size / 2) as u32;
                next.extend([(x, y), (x + half, y), (x, y + half), (x + half, y + half)]);
            }
        }
        cut = next;
        if is_last {
            break;
        }
    }
    whole.sort_unstable();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for (first, last) in whole {
        match runs.last_mut() {
            Some(previous) if previous.1.checked_add(1) == Some(first) => previous.1 = last,
            _ => runs.push((first, last)),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_cover_the_area() {
        // a cheap generator: the test must give the same boxes each time
        let mut state = 7u64;
        let mut random = |limit: i64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 33) as i64 % (2 * limit) - limit) as i32
        };
        for size in [0, 5_000, 2_000_000, 400_000_000] {
            for _ in 0..50 {
                let (lat, lon) = (random(900_000_000), random(1_800_000_000));
                let area = Area { min_lat: lat, min_lon: lon, max_lat: lat.saturating_add(size).min(900_000_000), max_lon: lon.saturating_add(size).min(1_800_000_000) };
                let runs = runs(area);
                assert!(runs.len() <= MAX_RUNS && runs.windows(2).all(|pair| pair[0].1 < pair[1].0), "{runs:?}");
                for (step_lat, step_lon) in (0..=4).flat_map(|i| (0..=4).map(move |j| (i, j))) {
                    let inside = |min: i32, max: i32, step: i64| (min as i64 + (max as i64 - min as i64) * step / 4) as i32;
                    let square = of(inside(area.min_lat, area.max_lat, step_lat), inside(area.min_lon, area.max_lon, step_lon));
                    assert!(runs.iter().any(|run| (run.0..=run.1).contains(&square)));
                }
            }
        }
    }

    #[test]
    fn a_small_area_stays_small() {
        // 1 km: a handful of squares, not a continent
        let area = Area { min_lat: 436_060_000, min_lon: 38_720_000, max_lat: 436_160_000, max_lon: 38_820_000 };
        let squares: u64 = runs(area).iter().map(|run| (run.1 - run.0) as u64 + 1).sum();
        assert!(squares <= 24, "{squares}");
        assert_eq!(runs(Area { min_lat: -900_000_000, min_lon: -1_800_000_000, max_lat: 900_000_000, max_lon: 1_800_000_000 }), [(0, u32::MAX)]);
    }
}
