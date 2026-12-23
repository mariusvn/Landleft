//! Reading: everything here works in a `Snapshot` and, to see its own changes, in an `Edit`.

use crate::types::*;
use crate::world::{Base, Settings};
use crate::{blob, square, Error, Result};
use rusqlite::{Connection, OptionalExtension, Row};
use std::collections::{BTreeMap, BTreeSet};

/// A connection to the world file, inside a transaction.
pub struct Db(pub(crate) Connection);

/// Visible objects of the world.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Counts {
    pub nodes: u64,
    pub ways: u64,
    pub relations: u64,
}

/// Who uploaded a revision, and when.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RevisionInfo {
    pub at: Millis,
    pub changeset: i64,
    pub user: i64,
    pub user_name: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Changeset {
    pub id: i64,
    pub user: i64,
    pub user_name: String,
    pub opened: Millis,
    pub closed: Option<Millis>,
    /// Its last upload, or its opening.
    pub last_change: Millis,
    pub tags: Tags,
    pub created: u32,
    pub modified: u32,
    pub deleted: u32,
    /// Where its changes are; None while it has none.
    pub area: Option<Area>,
}

/// Every condition given must hold.
#[derive(Clone, Default, Debug)]
pub struct ChangesetFilter {
    pub ids: Vec<i64>,
    pub user: Option<i64>,
    pub open: Option<bool>,
    /// Still open at this moment, or since.
    pub closed_after: Option<Millis>,
    pub opened_before: Option<Millis>,
    /// Touching this area.
    pub area: Option<Area>,
    /// With a number below this one: the next page.
    pub before: Option<i64>,
}

/// The answer to an editor's download, each list sorted by number.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct MapData {
    pub nodes: Vec<Object>,
    pub ways: Vec<Object>,
    pub relations: Vec<Object>,
}

/// The value a tag is counted under. Values that name a kind of thing are written in small letters
/// (`highway=residential`); the others (names, numbers, addresses) only count for their key, under "".
pub fn counted_value(value: &str) -> &str {
    let is_word = value.len() <= 60 && value.starts_with(|c: char| c.is_ascii_lowercase()) && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_:;.-".contains(&b));
    if is_word { value } else { "" }
}

/// Columns of a current object: id, version, revision, visible, tags, then its data.
pub(crate) const COLUMNS: [&str; 3] =
    ["id, version, revision, visible, tags, lat, lon FROM node", "id, version, revision, visible, tags, nodes FROM way", "id, version, revision, visible, tags, members FROM relation"];

pub(crate) fn current_object(kind: Kind, row: &Row) -> Result<Object> {
    let data = match kind {
        Kind::Node => Data::Node { lat: row.get(5)?, lon: row.get(6)? },
        Kind::Way => Data::Way(blob::to_ids(row.get_ref(5)?.as_blob().map_err(rusqlite::Error::from)?)?),
        Kind::Relation => Data::Relation(blob::to_members(row.get_ref(5)?.as_blob().map_err(rusqlite::Error::from)?)?),
    };
    let tags = blob::to_tags(row.get_ref(4)?.as_blob_or_null().map_err(rusqlite::Error::from)?)?;
    Ok(Object { id: row.get(0)?, version: row.get(1)?, revision: row.get(2)?, visible: row.get(3)?, tags, data })
}

/// The data of `old_version`: a node's place is written as two numbers in a row.
pub(crate) fn data_to_blob(data: &Data) -> Vec<u8> {
    match data {
        Data::Node { lat, lon } => blob::from_ids(&[*lat as i64, *lon as i64]),
        Data::Way(nodes) => blob::from_ids(nodes),
        Data::Relation(members) => blob::from_members(members),
    }
}

fn data_from_blob(kind: Kind, data: &[u8]) -> Result<Data> {
    Ok(match kind {
        Kind::Node => match blob::to_ids(data)?[..] {
            [lat, lon] => Data::Node { lat: lat as i32, lon: lon as i32 },
            _ => return Err(Error::Damaged("place of an old node".into())),
        },
        Kind::Way => Data::Way(blob::to_ids(data)?),
        Kind::Relation => Data::Relation(blob::to_members(data)?),
    })
}

pub(crate) const OLD_COLUMNS: &str = "id, version, revision, visible, tags, data FROM old_version";

