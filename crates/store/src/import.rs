//! Filling a new world from an OpenStreetMap file.
//!
//! `Edit::save` looks for the version before, the lookups to undo and the extent of each object: an empty world has none of
//! these. The tables are written directly instead, in three passes, and end as `save` would have left them:
//! 1. the objects, as the file gives them, while the references they make are put aside (see `pairs`);
//! 2. the references, in order, next to the ids that exist: those that are found become the reverse lookups, the others
//!    are taken out of the objects that made them;
//! 3. what is drawn (see shape/build.rs) and the index of places.

mod read;

use crate::edit::Edit;
use crate::query::{counted_value, Counts};
use crate::types::*;
use crate::world::{Base, Journal, World};
use crate::shape::build::{build, Located};
use crate::sort::{Pair, Sorter};
use crate::{blob, schema, square, Error, Result};
use i18n::tr;
use rusqlite::ErrorCode;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Reading,
    Writing,
    /// What is drawn.
    Preparing,
    /// Building the indexes.
    Finishing,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ImportReport {
    pub imported: Counts,
    pub changeset: i64,
    /// Nodes and members the file refers to without holding them: an extract cuts through ways and relations. Each
    /// reference counts, and was removed.
    pub missing: u64,
    /// What suits the file: ocean if it has coastlines and all of them close, land otherwise. A town without a coast, or an
    /// extract that cuts one, would be in the sea. For `Edit::set_base`: the import does not touch the settings.
    pub base: Base,
}

/// References written between two calls of `progress`.
const REFERENCES_PER_STEP: u64 = 100_000;
/// Different tags counted in memory before they are added to the table.
const TAGS_IN_MEMORY: usize = 1_000_000;

impl World {
    /// Reads a `.osm`, `.osm.gz`, `.osm.bz2` or `.osm.pbf` file into this world, which must have no object yet, as one
    /// changeset of `user`. All or nothing. `progress` gets the step and how much of it is done, from 0 to 1; when it returns
    /// false, the import stops and leaves no trace.
    ///
    /// Negative ids, those of objects that were never uploaded, follow the largest id of the file.
    ///
    /// The world cannot be read during an import: `World::read` waits, then fails. If a snapshot is already open, the import
    /// works all the same, about twice slower and with twice the room on the disk.
    pub fn import(&self, file: &Path, user: i64, progress: &mut dyn FnMut(Step, f32) -> bool) -> Result<ImportReport> {
        self.set_journal(Journal::Rollback)?;
        let report = Import::run(self, file, user, &mut |step, done| if progress(step, done) { Ok(()) } else { Err(Error::Cancelled) });
        let restored = self.set_journal(Journal::Wal);
        report.and_then(|report| restored.map(|_| report))
    }
}

type Progress<'p> = &'p mut dyn FnMut(Step, f32) -> Result<()>;

struct Import<'w> {
    edit: Edit<'w>,
    revision: Revision,
    /// Of temporary files: next to the world, where there must be room for it anyway.
    directory: PathBuf,
    /// (node, way)
    way_nodes: Sorter<Pair>,
    /// (member, relation), for each kind of member.
    members: [Sorter<Pair>; 3],
    /// The nodes of the ways once they are known to exist.
    located: Sorter<Located>,
    /// Largest id of each kind in the file; read only if it has negative ones.
    largest: Option<[i64; 3]>,
    counts: [i64; 3],
    tag_uses: TagUses,
    area: Option<Area>,
    missing: u64,
    /// Some objects were written as deleted, only so that another version of them does not go unnoticed.
    has_deleted: bool,
}

