//! Lines and rings in the pixels of a picture.

use kurbo::{BezPath, Point, Rect, Vec2};
use std::collections::HashMap;

/// Points closer than this to the last one kept are not seen, and cost as much as the others.
const DETAIL: f64 = 0.3;

/// Leaves out the points that change nothing to the eye. The result does not depend on where the picture starts.
pub fn thin(line: impl ExactSizeIterator<Item = Point>) -> Vec<Point> {
    let last = line.len().saturating_sub(1);
    let mut kept: Vec<Point> = Vec::with_capacity(line.len());
    for (rank, point) in line.enumerate() {
        match kept.last() {
            Some(previous) if (*previous - point).hypot2() < DETAIL * DETAIL => {
                if rank == last && kept.len() > 1 {
                    // lines meet at their ends: the last point counts more than the one before
                    kept.pop();
                    kept.push(point);
                }
            }
            _ => kept.push(point),
        }
    }
    kept
}

pub fn bounds(lines: &[Vec<Point>]) -> Rect {
    let mut points = lines.iter().flatten();
    let Some(&first) = points.next() else { return Rect::ZERO };
    points.fold(Rect::from_points(first, first), |bounds, &point| bounds.union_pt(point))
}

pub fn path<'a>(lines: impl IntoIterator<Item = &'a [Point]>, closed: bool) -> BezPath {
    let mut path = BezPath::new();
    for line in lines {
        let Some((first, others)) = line.split_first() else { continue };
        path.move_to(*first);
        others.iter().for_each(|point| path.line_to(*point));
        if closed {
            path.close_path();
        }
    }
    path
}

/// Cuts a ring to a box: a country seen from a street would otherwise send its million corners to the canvas. New edges
/// follow the sides of the box.
pub fn cut_ring(mut ring: Vec<Point>, area: Rect) -> Vec<Point> {
    if ring.iter().all(|point| area.contains(*point)) {
        return ring;
    }
    for side in 0..4 {
        // how far inside this side
        let depth = |point: Point| match side {
            0 => point.x - area.x0,
            1 => area.x1 - point.x,
            2 => point.y - area.y0,
            _ => area.y1 - point.y,
        };
        let Some(&last) = ring.last() else { return ring };
        let mut kept = Vec::with_capacity(ring.len());
        let (mut from, mut from_depth) = (last, depth(last));
        for &to in &ring {
            let to_depth = depth(to);
            if (from_depth < 0.0) != (to_depth < 0.0) {
                kept.push(from + (to - from) * (from_depth / (from_depth - to_depth)));
            }
            if to_depth >= 0.0 {
                kept.push(to);
            }
            (from, from_depth) = (to, to_depth);
        }
        ring = kept;
    }
    ring
}

/// The parts of a line that can be seen in a box, in whole segments, each with its distance from the start of the line.
pub fn cut_line(line: &[Point], area: Rect) -> Vec<(Vec<Point>, f64)> {
    let (mut pieces, mut piece) = (Vec::new(), Vec::new());
    let (mut distance, mut start) = (0.0, 0.0);
    for ends in line.windows(2) {
        let (a, b) = (ends[0], ends[1]);
        let outside = a.x.max(b.x) < area.x0 || a.x.min(b.x) > area.x1 || a.y.max(b.y) < area.y0 || a.y.min(b.y) > area.y1;
        if !outside {
            if piece.is_empty() {
                piece.push(a);
                start = distance;
            }
            piece.push(b);
        } else if !piece.is_empty() {
            pieces.push((std::mem::take(&mut piece), start));
        }
        distance += a.distance(b);
    }
    if !piece.is_empty() {
        pieces.push((piece, start));
    }
    pieces
}

/// The same for a line that may come back to its start, as (points, whether they are a loop, whose last point is then its
/// first): a loop has no ends, unless the box cuts it.
pub fn cut_loop(mut line: Vec<Point>, area: Rect) -> Vec<(Vec<Point>, bool)> {
    if line.len() > 3 && line.first() == line.last() {
        let is_seen = |ends: &[Point]| !cut_line(ends, area).is_empty();
        match line.windows(2).position(|ends| !is_seen(ends)) {
            None => return vec![(line, true)],
            // start where nobody looks
            Some(at) => {
                line.pop();
                line.rotate_left(at);
                line.push(line[0]);
            }
        }
    }
    cut_line(&line, area).into_iter().map(|piece| (piece.0, false)).collect()
}

/// The parts of a line inside a box, cut on its sides.
pub fn inside(line: &[Point], area: Rect) -> Vec<Vec<Point>> {
    let mut pieces: Vec<Vec<Point>> = Vec::new();
    let mut last = None;
    for ends in line.windows(2) {
        let (a, along) = (ends[0], ends[1] - ends[0]);
        // Liang and Barsky's: the part of the segment inside each side
        let (mut from, mut to) = (0f64, 1f64);
        for (speed, room) in [(-along.x, a.x - area.x0), (along.x, area.x1 - a.x), (-along.y, a.y - area.y0), (along.y, area.y1 - a.y)] {
            if speed == 0.0 {
                if room < 0.0 {
                    to = -1.0;
                }
            } else if speed < 0.0 {
                from = from.max(room / speed);
            } else {
                to = to.min(room / speed);
            }
        }
        if from >= to {
            last = None;
            continue;
        }
        let (start, end) = (a + along * from, a + along * to);
        match pieces.last_mut() {
            Some(piece) if from == 0.0 && last == Some(a) => piece.push(end),
            _ => pieces.push(vec![start, end]),
        }
        last = (to == 1.0).then_some(ends[1]);
    }
    pieces
}

