//! Rings of an area, from ways given in any order and direction.

use super::{rules, Place};
use crate::query::Db;
use crate::types::*;
use crate::Result;
use std::collections::{HashMap, HashSet};

/// A member way of an area.
pub struct BorderWay {
    pub is_inner: bool,
    pub nodes: Vec<i64>,
    /// Where these nodes are.
    pub places: Vec<Place>,
}

/// A border that does not close: this part of the area is not drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OpenRing {
    pub relation: i64,
    /// The nodes to join.
    pub ends: [i64; 2],
}

pub struct Assembled {
    /// Closed, without repeating their first place.
    pub rings: Vec<Vec<Place>>,
    pub loose_ends: Vec<[i64; 2]>,
    /// The rings hold every node of every way.
    pub is_whole: bool,
}

/// The member ways of a relation, each once, and whether they are inner ones. Any other role is an outer one: many
/// relations leave it empty.
pub fn border_ways(members: &[Member]) -> Vec<(i64, bool)> {
    let mut seen = HashSet::new();
    members.iter().filter(|member| member.kind == Kind::Way && seen.insert(member.id)).map(|member| (member.id, member.role == "inner")).collect()
}

/// The places of a ring, without repeating the first one, from those of its ways, taken backwards or not.
pub fn chain<'p>(ways: impl Iterator<Item = (&'p [Place], bool)>) -> Vec<Place> {
    let mut places = Vec::new();
    for (way, backwards) in ways {
        // its last place is the first one of the next way
        match way {
            [_, others @ ..] if backwards => places.extend(others.iter().rev()),
            [others @ .., _] => places.extend(others),
            [] => {}
        }
    }
    places
}

pub fn assemble(ways: &[BorderWay]) -> Assembled {
    let mut all = Assembled { rings: Vec::new(), loose_ends: Vec::new(), is_whole: ways.iter().all(|way| way.nodes.len() > 1 && way.nodes.len() == way.places.len()) };
    // apart: an inner ring may touch the outer one
    for is_inner in [false, true] {
        let ways: Vec<&BorderWay> = ways.iter().filter(|way| way.is_inner == is_inner && way.nodes.len() > 1).collect();
        let ends: Vec<[i64; 2]> = ways.iter().map(|way| [way.nodes[0], way.nodes[way.nodes.len() - 1]]).collect();
        let (rings, loose_ends) = join(&ends);
        all.rings.extend(rings.iter().map(|ring| chain(ring.iter().map(|&(way, backwards)| (&ways[way].places[..], backwards)))));
        all.loose_ends.extend(loose_ends);
    }
    all.is_whole &= all.loose_ends.is_empty();
    all
}

impl Db {
    pub(super) fn assemble(&self, members: &[Member]) -> Result<Assembled> {
        let mut ways = Vec::new();
        for (id, is_inner) in border_ways(members) {
            if let Some(Object { visible: true, data: Data::Way(nodes), .. }) = self.object(Kind::Way, id)? {
                ways.push(BorderWay { is_inner, places: self.places(&nodes)?, nodes });
            }
        }
        Ok(assemble(&ways))
    }

    /// The borders that do not close, in one multipolygon or boundary, or in all of them, which reads them all.
    pub fn open_rings(&self, relation: Option<i64>) -> Result<Vec<OpenRing>> {
        let ids = match relation {
            Some(id) => vec![id],
            None => self.rows("SELECT id FROM relation WHERE visible", [], |row| Ok(row.get(0)?))?,
        };
        let mut open = Vec::new();
        for id in ids {
            if let Some(Object { visible: true, tags, data: Data::Relation(members), .. }) = self.object(Kind::Relation, id)?
                && rules::is_assembled(&tags)
            {
                open.extend(self.assemble(&members)?.loose_ends.into_iter().map(|ends| OpenRing { relation: id, ends }));
            }
        }
        Ok(open)
    }
}

/// A ring: which pieces follow each other, and whether each is taken backwards.
type Ring = Vec<(usize, bool)>;

/// Joins pieces end to end, each used once; a piece is known by its first and last nodes. Returns the rings, then the two
/// loose ends of each chain left over.
///
/// It walks from piece to piece and, as soon as it meets its own path, cuts the ring off. At a dead end it steps back and
/// leaves the piece out. So rings that touch are told apart, and a stray piece on a ring does not spoil it.
pub fn join(ends: &[[i64; 2]]) -> (Vec<Ring>, Vec<[i64; 2]>) {
    let mut at_node: HashMap<i64, Vec<usize>> = HashMap::new();
    // from the last one, to take the first one first with `pop`
    for (piece, [first, last]) in ends.iter().enumerate().rev() {
        at_node.entry(*first).or_default().push(piece);
        if first != last {
            at_node.entry(*last).or_default().push(piece);
        }
    }
    let (mut rings, mut loose) = (Vec::new(), Vec::new());
    let mut used = vec![false; ends.len()];
    for start in 0..ends.len() {
        if used[start] {
            continue;
        }
        let mut path: Ring = Vec::new();
        let mut here = ends[start][0];
        // where each node is on the path: before which piece
        let mut steps: HashMap<i64, usize> = HashMap::from([(here, 0)]);
        loop {
            let next = at_node.get_mut(&here).and_then(|pieces| std::iter::from_fn(|| pieces.pop()).find(|&piece| !used[piece]));
            if let Some(piece) = next {
                used[piece] = true;
                let backwards = ends[piece][0] != here;
                here = ends[piece][!backwards as usize];
                path.push((piece, backwards));
                if let Some(&step) = steps.get(&here) {
                    let ring = path.split_off(step);
                    for &(piece, backwards) in &ring[1..] {
                        steps.remove(&ends[piece][backwards as usize]);
                    }
                    rings.push(ring);
                } else {
                    steps.insert(here, path.len());
                }
            } else if let Some((piece, backwards)) = path.pop() {
                steps.remove(&here);
                here = ends[piece][backwards as usize];
                loose.push(ends[piece]);
            } else {
                break;
            }
        }
    }
    (rings, loose_ends(&loose))
}

