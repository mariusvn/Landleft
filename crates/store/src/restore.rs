//! Undoing a changeset, and going back to a restore point. Nothing is erased: both are new uploads, which put back earlier
//! contents, and can be undone as well.

use crate::edit::Edit;
use crate::query::Db;
use crate::types::*;
use crate::upload::{Action, Change, Refusal};
use crate::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`.
pub(crate) const TABLES: &str =
    "CREATE TABLE IF NOT EXISTS restore_point(id INTEGER PRIMARY KEY, name TEXT NOT NULL, revision INTEGER NOT NULL, created INTEGER NOT NULL);";

/// A moment of the world with a name.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RestorePoint {
    pub id: i64,
    pub name: String,
    pub revision: Revision,
    /// When this revision was uploaded.
    pub at: Millis,
}

/// Why an object is left as it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LeftBecause {
    /// A later upload changed the same thing.
    EditedSince,
    /// It would be deleted, but something that stays needs it.
    StillUsed,
    /// Something it was made of is gone.
    PartsMissing,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Left {
    pub kind: Kind,
    pub id: i64,
    /// Those it had last: a deleted object has none any more.
    pub tags: Tags,
    pub because: LeftBecause,
    /// Who changed it last, and when.
    pub by: String,
    pub at: Millis,
}

/// What going back takes. Made in a snapshot to be shown, then again in the edit that applies it.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Undo {
    /// An upload that no reference can make fail.
    pub changes: Vec<Change>,
    /// Among `changes`: objects that will be deleted, get back an earlier content, or come back.
    pub deleted: usize,
    pub modified: usize,
    pub revived: usize,
    pub left: Vec<Left>,
}

type Key = (Kind, i64);
/// None: deleted.
type Content = Option<(Tags, Data)>;

fn content(object: Option<Object>) -> Content {
    object.filter(|object| object.visible).map(|object| (object.tags, object.data))
}

/// The order of tags means nothing.
fn is_same(a: &Content, b: &Content) -> bool {
    let sorted = |tags: &Tags| tags.iter().cloned().collect::<BTreeSet<_>>();
    match (a, b) {
        (Some(a), Some(b)) => a.1 == b.1 && sorted(&a.0) == sorted(&b.0),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// `now` with what went from `before` to `after` put back; None if something else has changed the same thing since.
fn without_change(before: &Content, after: &Content, now: &Content) -> Option<Content> {
    let (Some(before), Some(after), Some(now)) = (before, after, now) else { return None };
    let data = if before.1 == after.1 {
        &now.1
    } else if now.1 == after.1 {
        &before.1
    } else {
        return None;
    };
    let value = |tags: &Tags, key: &str| tags.iter().find(|tag| tag.0 == key).map(|tag| tag.1.clone());
    let mut tags = now.0.clone();
    for key in before.0.iter().chain(&after.0).map(|tag| tag.0.as_str()).collect::<BTreeSet<_>>() {
        let old = value(&before.0, key);
        if old == value(&after.0, key) {
            continue;
        }
        if value(&now.0, key) != value(&after.0, key) {
            return None;
        }
        match (tags.iter().position(|tag| tag.0 == key), old) {
            (Some(at), Some(old)) => tags[at].1 = old,
            (Some(at), None) => drop(tags.remove(at)),
            (None, old) => tags.extend(old.map(|old| (key.to_string(), old))),
        }
    }
    Some(Some((tags, data.clone())))
}

fn parts(data: &Data) -> Vec<Key> {
    match data {
        Data::Node { .. } => Vec::new(),
        Data::Way(nodes) => nodes.iter().map(|&node| (Kind::Node, node)).collect(),
        Data::Relation(members) => members.iter().map(|member| (member.kind, member.id)).collect(),
    }
}

struct Goal {
    /// The version it has now.
    version: u32,
    is_visible: bool,
    content: Content,
}

impl Db {
    /// How to undo a changeset. An object edited since keeps what the later uploads made of it: only what this changeset
    /// changed and nobody touched again is put back, or nothing at all. `overwrite`: it goes back too, later edits included.
    /// Empty for an import: it made the world. `go_on`: called for each object, fails when nobody wants this any more.
    pub fn undo_of(&self, changeset: i64, overwrite: bool, go_on: &dyn Fn() -> Result<()>) -> Result<Undo> {
        let mut made: BTreeMap<Key, Vec<u32>> = BTreeMap::new();
        for (kind, id, version) in self.changes_of(changeset)? {
            made.entry((kind, id)).or_default().push(version);
        }
        let (mut goals, mut left) = (BTreeMap::new(), Vec::new());
        for ((kind, id), versions) in made {
            go_on()?;
            let (first, last) = (versions[0], versions[versions.len() - 1]);
            let now = self.existing(kind, id)?;
            let (version, is_visible) = (now.version, now.visible);
            let before = content(if first > 1 { self.version(kind, id, first - 1)? } else { None });
            let now = content(Some(now));
            if is_same(&before, &now) {
                continue;
            }
            // nobody else wrote a version between two of this changeset
            let is_alone = (last - first) as usize + 1 == versions.len();
            let after = content(self.version(kind, id, last)?);
            let content = if overwrite || is_alone && is_same(&after, &now) {
                Some(before)
            } else if is_alone {
                without_change(&before, &after, &now)
            } else {
                None
            };
            match content {
                Some(content) if is_same(&content, &now) => {}
                Some(content) => drop(goals.insert((kind, id), Goal { version, is_visible, content })),
                None => left.push(((kind, id), LeftBecause::EditedSince)),
            }
        }
        self.settled(goals, left, go_on)
    }

    /// How to make the world what it was once this upload was in; the first one at the earliest. `go_on`: see `undo_of`.
    pub fn way_back_to(&self, revision: Revision, go_on: &dyn Fn() -> Result<()>) -> Result<Undo> {
        let revision = revision.max(1);
        let touched = self.rows("SELECT DISTINCT kind, id FROM change WHERE revision>?", [revision], |row| Ok((Kind::from_code(row.get(0)?), row.get::<_, i64>(1)?)))?;
        let mut goals = BTreeMap::new();
        for (kind, id) in touched {
            go_on()?;
            let now = self.existing(kind, id)?;
            let (version, is_visible) = (now.version, now.visible);
            let then = content(self.object_at(kind, id, revision)?);
            if !is_same(&then, &content(Some(now))) {
                goals.insert((kind, id), Goal { version, is_visible, content: then });
            }
        }
        self.settled(goals, Vec::new(), go_on)
    }

    fn existing(&self, kind: Kind, id: i64) -> Result<Object> {
        self.object(kind, id)?.ok_or_else(|| Error::Damaged(format!("no {} {id}", kind.name())))
    }

    /// Takes out of the goals those that would break a reference, then those that this one breaks, until none does.
    fn settled(&self, mut goals: BTreeMap<Key, Goal>, mut left: Vec<(Key, LeftBecause)>, go_on: &dyn Fn() -> Result<()>) -> Result<Undo> {
        loop {
            let mut broken = Vec::new();
            for (&(kind, id), goal) in &goals {
                go_on()?;
                match &goal.content {
                    Some((_, data)) => {
                        for part in parts(data) {
                            let will_be_there = match goals.get(&part) {
                                Some(goal) => goal.content.is_some(),
                                None => self.is_visible(part)?,
                            };
                            if !will_be_there {
                                broken.push(((kind, id), LeftBecause::PartsMissing));
                                break;
                            }
                        }
                    }
                    None => {
                        let ways = if kind == Kind::Node { self.ways_of(id)? } else { Vec::new() };
                        let users = ways.into_iter().map(|way| (Kind::Way, way)).chain(self.relations_of(kind, id)?.into_iter().map(|relation| (Kind::Relation, relation)));
                        let stays_in = |user: Key| match goals.get(&user) {
                            Some(goal) => goal.content.as_ref().is_some_and(|(_, data)| parts(data).contains(&(kind, id))),
                            None => true,
                        };
                        if users.into_iter().any(stays_in) {
                            broken.push(((kind, id), LeftBecause::StillUsed));
                        }
                    }
                }
            }
            if broken.is_empty() {
                break;
            }
            broken.iter().for_each(|(key, _)| drop(goals.remove(key)));
            left.extend(broken);
        }

        let mut undo = Undo::default();
        // what comes back first: all of them are judged together, whatever their order. Then what nothing uses any more
        let mut deletions = Vec::new();
        for ((kind, id), Goal { version, is_visible, content }) in goals {
            match content {
                Some((tags, data)) => {
                    *if is_visible { &mut undo.modified } else { &mut undo.revived } += 1;
                    undo.changes.push(Change { action: Action::Modify, id, version, tags, data });
                }
                None => {
                    let data = match kind {
                        Kind::Node => Data::Node { lat: 0, lon: 0 },
                        Kind::Way => Data::Way(Vec::new()),
                        Kind::Relation => Data::Relation(Vec::new()),
                    };
                    deletions.push(Change { action: Action::Delete { if_unused: false }, id, version, tags: Tags::new(), data });
                }
            }
        }
        undo.deleted = deletions.len();
        // the relations first, the nodes last
        undo.changes.extend(deletions.into_iter().rev());
        for ((kind, id), because) in left {
            go_on()?;
            let now = self.existing(kind, id)?;
            let info = self.revision_info(now.revision)?;
            let tags = if now.visible { now.tags } else { self.version(kind, id, now.version - 1)?.map(|before| before.tags).unwrap_or_default() };
            undo.left.push(Left { kind, id, tags, because, by: info.user_name, at: info.at });
        }
        Ok(undo)
    }

    fn is_visible(&self, (kind, id): Key) -> Result<bool> {
        Ok(self.first(&format!("SELECT visible FROM {} WHERE id=?", kind.name()), [id], |row| Ok(row.get(0)?))?.unwrap_or(false))
    }

    /// The oldest moment first.
    pub fn restore_points(&self) -> Result<Vec<RestorePoint>> {
        self.rows("SELECT p.id, p.name, p.revision, r.at FROM restore_point p JOIN revision r ON r.id = p.revision ORDER BY p.revision, p.id", [], |row| {
            Ok(RestorePoint { id: row.get(0)?, name: row.get(1)?, revision: row.get(2)?, at: row.get(3)? })
        })
    }
}

impl Edit<'_> {
    /// Uploads it in a changeset of its own, closed at once.
    pub fn apply_undo(&mut self, user: i64, undo: &Undo, comment: &str) -> Result<i64> {
        let changeset = self.open_changeset(user, &vec![("comment".into(), comment.into()), ("created_by".into(), "landleft".into())])?;
        self.upload(changeset, &undo.changes).map_err(|refusal| match refusal {
            Refusal::Store(e) => e,
            // it was prepared so that nothing can be refused
            refusal => Error::Damaged(format!("{refusal:?}")),
        })?;
        self.close_changeset(changeset, now())?;
        Ok(changeset)
    }

    pub fn add_restore_point(&mut self, name: &str, revision: Revision) -> Result<()> {
        self.0.execute("INSERT INTO restore_point(name, revision, created) VALUES(?, ?, ?)", (name, revision, now()))?;
        Ok(())
    }

    /// The world does not change: only the name is forgotten.
    pub fn remove_restore_point(&mut self, id: i64) -> Result<()> {
        self.0.execute("DELETE FROM restore_point WHERE id=?", [id])?;
        Ok(())
    }
}