pub fn length(line: &[Point]) -> f64 {
    line.windows(2).map(|ends| ends[0].distance(ends[1])).sum()
}

/// A line that can be walked.
pub struct Track {
    points: Vec<Point>,
    /// From the start to each point.
    distances: Vec<f64>,
}

impl Track {
    pub fn new(points: Vec<Point>) -> Track {
        let mut total = 0.0;
        let mut distances = vec![0.0; points.len()];
        for at in 1..points.len() {
            total += points[at - 1].distance(points[at]);
            distances[at] = total;
        }
        Track { points, distances }
    }

    pub fn length(&self) -> f64 {
        self.distances.last().copied().unwrap_or(0.0)
    }

    /// The place at a distance, which is kept between both ends, and the direction there.
    pub fn at(&self, distance: f64) -> (Point, Vec2) {
        let next = self.distances.partition_point(|&reached| reached < distance).clamp(1, self.points.len() - 1);
        let (a, b, start) = (self.points[next - 1], self.points[next], self.distances[next - 1]);
        let along = b - a;
        let part = ((distance - start) / along.hypot().max(1e-9)).clamp(0.0, 1.0);
        (a + along * part, along)
    }

    /// The same line without its small bends, for letters to follow: each point becomes the mean of its neighbours, `reach` away
    /// on both sides.
    pub fn smooth(&self, reach: f64) -> Track {
        let steps = (self.length() / (reach / 3.0)).ceil().clamp(1.0, 4000.0) as usize;
        let samples: Vec<Point> = (0..=steps).map(|step| self.at(self.length() * step as f64 / steps as f64).0).collect();
        let mean = |at: usize| {
            // as many on each side, so that the ends stay where they are
            let around = 3.min(at).min(steps - at);
            let near = &samples[at - around..=at + around];
            (near.iter().fold(Vec2::ZERO, |sum, point| sum + point.to_vec2()) / near.len() as f64).to_point()
        };
        Track::new((0..=steps).map(mean).collect())
    }

    pub fn distance_to(&self, place: Point, near: f64, around: f64) -> f64 {
        let (first, last) = (self.distances.partition_point(|&at| at < near - around).saturating_sub(1), self.distances.partition_point(|&at| at <= near + around).min(self.points.len() - 1));
        let to_segment = |ends: &[Point]| {
            let along = ends[1] - ends[0];
            let part = ((place - ends[0]).dot(along) / along.hypot2().max(1e-9)).clamp(0.0, 1.0);
            (ends[0] + along * part).distance(place)
        };
        self.points[first..=last].windows(2).map(to_segment).fold(f64::INFINITY, f64::min)
    }
}

/// Joins the lines that share an end, going straight on where there is a choice, never turning back.
pub fn weld(lines: Vec<&[Point]>) -> Vec<Vec<Point>> {
    let key = |point: Point| (point.x.to_bits(), point.y.to_bits());
    let mut by_end: HashMap<(u64, u64), Vec<usize>> = HashMap::new();
    for (rank, line) in lines.iter().enumerate().filter(|line| line.1.len() > 1) {
        by_end.entry(key(line[0])).or_default().push(rank);
        by_end.entry(key(line[line.len() - 1])).or_default().push(rank);
    }
    let mut taken: Vec<bool> = lines.iter().map(|line| line.len() < 2).collect();
    let mut joined = Vec::new();
    for start in 0..lines.len() {
        if std::mem::replace(&mut taken[start], true) {
            continue;
        }
        let mut chain = lines[start].to_vec();
        for _ in 0..2 {
            loop {
                let (before, end) = (chain[chain.len() - 2], chain[chain.len() - 1]);
                let mut best: Option<(f64, usize, bool)> = None;
                for &next in by_end.get(&key(end)).into_iter().flatten().filter(|next| !taken[**next]) {
                    let line = lines[next];
                    let reversed = line[0] != end;
                    let after = if reversed { line[line.len() - 2] } else { line[1] };
                    let straightness = (end - before).normalize().dot((after - end).normalize());
                    if straightness > -0.5 && best.is_none_or(|best| straightness > best.0) {
                        best = Some((straightness, next, reversed));
                    }
                }
                let Some((_, next, reversed)) = best else { break };
                taken[next] = true;
                if reversed {
                    chain.extend(lines[next].iter().rev().skip(1));
                } else {
                    chain.extend(&lines[next][1..]);
                }
            }
            chain.reverse();
        }
        joined.push(chain);
    }
    joined
}