pub(crate) fn old_object(kind: Kind, row: &Row) -> Result<Object> {
    let tags = blob::to_tags(row.get_ref(4)?.as_blob_or_null().map_err(rusqlite::Error::from)?)?;
    let data = data_from_blob(kind, row.get_ref(5)?.as_blob().map_err(rusqlite::Error::from)?)?;
    Ok(Object { id: row.get(0)?, version: row.get(1)?, revision: row.get(2)?, visible: row.get(3)?, tags, data })
}

fn changeset(row: &Row) -> Result<Changeset> {
    let area = match (row.get(9)?, row.get(10)?, row.get(11)?, row.get(12)?) {
        (Some(min_lat), Some(min_lon), Some(max_lat), Some(max_lon)) => Some(Area { min_lat, min_lon, max_lat, max_lon }),
        _ => None,
    };
    let tags = blob::to_tags(Some(row.get_ref(5)?.as_blob().map_err(rusqlite::Error::from)?))?;
    Ok(Changeset {
        id: row.get(0)?,
        user: row.get(1)?,
        user_name: row.get(2)?,
        opened: row.get(3)?,
        closed: row.get(4)?,
        tags,
        created: row.get(6)?,
        modified: row.get(7)?,
        deleted: row.get(8)?,
        area,
        last_change: row.get(13)?,
    })
}

const CHANGESETS: &str = "SELECT c.id, c.user, u.name, c.opened, c.closed, c.tags, c.created, c.modified, c.deleted, c.min_lat, c.min_lon, c.max_lat, c.max_lon,
    max(c.opened, coalesce((SELECT max(at) FROM revision WHERE changeset = c.id), 0))
    FROM changeset c JOIN user u ON u.id = c.user";