impl<'w> Import<'w> {
    fn run(world: &'w World, file: &Path, user: i64, progress: Progress) -> Result<ImportReport> {
        let mut edit = world.write()?;
        if edit.first("SELECT EXISTS(SELECT 1 FROM node) OR EXISTS(SELECT 1 FROM way) OR EXISTS(SELECT 1 FROM relation)", [], |row| Ok(row.get(0)?))? == Some(true) {
            return Err(Error::NotEmpty);
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let changeset = edit.open_changeset(user, &vec![("comment".into(), format!("Import of {name}"))])?;
        let revision = edit.begin_upload(changeset)?;
        edit.0.execute_batch("DROP INDEX node_square; DROP INDEX shape_object")?;
        let directory = std::path::absolute(world.path())?.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut import = Import {
            edit,
            revision,
            way_nodes: Sorter::new(&directory),
            members: [Sorter::new(&directory), Sorter::new(&directory), Sorter::new(&directory)],
            located: Sorter::new(&directory),
            directory,
            largest: None,
            counts: [0; 3],
            tag_uses: TagUses::default(),
            area: None,
            missing: 0,
            has_deleted: false,
        };

        progress(Step::Reading, 0.0)?;
        read::read(file, &mut |objects, done| {
            import.add(objects, file, progress)?;
            progress(Step::Reading, done)
        })?;
        if import.has_deleted {
            for kind in Kind::ALL {
                import.edit.0.execute(&format!("DELETE FROM {} WHERE NOT visible", kind.name()), [])?;
            }
        }
        // the ways first: one that loses all its nodes disappears, which the relations must know. A relation stays even
        // empty, as OpenStreetMap allows: none disappears, so their order does not matter and cycles do no harm
        let [nodes, ways, relations] = std::mem::take(&mut import.members);
        let way_nodes = std::mem::take(&mut import.way_nodes);
        let total = way_nodes.len() + nodes.len() + ways.len() + relations.len();
        let mut done = 0;
        let mut one_more = || {
            done += 1;
            // a missing one is seen twice, hence `min`
            if done % REFERENCES_PER_STEP == 0 { progress(Step::Writing, (done as f32 / total as f32).min(1.0)) } else { Ok(()) }
        };
        import.write_references(Kind::Way, Kind::Node, way_nodes, &mut one_more)?;
        for (kind, members) in Kind::ALL.into_iter().zip([nodes, ways, relations]) {
            import.write_references(Kind::Relation, kind, members, &mut one_more)?;
        }
        progress(Step::Preparing, 0.0)?;
        let located = std::mem::take(&mut import.located);
        build(&import.edit, revision, located, &import.directory, &mut |done| progress(Step::Preparing, done))?;
        progress(Step::Finishing, 0.0)?;
        import.edit.0.execute_batch(schema::NODE_SQUARE_INDEX)?;
        import.finish(changeset)
    }

    fn add(&mut self, objects: Vec<Object>, file: &Path, progress: Progress) -> Result<()> {
        if self.largest.is_none() && objects.iter().any(has_negative_id) {
            self.largest = Some(largest_ids(file, progress)?);
        }
        let database = &self.edit.0;
        let mut add_node = database.prepare_cached("INSERT INTO node VALUES(?, ?, ?, ?, ?, ?, ?, ?)")?;
        let mut add_way = database.prepare_cached("INSERT INTO way VALUES(?, ?, ?, ?, ?, ?)")?;
        let mut add_relation = database.prepare_cached("INSERT INTO relation VALUES(?, ?, ?, ?, ?, ?)")?;
        for mut object in objects {
            if let Some(largest) = &self.largest {
                renumber(&mut object, largest)?;
            }
            let (kind, id) = (object.kind(), object.id);
            if id <= 0 {
                return Err(unusable(kind, id));
            }
            // a way without nodes is nowhere
            object.visible &= !matches!(&object.data, Data::Way(nodes) if nodes.is_empty());
            let tags = if object.visible { blob::from_tags(&object.tags) } else { None };
            let written = match &object.data {
                Data::Node { lat, lon } => add_node.execute((id, object.version, self.revision, object.visible, lat, lon, square::of(*lat, *lon), tags)),
                Data::Way(nodes) => add_way.execute((id, object.version, self.revision, object.visible, blob::from_ids(nodes), tags)),
                Data::Relation(members) => add_relation.execute((id, object.version, self.revision, object.visible, blob::from_members(members), tags)),
            };
            written.map_err(|e| if e.sqlite_error_code() == Some(ErrorCode::ConstraintViolation) { Error::ManyVersions(kind, id) } else { e.into() })?;
            if !object.visible {
                self.has_deleted = true;
                continue;
            }
            self.counts[kind as usize] += 1;
            self.tag_uses.count(&object.tags, 1);
            match object.data {
                // the other objects are where their nodes are
                Data::Node { lat, lon } => self.area = Some(self.area.map_or(Area::point(lat, lon), |area| area.union(Area::point(lat, lon)))),
                Data::Way(nodes) => {
                    for node in nodes {
                        self.way_nodes.push((node, id))?;
                    }
                }
                Data::Relation(members) => {
                    for member in members {
                        self.members[member.kind as usize].push((member.id, id))?;
                    }
                }
            }
        }
        if self.tag_uses.different > TAGS_IN_MEMORY {
            self.tag_uses.write(&self.edit)?;
        }
        Ok(())
    }

    /// Writes the reverse lookups of references (what is referred to, who refers to it), and removes from their owners those
    /// to nothing. `one_more` is called for each reference.
    fn write_references(&mut self, owner_kind: Kind, kind: Kind, references: Sorter<Pair>, one_more: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        // (owner, what it refers to in vain)
        let mut missing = Sorter::new(&self.directory);
        {
            let mut existing = Existing { edit: &self.edit, kind, found: Vec::new() };
            let mut add = self.edit.0.prepare_cached(match owner_kind {
                Kind::Way => "INSERT INTO way_node VALUES(?2, ?3)",
                _ => "INSERT INTO relation_member VALUES(?1, ?2, ?3)",
            })?;
            let mut last = None;
            for reference in references.sorted()? {
                let (id, owner) = reference?;
                // a way may go through a node twice
                if last.replace((id, owner)) == Some((id, owner)) {
                    continue;
                }
                if let Some((lat, lon)) = existing.find(id)? {
                    add.execute((kind as i64, id, owner))?;
                    if owner_kind == Kind::Way {
                        self.located.push(Located { way: owner, node: id, lat, lon })?;
                    }
                    one_more()?;
                } else {
                    missing.push((owner, id))?;
                }
            }
        }
        let mut missing = missing.sorted()?.peekable();
        let mut ids = Vec::new();
        while let Some(reference) = missing.next() {
            let (owner, id) = reference?;
            ids.push(id);
            if !matches!(missing.peek(), Some(Ok(next)) if next.0 == owner) {
                self.cut(owner_kind, owner, kind, &ids)?;
                ids.clear();
            }
            one_more()?;
        }
        Ok(())
    }

    /// Takes references out of a way or relation. `missing` is sorted.
    fn cut(&mut self, owner_kind: Kind, owner: i64, kind: Kind, missing: &[i64]) -> Result<()> {
        let object = self.edit.object(owner_kind, owner)?.ok_or_else(|| Error::Damaged(format!("no {} {owner}", owner_kind.name())))?;
        let is_missing = |id: i64| missing.binary_search(&id).is_ok();
        match object.data {
            Data::Node { .. } => {}
            Data::Way(mut nodes) => {
                let before = nodes.len();
                nodes.retain(|&node| !is_missing(node));
                self.missing += (before - nodes.len()) as u64;
                if nodes.is_empty() {
                    self.edit.0.prepare_cached("DELETE FROM way WHERE id=?")?.execute([owner])?;
                    self.counts[Kind::Way as usize] -= 1;
                    self.tag_uses.count(&object.tags, -1);
                } else {
                    self.edit.0.prepare_cached("UPDATE way SET nodes=? WHERE id=?")?.execute((blob::from_ids(&nodes), owner))?;
                }
            }
            Data::Relation(mut members) => {
                let before = members.len();
                members.retain(|member| member.kind != kind || !is_missing(member.id));
                self.missing += (before - members.len()) as u64;
                self.edit.0.prepare_cached("UPDATE relation SET members=? WHERE id=?")?.execute((blob::from_members(&members), owner))?;
            }
        }
        Ok(())
    }

    fn finish(mut self, changeset: i64) -> Result<ImportReport> {
        self.tag_uses.write(&self.edit)?;
        self.edit.0.execute("DELETE FROM tag_use WHERE uses<=0", [])?;
        let [nodes, ways, relations] = self.counts;
        for (name, count) in [("nodes", nodes), ("ways", ways), ("relations", relations)] {
            self.edit.0.execute("UPDATE setting SET value=? WHERE name=?", (count, name))?;
        }
        // a planet has more objects than `Changeset::created` can say
        let created = self.counts.iter().sum::<i64>().min(u32::MAX as i64);
        let area = self.area.map(|area| (area.min_lat, area.min_lon, area.max_lat, area.max_lon));
        self.edit.0.execute("UPDATE changeset SET created=? WHERE id=?", (created, changeset))?;
        if let Some((min_lat, min_lon, max_lat, max_lon)) = area {
            self.edit.0.execute("UPDATE changeset SET min_lat=?, min_lon=?, max_lat=?, max_lon=? WHERE id=?", (min_lat, min_lon, max_lat, max_lon, changeset))?;
        }
        let has_only_closed_coasts = self.edit.first("SELECT EXISTS(SELECT 1 FROM coast_way) AND NOT EXISTS(SELECT 1 FROM coast_way WHERE ring IS NULL)", [], |row| Ok(row.get(0)?))? == Some(true);
        let base = if has_only_closed_coasts { Base::Ocean } else { Base::Land };
        self.edit.close_changeset(changeset, now())?;
        self.edit.commit()?;
        Ok(ImportReport { imported: Counts { nodes: nodes as u64, ways: ways as u64, relations: relations as u64 }, changeset, missing: self.missing, base })
    }
}

fn unusable(kind: Kind, id: i64) -> Error {
    Error::Unreadable(tr!("{kind} {id} has a number that cannot be used", kind = kind.name(), id = id))
}

/// Calls `visit` with every id an object holds: its own and those it refers to.
fn visit_ids(object: &mut Object, visit: &mut dyn FnMut(Kind, &mut i64) -> Result<()>) -> Result<()> {
    visit(object.kind(), &mut object.id)?;
    match &mut object.data {
        Data::Node { .. } => Ok(()),
        Data::Way(nodes) => nodes.iter_mut().try_for_each(|node| visit(Kind::Node, node)),
        Data::Relation(members) => members.iter_mut().try_for_each(|member| visit(member.kind, &mut member.id)),
    }
}

fn has_negative_id(object: &Object) -> bool {
    object.id < 0
        || match &object.data {
            Data::Node { .. } => false,
            Data::Way(nodes) => nodes.iter().any(|&node| node < 0),
            Data::Relation(members) => members.iter().any(|member| member.id < 0),
        }
}

/// Those that are referred to without being there count too: a new id must not be taken for one of them.
fn largest_ids(file: &Path, progress: Progress) -> Result<[i64; 3]> {
    let mut largest = [0; 3];
    read::read(file, &mut |objects, _| {
        for mut object in objects {
            visit_ids(&mut object, &mut |kind, id| {
                largest[kind as usize] = largest[kind as usize].max(*id);
                Ok(())
            })?;
        }
        progress(Step::Reading, 0.0)
    })?;
    Ok(largest)
}

/// -1 becomes the first id after the largest, -2 the next one: the same everywhere, with no table to keep.
fn renumber(object: &mut Object, largest: &[i64; 3]) -> Result<()> {
    visit_ids(object, &mut |kind, id| {
        if *id < 0 {
            *id = largest[kind as usize].checked_sub(*id).ok_or_else(|| unusable(kind, *id))?;
        }
        Ok(())
    })
}

/// Finds objects asked for in growing order. Reads them by small groups, which suits both the nodes of ways (almost every
/// node is asked for) and those of relations (one in hundreds).
struct Existing<'e, 'w> {
    edit: &'e Edit<'w>,
    kind: Kind,
    /// Every object from the first to the last of these, with its place (0, 0 when it is not a node).
    found: Vec<(i64, i32, i32)>,
}

impl Existing<'_, '_> {
    /// Its place; None if it does not exist.
    fn find(&mut self, id: i64) -> Result<Option<(i32, i32)>> {
        if self.found.last().is_none_or(|last| last.0 < id) {
            let place = if self.kind == Kind::Node { "lat, lon" } else { "0, 0" };
            self.found = self.edit.rows(&format!("SELECT id, {place} FROM {} WHERE id>=? ORDER BY id LIMIT 100", self.kind.name()), [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        }
        Ok(self.found.binary_search_by_key(&id, |found| found.0).ok().map(|at| (self.found[at].1, self.found[at].2)))
    }
}

/// Uses of each key and counted value, on their way to `tag_use`.
#[derive(Default)]
struct TagUses {
    /// By key, then value; "" for the total of the key.
    uses: HashMap<String, HashMap<String, i64>>,
    /// How many counts `uses` holds.
    different: usize,
}

impl TagUses {
    fn count(&mut self, tags: &Tags, change: i64) {
        for (key, value) in tags {
            if !self.uses.contains_key(key) {
                self.uses.insert(key.clone(), HashMap::new());
            }
            let values = self.uses.get_mut(key).expect("just added");
            let counted = Some(counted_value(value)).filter(|value| !value.is_empty());
            for value in std::iter::once("").chain(counted) {
                match values.get_mut(value) {
                    Some(uses) => *uses += change,
                    None => {
                        values.insert(value.into(), change);
                        self.different += 1;
                    }
                }
            }
        }
    }

    fn write(&mut self, edit: &Edit) -> Result<()> {
        let mut add = edit.0.prepare_cached("INSERT INTO tag_use VALUES(?, ?, ?) ON CONFLICT DO UPDATE SET uses=uses+excluded.uses")?;
        for (key, values) in std::mem::take(self).uses {
            for (value, uses) in values {
                add.execute((&key, value, uses))?;
            }
        }
        Ok(())
    }
}