/// The pieces left over make chains, without any ring: a node where an odd number of them meet ends one of these.
pub fn loose_ends(pieces: &[[i64; 2]]) -> Vec<[i64; 2]> {
    let mut at_node: HashMap<i64, Vec<usize>> = HashMap::new();
    for (piece, ends) in pieces.iter().enumerate() {
        for &end in ends {
            at_node.entry(end).or_default().push(piece);
        }
    }
    let mut used = HashSet::new();
    let mut chains = Vec::new();
    let mut starts: Vec<i64> = at_node.iter().filter(|(_, pieces)| pieces.len() % 2 == 1).map(|(&node, _)| node).collect();
    starts.sort_unstable();
    for start in starts {
        let mut here = start;
        while let Some(&piece) = at_node[&here].iter().find(|piece| !used.contains(*piece)) {
            used.insert(piece);
            here = if pieces[piece][0] == here { pieces[piece][1] } else { pieces[piece][0] };
        }
        if here != start {
            chains.push([start, here]);
        }
    }
    chains
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nodes of each ring, from its smallest one, in the direction of its smallest neighbour.
    fn joined(ends: &[[i64; 2]]) -> (Vec<Vec<i64>>, Vec<[i64; 2]>) {
        let (rings, loose) = join(ends);
        let mut rings: Vec<Vec<i64>> = rings
            .iter()
            .map(|ring| {
                for (step, next) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                    assert_eq!(ends[step.0][!step.1 as usize], ends[next.0][next.1 as usize], "{ring:?}");
                }
                let mut nodes: Vec<i64> = ring.iter().map(|&(piece, backwards)| ends[piece][backwards as usize]).collect();
                let smallest = (0..nodes.len()).min_by_key(|&i| nodes[i]).unwrap();
                nodes.rotate_left(smallest);
                if nodes.len() > 2 && nodes[1] > nodes[nodes.len() - 1] {
                    nodes[1..].reverse();
                }
                nodes
            })
            .collect();
        rings.sort();
        (rings, loose)
    }

    #[test]
    fn any_order_and_direction() {
        assert_eq!(joined(&[[1, 2], [4, 3], [2, 3], [1, 4]]), (vec![vec![1, 2, 3, 4]], vec![]));
        assert_eq!(joined(&[[5, 5], [1, 2], [7, 8], [2, 1], [8, 7]]), (vec![vec![1, 2], vec![5], vec![7, 8]], vec![]));
        assert_eq!(joined(&[]), (vec![], vec![]));
    }

    #[test]
    fn rings_that_touch_are_told_apart() {
        assert_eq!(joined(&[[1, 2], [2, 3], [3, 4], [4, 2], [2, 1]]), (vec![vec![1, 2], vec![2, 3, 4]], vec![]));
    }

    #[test]
    fn what_stays_open() {
        assert_eq!(joined(&[[2, 3], [1, 2], [4, 3]]), (vec![], vec![[1, 4]]));
        // a stray piece, wherever it comes in the list
        assert_eq!(joined(&[[2, 9], [1, 2], [2, 3], [3, 1]]), (vec![vec![1, 2, 3]], vec![[2, 9]]));
        assert_eq!(joined(&[[1, 2], [2, 3], [3, 1], [9, 2]]), (vec![vec![1, 2, 3]], vec![[2, 9]]));
        // three ways between the same two places: one ring, one too many
        let (rings, loose) = joined(&[[1, 2], [1, 2], [2, 1]]);
        assert_eq!((rings, loose), (vec![vec![1, 2]], vec![[1, 2]]));
    }

    #[test]
    fn every_piece_is_used_once() {
        let mut state = 5u64;
        let mut random = |limit: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 33) % limit) as i64
        };
        for _ in 0..2000 {
            let ends: Vec<[i64; 2]> = (0..random(12)).map(|_| [random(6), random(6)]).collect();
            let (rings, loose) = join(&ends);
            let mut pieces: Vec<usize> = rings.iter().flatten().map(|step| step.0).collect();
            pieces.sort();
            assert!(pieces.windows(2).all(|pair| pair[0] < pair[1]));
            // nothing is loose when every node has an even number of ends, and only then
            let odd: HashSet<i64> = (0..6).filter(|node| ends.iter().flatten().filter(|end| *end == node).count() % 2 == 1).collect();
            assert_eq!(loose.iter().flatten().copied().collect::<HashSet<_>>(), odd, "{ends:?}");
            assert_eq!(pieces.len() == ends.len(), odd.is_empty(), "{ends:?}");
            joined(&ends);
        }
    }
}
