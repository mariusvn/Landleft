use crate::query::{counted_value, data_to_blob, Db};
use crate::search::TaggedObjects;
use crate::types::*;
use crate::world::{Base, Settings};
use crate::{blob, square, Error, Result};
use std::collections::{BTreeSet, HashMap};
use std::sync::MutexGuard;

/// The one transaction that writes. Dropped without `commit`, it leaves no trace. Reads what it already wrote, except the
/// totals and tag counts, which are written at the end.
pub struct Edit<'w> {
    db: MutexGuard<'w, Db>,
    is_wanted: &'w (dyn Fn() -> bool + Sync),
    pub(crate) found: Option<TaggedObjects>,
    upload: Option<Upload>,
    /// To add to `tag_use` at the end: an upload often repeats the same few tags.
    pub(crate) tag_uses: HashMap<(String, String), i64>,
    /// To add to the totals of visible nodes, ways and relations.
    totals: [i64; 3],
}

/// The revision being made.
struct Upload {
    revision: Revision,
    changeset: i64,
    created: u32,
    modified: u32,
    deleted: u32,
    area: Option<Area>,
    /// What it wrote, as it was before: None for what did not exist.
    touched: HashMap<(Kind, i64), Option<Object>>,
}

impl std::ops::Deref for Edit<'_> {
    type Target = Db;
    fn deref(&self) -> &Db {
        &self.db
    }
}

impl Drop for Edit<'_> {
    fn drop(&mut self) {
        if !self.db.0.is_autocommit() {
            let _ = self.db.0.execute_batch("ROLLBACK");
        }
    }
}