impl Db {
    /// The rows of a query, each made into something.
    pub(crate) fn rows<T>(&self, sql: &str, parameters: impl rusqlite::Params, mut read: impl FnMut(&Row) -> Result<T>) -> Result<Vec<T>> {
        let mut statement = self.0.prepare_cached(sql)?;
        let mut rows = statement.query(parameters)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(read(row)?);
        }
        Ok(out)
    }

    pub(crate) fn first<T>(&self, sql: &str, parameters: impl rusqlite::Params, read: impl FnOnce(&Row) -> Result<T>) -> Result<Option<T>> {
        let mut statement = self.0.prepare_cached(sql)?;
        let mut rows = statement.query(parameters)?;
        rows.next()?.map(read).transpose()
    }

    pub(crate) fn setting<T: rusqlite::types::FromSql>(&self, name: &str) -> Result<T> {
        self.first("SELECT value FROM setting WHERE name=?", [name], |row| Ok(row.get(0)?))?.ok_or_else(|| Error::Damaged(format!("no setting {name}")))
    }

    /// None: never chosen, or in a world made before it existed.
    fn chosen<T: rusqlite::types::FromSql>(&self, name: &str) -> Result<Option<T>> {
        Ok(self.first("SELECT value FROM setting WHERE name=?", [name], |row| Ok(row.get::<_, Option<T>>(0)?))?.flatten())
    }

    pub fn settings(&self) -> Result<Settings> {
        let base: String = self.setting("base")?;
        let first_view: Option<String> = self.chosen("first_view")?;
        Ok(Settings {
            name: self.setting("name")?,
            base: if base == Base::Land.code() { Base::Land } else { Base::Ocean },
            credit: self.chosen("credit")?.unwrap_or_default(),
            licence: self.chosen("licence")?.unwrap_or_default(),
            first_view: first_view.and_then(|view| view.split('/').map(|number| number.parse().ok()).collect::<Option<Vec<f64>>>()?.try_into().ok()),
            largest_area: self.chosen("largest_area")?,
            most_nodes: self.chosen("most_nodes")?,
        })
    }

    /// What must be shown with the map: the credit and licence of the settings; without them, for a world filled from a file,
    /// OpenStreetMap's, where such files most often come from. Empty for a world of one's own.
    pub fn credit(&self) -> Result<String> {
        let settings = self.settings()?;
        let said: Vec<&str> = [settings.credit.trim(), settings.licence.trim()].into_iter().filter(|text| !text.is_empty()).collect();
        if !said.is_empty() {
            return Ok(said.join(" · "));
        }
        // only an empty world can be filled from a file: that was its first upload
        let first = self.first("SELECT changeset FROM revision WHERE id=1", [], |row| Ok(row.get::<_, i64>(0)?))?;
        let first = first.map(|id| self.changeset(id)).transpose()?.flatten();
        let is_imported = first.is_some_and(|changeset| changeset.tags.iter().any(|(key, value)| key == "comment" && value.starts_with("Import of ")));
        // its licence asks for these words, in English
        Ok(if is_imported { "© OpenStreetMap contributors".into() } else { String::new() })
    }

    /// Kept up to date by each upload: costs nothing to read.
    pub fn counts(&self) -> Result<Counts> {
        let count = |name| self.setting::<i64>(name).map(|count| count as u64);
        Ok(Counts { nodes: count("nodes")?, ways: count("ways")?, relations: count("relations")? })
    }

    // ---------------- revisions ----------------

    /// The last upload; 0 in a new world.
    pub fn current_revision(&self) -> Result<Revision> {
        Ok(self.first("SELECT max(id) FROM revision", [], |row| Ok(row.get::<_, Option<i64>>(0)?))?.flatten().unwrap_or(0))
    }

    /// The last upload made at this moment or before.
    pub fn revision_at(&self, at: Millis) -> Result<Revision> {
        Ok(self.first("SELECT id FROM revision WHERE at<=? ORDER BY at DESC, id DESC LIMIT 1", [at], |row| Ok(row.get(0)?))?.unwrap_or(0))
    }

    /// All the uploads, the oldest first, with their time, which never goes back.
    pub fn revisions(&self) -> Result<Vec<(Revision, Millis)>> {
        self.rows("SELECT id, at FROM revision ORDER BY id", [], |row| Ok((row.get(0)?, row.get(1)?)))
    }

    /// Those after this one, which costs little when it is the last one known.
    pub fn revisions_after(&self, revision: Revision) -> Result<Vec<(Revision, Millis)>> {
        self.rows("SELECT id, at FROM revision WHERE id>? ORDER BY id", [revision], |row| Ok((row.get(0)?, row.get(1)?)))
    }

    pub fn revision_info(&self, revision: Revision) -> Result<RevisionInfo> {
        self.first(
            "SELECT r.at, r.changeset, c.user, u.name FROM revision r JOIN changeset c ON c.id = r.changeset JOIN user u ON u.id = c.user WHERE r.id=?",
            [revision],
            |row| Ok(RevisionInfo { at: row.get(0)?, changeset: row.get(1)?, user: row.get(2)?, user_name: row.get(3)? }),
        )?
        .ok_or_else(|| Error::Damaged(format!("no revision {revision}")))
    }

    // ---------------- objects ----------------

    /// Its last version, which may be a deletion; None if this number was never used.
    pub fn object(&self, kind: Kind, id: i64) -> Result<Option<Object>> {
        self.first(&format!("SELECT {} WHERE id=?", COLUMNS[kind as usize]), [id], |row| current_object(kind, row))
    }

    pub fn version(&self, kind: Kind, id: i64, version: u32) -> Result<Option<Object>> {
        match self.object(kind, id)? {
            Some(object) if object.version == version => Ok(Some(object)),
            _ => self.first(&format!("SELECT {OLD_COLUMNS} WHERE kind=? AND id=? AND version=?"), (kind as i64, id, version), |row| old_object(kind, row)),
        }
    }

    /// Every version known here, oldest first; empty if this number was never used. An imported object starts at the
    /// version it had in its file.
    pub fn history(&self, kind: Kind, id: i64) -> Result<Vec<Object>> {
        let mut versions = self.rows(&format!("SELECT {OLD_COLUMNS} WHERE kind=? AND id=? ORDER BY version"), (kind as i64, id), |row| old_object(kind, row))?;
        versions.extend(self.object(kind, id)?);
        Ok(versions)
    }

    /// The object as it was once this upload was in, which may be deleted; None if it did not exist yet.
    pub fn object_at(&self, kind: Kind, id: i64, revision: Revision) -> Result<Option<Object>> {
        match self.object(kind, id)? {
            Some(object) if object.revision <= revision => Ok(Some(object)),
            _ => self.first(&format!("SELECT {OLD_COLUMNS} WHERE kind=? AND id=? AND revision<=?3 AND until>?3"), (kind as i64, id, revision), |row| old_object(kind, row)),
        }
    }

    /// Visible ways that go through a node.
    pub fn ways_of(&self, node: i64) -> Result<Vec<i64>> {
        self.rows("SELECT way FROM way_node WHERE node=?", [node], |row| Ok(row.get(0)?))
    }

    /// Visible relations that have this object as a member.
    pub fn relations_of(&self, kind: Kind, id: i64) -> Result<Vec<i64>> {
        self.rows("SELECT relation FROM relation_member WHERE kind=? AND member=?", (kind as i64, id), |row| Ok(row.get(0)?))
    }

    /// Visible nodes of an area; an error past `max_nodes`.
    pub fn nodes_in(&self, area: Area, max_nodes: usize) -> Result<Vec<Object>> {
        let mut nodes = Vec::new();
        let mut statement = self.0.prepare_cached(&format!("SELECT {} WHERE visible AND square BETWEEN ? AND ? AND lat BETWEEN ? AND ? AND lon BETWEEN ? AND ?", COLUMNS[0]))?;
        for (first, last) in square::runs(area) {
            let mut rows = statement.query((first, last, area.min_lat, area.max_lat, area.min_lon, area.max_lon))?;
            while let Some(row) = rows.next()? {
                if nodes.len() == max_nodes {
                    return Err(Error::TooManyNodes(max_nodes));
                }
                nodes.push(current_object(Kind::Node, row)?);
            }
        }
        Ok(nodes)
    }

    /// What an editor downloads for an area: its nodes, the ways that use them with all their nodes, the relations that
    /// have any of these as members, and the relations that have those relations.
    pub fn map(&self, area: Area, max_nodes: usize) -> Result<MapData> {
        let mut nodes: BTreeMap<i64, Object> = self.nodes_in(area, max_nodes)?.into_iter().map(|node| (node.id, node)).collect();
        let mut way_ids = BTreeSet::new();
        for &node in nodes.keys() {
            way_ids.extend(self.ways_of(node)?);
        }
        let ways = self.visible(Kind::Way, way_ids.iter().copied())?;
        for way in &ways {
            let Data::Way(refs) = &way.data else { continue };
            for &node in refs {
                if let std::collections::btree_map::Entry::Vacant(place) = nodes.entry(node) {
                    place.insert(self.object(Kind::Node, node)?.ok_or_else(|| Error::Damaged(format!("way {} without its node {node}", way.id)))?);
                }
            }
        }
        let mut relation_ids = BTreeSet::new();
        for &node in nodes.keys() {
            relation_ids.extend(self.relations_of(Kind::Node, node)?);
        }
        for &way in &way_ids {
            relation_ids.extend(self.relations_of(Kind::Way, way)?);
        }
        for relation in relation_ids.clone() {
            relation_ids.extend(self.relations_of(Kind::Relation, relation)?);
        }
        Ok(MapData { nodes: nodes.into_values().collect(), ways, relations: self.visible(Kind::Relation, relation_ids.into_iter())? })
    }

    fn visible(&self, kind: Kind, ids: impl Iterator<Item = i64>) -> Result<Vec<Object>> {
        let mut objects = Vec::new();
        for id in ids {
            objects.extend(self.object(kind, id)?.filter(|object| object.visible));
        }
        Ok(objects)
    }

    // ---------------- changesets ----------------

    pub fn changeset(&self, id: i64) -> Result<Option<Changeset>> {
        self.first(&format!("{CHANGESETS} WHERE c.id=?"), [id], changeset)
    }

    /// Newest first.
    pub fn changesets(&self, filter: &ChangesetFilter, limit: usize) -> Result<Vec<Changeset>> {
        let mut conditions = vec!["1".to_string()];
        if !filter.ids.is_empty() {
            let ids: Vec<String> = filter.ids.iter().map(i64::to_string).collect();
            conditions.push(format!("c.id IN ({})", ids.join(",")));
        }
        conditions.extend(filter.user.map(|user| format!("c.user={user}")));
        conditions.extend(filter.open.map(|open| format!("c.closed IS {}NULL", if open { "" } else { "NOT " })));
        conditions.extend(filter.closed_after.map(|at| format!("(c.closed IS NULL OR c.closed>={at})")));
        conditions.extend(filter.opened_before.map(|at| format!("c.opened<={at}")));
        conditions.extend(filter.before.map(|before| format!("c.id<{before}")));
        conditions.extend(filter.area.map(|area| format!("c.max_lat>={} AND c.min_lat<={} AND c.max_lon>={} AND c.min_lon<={}", area.min_lat, area.max_lat, area.min_lon, area.max_lon)));
        // only numbers were put in the text
        self.rows(&format!("{CHANGESETS} WHERE {} ORDER BY c.id DESC LIMIT {limit}", conditions.join(" AND ")), [], changeset)
    }

    /// The oldest first, after this many of them: new ones do not change the rank of the others.
    pub fn changesets_from(&self, first: u32, count: u32) -> Result<Vec<Changeset>> {
        self.rows(&format!("{CHANGESETS} ORDER BY c.id LIMIT ? OFFSET ?"), (count, first), changeset)
    }

    /// Those that uploads after this one belong to, each with its rank: how many are older.
    pub fn changesets_changed_after(&self, revision: Revision) -> Result<Vec<(u32, Changeset)>> {
        let ids = self.rows("SELECT DISTINCT changeset FROM revision WHERE id>? ORDER BY changeset", [revision], |row| Ok(row.get::<_, i64>(0)?))?;
        let mut changed = Vec::with_capacity(ids.len());
        for id in ids {
            let rank = self.first("SELECT count(*) FROM changeset WHERE id<?", [id], |row| Ok(row.get(0)?))?.unwrap_or(0);
            changed.extend(self.changeset(id)?.map(|changeset| (rank, changeset)));
        }
        Ok(changed)
    }

    pub fn all_changesets_count(&self) -> Result<u32> {
        Ok(self.first("SELECT count(*) FROM changeset", [], |row| Ok(row.get(0)?))?.unwrap_or(0))
    }

    /// Around everything that was ever changed.
    pub fn changed_area(&self) -> Result<Option<Area>> {
        let area = self.first("SELECT min(min_lat), min(min_lon), max(max_lat), max(max_lon) FROM changeset", [], |row| {
            Ok(match (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?) {
                (Some(min_lat), Some(min_lon), Some(max_lat), Some(max_lon)) => Some(Area { min_lat, min_lon, max_lat, max_lon }),
                _ => None,
            })
        })?;
        Ok(area.flatten())
    }

    pub fn changeset_count(&self, user: i64) -> Result<u64> {
        Ok(self.first("SELECT count(*) FROM changeset WHERE user=?", [user], |row| Ok(row.get::<_, i64>(0)?))?.unwrap_or(0) as u64)
    }

    /// The versions a changeset made, in the order of its uploads. Empty for an import: it made the whole world.
    pub fn changes_of(&self, changeset: i64) -> Result<Vec<(Kind, i64, u32)>> {
        self.rows(
            "SELECT v.kind, v.id, v.version FROM revision r JOIN change v ON v.revision = r.id WHERE r.changeset=? ORDER BY r.id, v.kind, v.id, v.version",
            [changeset],
            |row| Ok((Kind::from_code(row.get(0)?), row.get(1)?, row.get(2)?)),
        )
    }

    /// The versions one upload made. Empty for an import.
    pub fn changes_in(&self, revision: Revision) -> Result<Vec<(Kind, i64, u32)>> {
        self.rows("SELECT kind, id, version FROM change WHERE revision=? ORDER BY kind, id, version", [revision], |row| Ok((Kind::from_code(row.get(0)?), row.get(1)?, row.get(2)?)))
    }

    // ---------------- tags ----------------

    /// How many visible objects have this key.
    pub fn key_uses(&self, key: &str) -> Result<u64> {
        self.tag_uses(key, "")
    }

    /// How many visible objects have this tag; 0 for a value that `counted_value` does not count.
    pub fn tag_uses(&self, key: &str, value: &str) -> Result<u64> {
        let uses = self.0.prepare_cached("SELECT uses FROM tag_use WHERE key=? AND value=?")?.query_row((key, value), |row| row.get::<_, i64>(0)).optional()?;
        Ok(uses.unwrap_or(0) as u64)
    }

    /// The values counted for a key, most used first.
    pub fn values_of(&self, key: &str) -> Result<Vec<(String, u64)>> {
        self.rows("SELECT value, uses FROM tag_use WHERE key=? AND value<>'' ORDER BY uses DESC, value", [key], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))
    }
}