/// The parts of a row that are inside an area (even-odd), from left to right.
pub fn spans(rings: &[Vec<Point>], y: f64) -> Vec<(f64, f64)> {
    let mut crossings = Vec::new();
    for ring in rings {
        let Some(&last) = ring.last() else { continue };
        let mut from = last;
        for &to in ring {
            if (from.y <= y) != (to.y <= y) {
                crossings.push(from.x + (to.x - from.x) * (y - from.y) / (to.y - from.y));
            }
            from = to;
        }
    }
    crossings.sort_by(f64::total_cmp);
    crossings.as_chunks::<2>().0.iter().map(|&[from, to]| (from, to)).collect()
}

/// A good place for a name inside an area, and the width there: the widest of a few rows, those of the middle first.
pub fn middle(rings: &[Vec<Point>]) -> Option<(Point, f64)> {
    const ROWS: usize = 12;
    let bounds = bounds(rings);
    let mut best: Option<(f64, Point, f64)> = None;
    for row in 0..ROWS {
        let part = (row as f64 + 0.5) / ROWS as f64;
        let y = bounds.y0 + bounds.height() * part;
        for (from, to) in spans(rings, y) {
            let score = (to - from) * (1.0 - 1.2 * (part - 0.5).abs());
            if best.is_none_or(|best| score > best.0) {
                best = Some((score, Point::new((from + to) / 2.0, y), to - from));
            }
        }
    }
    best.map(|best| (best.1, best.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(f64, f64)]) -> Vec<Point> {
        points.iter().map(|&point| point.into()).collect()
    }

    #[test]
    fn thinning_keeps_both_ends() {
        let dense: Vec<Point> = (0..=100).map(|at| Point::new(at as f64 * 0.1, 0.0)).collect();
        let kept = thin(dense.iter().copied());
        assert!(kept.len() < 40 && kept[0] == dense[0] && kept[kept.len() - 1] == dense[100]);
        assert_eq!(thin(line(&[(0.0, 0.0), (0.1, 0.0)]).into_iter()).len(), 1);
    }

    #[test]
    fn rings_and_lines_are_cut_to_a_box() {
        let area = Rect::new(0.0, 0.0, 10.0, 10.0);
        let ring = cut_ring(line(&[(-5.0, 2.0), (5.0, 2.0), (5.0, 20.0), (-5.0, 20.0)]), area);
        assert_eq!(bounds(std::slice::from_ref(&ring)), Rect::new(0.0, 2.0, 5.0, 10.0));
        assert!(cut_ring(line(&[(20.0, 0.0), (30.0, 0.0), (30.0, 5.0)]), area).is_empty());

        let zigzag = line(&[(-20.0, 5.0), (-10.0, 5.0), (5.0, 5.0), (5.0, 30.0), (8.0, 30.0), (8.0, 5.0)]);
        let pieces = cut_line(&zigzag, area);
        assert_eq!(pieces.iter().map(|piece| (piece.0.len(), piece.1)).collect::<Vec<_>>(), [(3, 10.0), (2, 53.0)]);
        assert_eq!(inside(&zigzag, area), [line(&[(0.0, 5.0), (5.0, 5.0), (5.0, 10.0)]), line(&[(8.0, 10.0), (8.0, 5.0)])]);
    }

    #[test]
    fn a_street_is_welded_straight_on() {
        let (a, b, c, side) = (line(&[(0.0, 0.0), (10.0, 0.0)]), line(&[(20.0, 1.0), (10.0, 0.0)]), line(&[(20.0, 1.0), (30.0, 0.0)]), line(&[(10.0, 0.0), (10.0, 9.0)]));
        let mut joined = weld(vec![&b, &side, &c, &a]);
        joined.sort_by_key(Vec::len);
        assert_eq!(joined.len(), 2);
        assert_eq!(length(&joined[1]).round(), 30.0);
        // the two sides of an avenue, joined at its end
        assert_eq!(weld(vec![&line(&[(0.0, 0.0), (10.0, 0.0)]), &line(&[(10.0, 0.0), (0.0, 0.1)])]).len(), 2);
    }

    #[test]
    fn a_name_goes_where_there_is_room() {
        // a U: its centre is outside
        let u = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 80.0), (90.0, 80.0), (90.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        let (place, width) = middle(&[u]).unwrap();
        assert!(place.y > 80.0 && width == 100.0);
        // a hole
        let (outer, inner) = (line(&[(0.0, 0.0), (90.0, 0.0), (90.0, 90.0), (0.0, 90.0)]), line(&[(20.0, 0.0), (80.0, 0.0), (80.0, 90.0), (20.0, 90.0)]));
        assert_eq!(spans(&[outer, inner], 45.0), [(0.0, 20.0), (80.0, 90.0)]);
    }

    #[test]
    fn a_track_is_walked_and_smoothed() {
        let track = Track::new(line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]));
        assert_eq!(track.at(15.0).0, Point::new(10.0, 5.0));
        assert_eq!(track.at(99.0).0, Point::new(10.0, 10.0));
        let smooth = track.smooth(6.0);
        assert!(smooth.length() < 20.0 && smooth.at(0.0).0 == Point::ZERO);
        assert!((1.0..3.0).contains(&track.distance_to(Point::new(8.0, 2.0), 10.0, 5.0)));
    }
}