impl<'w> Edit<'w> {
    pub(crate) fn begin(db: MutexGuard<'w, Db>) -> Result<Edit<'w>> {
        db.0.execute_batch("BEGIN IMMEDIATE")?;
        Ok(Edit { db, is_wanted: &|| true, found: None, upload: None, tag_uses: HashMap::new(), totals: [0; 3] })
    }

    /// Whatever takes long fails with `Error::Cancelled` once this answers false, `commit` included: drop the edit then.
    pub fn give_up_unless(&mut self, is_wanted: &'w (dyn Fn() -> bool + Sync)) {
        self.is_wanted = is_wanted;
    }

    pub fn check_wanted(&self) -> Result<()> {
        if (self.is_wanted)() { Ok(()) } else { Err(Error::Cancelled) }
    }

    /// Saves `set_dictionary` or `replace_tag` from looking for them again.
    pub fn use_found(&mut self, found: TaggedObjects) {
        self.found = Some(found);
    }

    pub fn commit(mut self) -> Result<()> {
        self.end_upload()?;
        for ((key, value), change) in std::mem::take(&mut self.tag_uses) {
            if change != 0 {
                self.0.prepare_cached("INSERT INTO tag_use VALUES(?, ?, ?) ON CONFLICT DO UPDATE SET uses=uses+excluded.uses")?.execute((&key, &value, change))?;
                self.0.prepare_cached("DELETE FROM tag_use WHERE key=? AND value=? AND uses<=0")?.execute((&key, &value))?;
            }
        }
        for (name, change) in ["nodes", "ways", "relations"].into_iter().zip(self.totals) {
            if change != 0 {
                self.0.execute("UPDATE setting SET value=value+? WHERE name=?", (change, name))?;
            }
        }
        self.0.execute_batch("COMMIT")?;
        Ok(())
    }

    pub fn rename_world(&mut self, name: &str) -> Result<()> {
        self.0.execute("UPDATE setting SET value=? WHERE name='name'", [name])?;
        Ok(())
    }

    /// All of them but the base, which `set_base` explains.
    pub fn set_settings(&mut self, settings: &Settings) -> Result<()> {
        let mut set = self.0.prepare("INSERT OR REPLACE INTO setting VALUES(?, ?)")?;
        set.execute(("name", &settings.name))?;
        set.execute(("credit", &settings.credit))?;
        set.execute(("licence", &settings.licence))?;
        set.execute(("first_view", settings.first_view.map(|[zoom, lat, lon]| format!("{zoom}/{lat}/{lon}"))))?;
        set.execute(("largest_area", settings.largest_area))?;
        set.execute(("most_nodes", settings.most_nodes))?;
        Ok(())
    }

    /// Every land becomes sea and the reverse, in the past too, and no revision tells of it: for a world just made.
    pub fn set_base(&mut self, base: Base) -> Result<()> {
        self.0.execute("UPDATE setting SET value=? WHERE name='base'", [base.code()])?;
        Ok(())
    }

    // ---------------- changesets ----------------

    pub fn open_changeset(&mut self, user: i64, tags: &Tags) -> Result<i64> {
        self.0.execute("INSERT INTO changeset(user, opened, tags) VALUES(?, ?, ?)", (user, now(), blob::from_tags(tags).unwrap_or_default()))?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn set_changeset_tags(&mut self, changeset: i64, tags: &Tags) -> Result<()> {
        self.0.execute("UPDATE changeset SET tags=? WHERE id=?", (blob::from_tags(tags).unwrap_or_default(), changeset))?;
        Ok(())
    }

    /// `at` may be in the past: a changeset forgotten for an hour closed when its hour ended.
    pub fn close_changeset(&mut self, changeset: i64, at: Millis) -> Result<()> {
        self.0.execute("UPDATE changeset SET closed=? WHERE id=? AND closed IS NULL", (at, changeset))?;
        Ok(())
    }

    // ---------------- uploads ----------------

    /// Starts a revision: what `save` writes from now on belongs to it.
    pub fn begin_upload(&mut self, changeset: i64) -> Result<Revision> {
        self.end_upload()?;
        // the clock of the computer may be set back; the history may not
        self.0.execute("INSERT INTO revision(at, changeset) SELECT max(?, coalesce((SELECT max(at) FROM revision), 0)), ?", (now(), changeset))?;
        let revision = self.0.last_insert_rowid();
        self.upload = Some(Upload { revision, changeset, created: 0, modified: 0, deleted: 0, area: None, touched: HashMap::new() });
        Ok(revision)
    }

    /// The shapes follow once all is written: several changes often touch the same ones.
    fn end_upload(&mut self) -> Result<()> {
        let Some(upload) = self.upload.take() else { return Ok(()) };
        self.0.execute("UPDATE changeset SET created=created+?, modified=modified+?, deleted=deleted+? WHERE id=?", (upload.created, upload.modified, upload.deleted, upload.changeset))?;
        if let Some(area) = upload.area {
            self.0.execute(
                "UPDATE changeset SET min_lat=min(coalesce(min_lat, ?1), ?1), min_lon=min(coalesce(min_lon, ?2), ?2), max_lat=max(coalesce(max_lat, ?3), ?3), max_lon=max(coalesce(max_lon, ?4), ?4) WHERE id=?5",
                (area.min_lat, area.min_lon, area.max_lat, area.max_lon, upload.changeset),
            )?;
        }
        let redrawn = self.update_shapes(upload.revision, upload.touched, &|| self.check_wanted())?;
        self.save_redrawn(upload.revision, redrawn)
    }

    /// A number no object of this kind ever had.
    pub fn new_id(&self, kind: Kind) -> Result<i64> {
        let last: Option<i64> = self.0.prepare_cached(&format!("SELECT max(id) FROM {}", kind.name()))?.query_row([], |row| row.get(0))?;
        Ok(last.unwrap_or(0).max(0) + 1)
    }

    /// Writes a version of an object, its `revision` set to the current upload's, and keeps everything that follows from
    /// it: the version it replaces goes to history, reverse lookups, totals, tag counts, what the changeset touched.
    /// Checks nothing: that the version is the next one, that members exist, is for the caller.
    pub fn save(&mut self, object: &Object) -> Result<()> {
        self.check_wanted()?;
        let revision = self.upload.as_ref().ok_or_else(|| Error::Damaged("saved outside an upload".into()))?.revision;
        let kind = object.kind();
        let before = self.object(kind, object.id)?;
        if let Some(before) = &before {
            self.0.prepare_cached("INSERT INTO old_version VALUES(?, ?, ?, ?, ?, ?, ?, ?)")?.execute((
                kind as i64,
                before.id,
                before.version,
                before.revision,
                revision,
                before.visible,
                data_to_blob(&before.data),
                blob::from_tags(&before.tags),
            ))?;
            if before.visible {
                self.count(before, -1);
                self.set_lookups(before, false)?;
            }
        }
        let tags = blob::from_tags(&object.tags);
        match &object.data {
            Data::Node { lat, lon } => self
                .0
                .prepare_cached("INSERT OR REPLACE INTO node VALUES(?, ?, ?, ?, ?, ?, ?, ?)")?
                .execute((object.id, object.version, revision, object.visible, lat, lon, square::of(*lat, *lon), tags))?,
            Data::Way(nodes) => {
                self.0.prepare_cached("INSERT OR REPLACE INTO way VALUES(?, ?, ?, ?, ?, ?)")?.execute((object.id, object.version, revision, object.visible, blob::from_ids(nodes), tags))?
            }
            Data::Relation(members) => {
                self.0.prepare_cached("INSERT OR REPLACE INTO relation VALUES(?, ?, ?, ?, ?, ?)")?.execute((object.id, object.version, revision, object.visible, blob::from_members(members), tags))?
            }
        };
        if object.visible {
            self.count(object, 1);
            self.set_lookups(object, true)?;
        }
        self.0.prepare_cached("INSERT INTO change VALUES(?, ?, ?, ?)")?.execute((revision, kind as i64, object.id, object.version))?;
        let touched = match &before {
            Some(before) => [self.extent(before, object)?, self.extent(object, before)?],
            None => [self.extent(object, object)?, None],
        };
        let upload = self.upload.as_mut().expect("checked above");
        match &before {
            _ if !object.visible => upload.deleted += 1,
            None => upload.created += 1,
            Some(_) => upload.modified += 1,
        }
        upload.area = touched.into_iter().flatten().chain(upload.area).reduce(Area::union);
        // the first time, before this upload
        upload.touched.entry((kind, object.id)).or_insert(before);
        Ok(())
    }

    fn count(&mut self, object: &Object, change: i64) {
        self.totals[object.kind() as usize] += change;
        for (key, value) in &object.tags {
            *self.tag_uses.entry((key.clone(), String::new())).or_default() += change;
            let value = counted_value(value);
            if !value.is_empty() {
                *self.tag_uses.entry((key.clone(), value.into())).or_default() += change;
            }
        }
    }

    /// Writes or removes what finds this object from its nodes or members.
    fn set_lookups(&mut self, object: &Object, present: bool) -> Result<()> {
        match &object.data {
            Data::Node { .. } => {}
            Data::Way(nodes) => {
                let sql = if present { "INSERT INTO way_node VALUES(?, ?)" } else { "DELETE FROM way_node WHERE node=? AND way=?" };
                let mut statement = self.0.prepare_cached(sql)?;
                for node in nodes.iter().collect::<BTreeSet<_>>() {
                    statement.execute((node, object.id))?;
                }
            }
            Data::Relation(members) => {
                let sql = if present { "INSERT INTO relation_member VALUES(?, ?, ?)" } else { "DELETE FROM relation_member WHERE kind=? AND member=? AND relation=?" };
                let mut statement = self.0.prepare_cached(sql)?;
                for (kind, member) in members.iter().map(|member| (member.kind as i64, member.id)).collect::<BTreeSet<_>>() {
                    statement.execute((kind, member, object.id))?;
                }
            }
        }
        Ok(())
    }

    /// Where a change of `object` shows. For a relation, only the nodes and ways that `other`, its version before or
    /// after, does not have in the same role: changing one member of a country does not touch the whole country. Changing
    /// its tags, or the relations in it, does.
    fn extent(&self, object: &Object, other: &Object) -> Result<Option<Area>> {
        match &object.data {
            Data::Node { lat, lon } => Ok(Some(Area::point(*lat, *lon))),
            Data::Way(nodes) => self.extent_of_nodes(nodes),
            Data::Relation(members) => {
                fn keys(members: &[Member]) -> BTreeSet<(Kind, i64, &str)> {
                    members.iter().map(|member| (member.kind, member.id, member.role.as_str())).collect()
                }
                let kept = match &other.data {
                    Data::Relation(others) if !std::ptr::eq(object, other) => {
                        let (old, new) = (keys(others), keys(members));
                        let same_tags = object.tags.iter().collect::<BTreeSet<_>>() == other.tags.iter().collect();
                        let same_relations = old.symmetric_difference(&new).all(|member| member.0 != Kind::Relation);
                        if same_tags && same_relations { old } else { BTreeSet::new() }
                    }
                    _ => BTreeSet::new(),
                };
                let mut area: Option<Area> = None;
                for member in members.iter().filter(|member| !kept.contains(&(member.kind, member.id, member.role.as_str()))) {
                    let found = match (member.kind, self.object(member.kind, member.id)?.map(|member| member.data)) {
                        (Kind::Node, Some(Data::Node { lat, lon })) => Some(Area::point(lat, lon)),
                        (Kind::Way, Some(Data::Way(nodes))) => self.extent_of_nodes(&nodes)?,
                        _ => None,
                    };
                    area = area.into_iter().chain(found).reduce(Area::union);
                }
                Ok(area)
            }
        }
    }

    fn extent_of_nodes(&self, nodes: &[i64]) -> Result<Option<Area>> {
        let mut statement = self.0.prepare_cached("SELECT lat, lon FROM node WHERE id=?")?;
        let mut area: Option<Area> = None;
        for node in nodes {
            let mut rows = statement.query([node])?;
            if let Some(row) = rows.next()? {
                area = area.into_iter().chain([Area::point(row.get(0)?, row.get(1)?)]).reduce(Area::union);
            }
        }
        Ok(area)
    }
}
