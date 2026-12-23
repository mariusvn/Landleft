//! Keeps the shapes in step with the objects, at the end of each upload: those of what it wrote, and of what depends on it.

use super::coast::TouchedWay;
use super::prepare::{self, Prepared};
use super::redrawn::Redrawn;
use super::{band, project, rings, rules, Frame, Place, LAST_ZOOM};
use crate::query::Db;
use crate::types::*;
use crate::{blob, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The ways of an area's border, if the object is one, with the level it gives them.
fn border(object: &Option<Object>) -> (BTreeSet<i64>, Option<u8>) {
    match object {
        Some(Object { tags, data: Data::Relation(members), .. }) if rules::is_assembled(tags) => (rings::border_ways(members).into_iter().map(|way| way.0).collect(), rules::border_level(tags)),
        _ => Default::default(),
    }
}

impl Db {
    /// Where nodes are; those that do not exist are left out.
    pub(super) fn places(&self, nodes: &[i64]) -> Result<Vec<Place>> {
        let mut statement = self.0.prepare_cached("SELECT lat, lon FROM node WHERE id=?")?;
        let mut places = Vec::with_capacity(nodes.len());
        for node in nodes {
            let mut rows = statement.query([node])?;
            if let Some(row) = rows.next()? {
                places.push(project(row.get(0)?, row.get(1)?));
            }
        }
        Ok(places)
    }

    /// `touched`: the objects an upload wrote, as they were before it. Returns where the drawing changed, for `save_redrawn`.
    /// `go_on`: called for each object, fails when nobody wants this any more.
    pub(crate) fn update_shapes(&self, revision: Revision, touched: HashMap<(Kind, i64), Option<Object>>, go_on: &dyn Fn() -> Result<()>) -> Result<Vec<Redrawn>> {
        let meanings = self.meanings()?;
        let mut redrawn = Vec::new();
        // nodes that were somewhere and are now elsewhere
        let mut moved: HashMap<i64, (Place, Place)> = HashMap::new();
        // ways to draw again, and whether they have other nodes than before
        let mut ways: BTreeMap<i64, bool> = BTreeMap::new();
        // areas to draw again: with None, from their ways; otherwise only these nodes moved
        let mut areas: BTreeMap<i64, Option<BTreeSet<i64>>> = BTreeMap::new();

        for ((kind, id), before) in touched {
            go_on()?;
            let before = before.filter(|object| object.visible);
            let now = self.object(kind, id)?.filter(|object| object.visible);
            let has_same_data = before.as_ref().map(|object| &object.data) == now.as_ref().map(|object| &object.data);
            match kind {
                Kind::Node => {
                    let place = |object: &Option<Object>| object.as_ref().and_then(|object| if let Data::Node { lat, lon } = object.data { Some(project(lat, lon)) } else { None });
                    let (old, new) = (place(&before), place(&now));
                    if old != new {
                        let is_move = old.zip(new).map(|places| moved.insert(id, places)).is_some();
                        for way in self.ways_of(id)? {
                            *ways.entry(way).or_default() |= !is_move;
                        }
                    }
                    if [&before, &now].into_iter().flatten().any(|object| !object.tags.is_empty()) {
                        let shapes = now.as_ref().zip(new).map(|(object, place)| prepare::of_node(&object.tags, place, &meanings));
                        self.replace_shapes(revision, kind, id, shapes.unwrap_or_default(), &mut redrawn)?;
                    }
                }
                Kind::Way => *ways.entry(id).or_default() |= !has_same_data,
                Kind::Relation => {
                    let ((old_ways, old_level), (new_ways, new_level)) = (border(&before), border(&now));
                    if !has_same_data {
                        areas.insert(id, None);
                    } else {
                        areas.entry(id).or_insert(Some(BTreeSet::new()));
                    }
                    // the ways that get another level
                    let touched: Vec<i64> = if old_level == new_level { old_ways.symmetric_difference(&new_ways).copied().collect() } else { old_ways.union(&new_ways).copied().collect() };
                    if old_level.or(new_level).is_some() {
                        for way in touched {
                            ways.entry(way).or_default();
                        }
                    }
                }
            }
        }

        let mut coasts = Vec::new();
        // for each relation that holds a way: None if it is not an area, else its level
        let mut levels: HashMap<i64, Option<Option<u8>>> = HashMap::new();
        for (id, has_other_nodes) in ways {
            go_on()?;
            let (tags, nodes) = match self.object(Kind::Way, id)? {
                Some(Object { visible: true, tags, data: Data::Way(nodes), .. }) => (tags, nodes),
                _ => Default::default(),
            };
            coasts.push(TouchedWay {
                id,
                ends: match nodes[..] {
                    [first, .., last] if rules::is_coastline(&tags) => Some([first, last]),
                    _ => None,
                },
                is_redrawn: has_other_nodes || nodes.iter().any(|node| moved.contains_key(node)),
            });
            let its_moved: Vec<i64> = nodes.iter().copied().filter(|node| moved.contains_key(node)).collect();
            let mut lowest: Option<u8> = None;
            for relation in self.relations_of(Kind::Way, id)? {
                let known = match levels.get(&relation) {
                    Some(known) => *known,
                    None => {
                        let tags = self.first("SELECT tags FROM relation WHERE id=? AND visible", [relation], |row| blob::to_tags(row.get_ref(0)?.as_blob_or_null().map_err(rusqlite::Error::from)?))?;
                        let level = tags.filter(|tags| rules::is_assembled(tags)).map(|tags| rules::border_level(&tags));
                        levels.insert(relation, level);
                        level
                    }
                };
                let Some(level) = known else { continue };
                lowest = lowest.into_iter().chain(level).min();
                if has_other_nodes {
                    areas.insert(relation, None);
                } else if !its_moved.is_empty()
                    && let Some(nodes) = areas.entry(relation).or_insert(Some(BTreeSet::new()))
                {
                    nodes.extend(&its_moved);
                }
            }
            let tags = prepare::way_tags(tags, lowest);
            let shapes = if tags.is_empty() { Vec::new() } else { prepare::of_way(&tags, &nodes, self.places(&nodes)?, &meanings) };
            self.replace_shapes(revision, Kind::Way, id, shapes, &mut redrawn)?;
        }
        self.update_coasts(revision, coasts, &mut redrawn)?;

        for (id, its_moved) in areas {
            go_on()?;
            let shapes = match self.object(Kind::Relation, id)? {
                Some(Object { visible: true, tags, data: Data::Relation(members), .. }) if rules::is_assembled(&tags) => {
                    let known = match its_moved {
                        Some(nodes) => self.rings_with_moves(id, nodes.iter().map(|node| moved[node]).collect())?,
                        None => None,
                    };
                    match known {
                        Some(rings) => prepare::of_relation(&tags, rings, true, &meanings),
                        None => {
                            let all = self.assemble(&members)?;
                            prepare::of_relation(&tags, all.rings, all.is_whole, &meanings)
                        }
                    }
                }
                _ => Vec::new(),
            };
            self.replace_shapes(revision, Kind::Relation, id, shapes, &mut redrawn)?;
        }
        Ok(redrawn)
    }

    /// The rings of an area as last drawn, but for nodes of its border that moved from a place to another. It saves reading
    /// the thousands of ways of a country. None when the shape cannot tell: it left something out, or two nodes were at the
    /// same place.
    fn rings_with_moves(&self, relation: i64, mut moves: Vec<(Place, Place)>) -> Result<Option<Vec<Vec<Place>>>> {
        let data = self.first("SELECT data FROM shape WHERE kind=? AND object=? AND zoom>=?", (Kind::Relation as i64, relation, band(LAST_ZOOM).0), |row| Ok(row.get::<_, Vec<u8>>(0)?))?;
        let Some(data) = data else { return Ok(None) };
        let mut drawn = blob::to_shape(&data)?;
        moves.sort_unstable();
        let mut found = HashSet::new();
        for place in drawn.parts.iter_mut().flatten() {
            if let Ok(at) = moves.binary_search_by_key(place, |places| places.0) {
                *place = moves[at].1;
                if !found.insert(at) {
                    return Ok(None);
                }
            }
        }
        Ok((drawn.is_whole && found.len() == moves.len()).then_some(drawn.parts))
    }

    /// Writes the shapes of an object where they differ from the present ones, which end at this revision.
    fn replace_shapes(&self, revision: Revision, kind: Kind, object: i64, mut new: Vec<Prepared>, redrawn: &mut Vec<Redrawn>) -> Result<()> {
        struct Old {
            id: i64,
            revision: Revision,
            zoom: u8,
            data: Vec<u8>,
        }
        let mut redraw = |frame: Frame, zoom: u8| redrawn.push(Redrawn { frame, first_zoom: zoom, last_zoom: band(zoom).1 });
        let old = self.rows("SELECT id, revision, zoom, data FROM shape WHERE kind=? AND object=?", (kind as i64, object), |row| {
            Ok(Old { id: row.get(0)?, revision: row.get(1)?, zoom: row.get(2)?, data: row.get(3)? })
        })?;
        for old in old {
            let next = new.iter().position(|next| band(next.zoom) == band(old.zoom)).map(|at| new.swap_remove(at));
            if next.as_ref().is_some_and(|next| (next.zoom, &next.data) == (old.zoom, &old.data)) {
                continue;
            }
            let data = next.as_ref().and_then(|next| blob::splice(&old.data, &next.data)).unwrap_or(old.data);
            let old_frame = self.archive_shape(revision, kind as i64, object, old.id, old.revision, old.zoom, &data)?;
            match next {
                Some(next) if next.frame == old_frame => {
                    redraw(old_frame, old.zoom.min(next.zoom));
                    self.put_shape(revision, old.id, &next)?;
                }
                Some(next) => {
                    redraw(old_frame, old.zoom);
                    redraw(next.frame, next.zoom);
                    self.put_shape(revision, old.id, &next)?;
                }
                None => {
                    redraw(old_frame, old.zoom);
                    self.remove_shape(old.id)?;
                }
            }
        }
        for new in new {
            redraw(new.frame, new.zoom);
            self.add_shape(revision, kind as i64, object, &new)?;
        }
        Ok(())
    }

    /// Copies a present row to the past, with `data` as its blob. Returns its frame.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn archive_shape(&self, until: Revision, kind: i64, object: i64, id: i64, revision: Revision, zoom: u8, data: &[u8]) -> Result<Frame> {
        let bounds = self.0.prepare_cached("SELECT min_x, max_x, min_y, max_y FROM shape_box WHERE id=?")?.query_row([id], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?]))?;
        let old_id = self.0.prepare_cached("INSERT INTO old_shape(kind, object, revision, until, zoom, data) VALUES(?, ?, ?, ?, ?, ?)")?.insert((kind, object, revision, until, zoom, data))?;
        let [min_x, max_x, min_y, max_y] = bounds;
        self.0.prepare_cached("INSERT INTO old_shape_box VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)")?.execute((old_id, min_x, max_x, min_y, max_y, zoom, band(zoom).1, revision, until - 1))?;
        Ok(Frame::from_tree(bounds))
    }

    /// Writes a shape over another one of the same band: it stays next to its neighbours in the file.
    pub(super) fn put_shape(&self, revision: Revision, id: i64, next: &Prepared) -> Result<()> {
        self.0.prepare_cached("UPDATE shape SET revision=?, zoom=?, data=? WHERE id=?")?.execute((revision, next.zoom, &next.data, id))?;
        let [min_x, max_x, min_y, max_y] = next.frame.to_tree();
        // a row that is written goes out of the tree and in again, even when nothing in it is new
        let sql = "UPDATE shape_box SET min_x=?1, max_x=?2, min_y=?3, max_y=?4, min_zoom=?5 WHERE id=?6 AND NOT (min_x=?1 AND max_x=?2 AND min_y=?3 AND max_y=?4 AND min_zoom=?5)";
        self.0.prepare_cached(sql)?.execute((min_x, max_x, min_y, max_y, next.zoom, id))?;
        Ok(())
    }

    pub(super) fn remove_shape(&self, id: i64) -> Result<()> {
        self.0.prepare_cached("DELETE FROM shape WHERE id=?")?.execute([id])?;
        self.0.prepare_cached("DELETE FROM shape_box WHERE id=?")?.execute([id])?;
        Ok(())
    }

    /// `kind`: that of the object, or `COAST`.
    pub(super) fn add_shape(&self, revision: Revision, kind: i64, object: i64, new: &Prepared) -> Result<()> {
        let id = self.0.prepare_cached("INSERT INTO shape(kind, object, revision, zoom, data) VALUES(?, ?, ?, ?, ?)")?.insert((kind, object, revision, new.zoom, &new.data))?;
        let [min_x, max_x, min_y, max_y] = new.frame.to_tree();
        self.0.prepare_cached("INSERT INTO shape_box VALUES(?, ?, ?, ?, ?, ?, ?)")?.execute((id, min_x, max_x, min_y, max_y, new.zoom, band(new.zoom).1))?;
        Ok(())
    }
}
