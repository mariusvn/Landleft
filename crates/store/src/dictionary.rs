//! The world's own tags: how they are called, what they look like, and which ones are still unknown.

use crate::edit::Edit;
use crate::osm_tags::{is_known, known_fields, names_things};
use crate::query::{counted_value, Db};
use crate::search::{TaggedObjects, MOST_TAGS};
use crate::shape::meaning::Meanings;
use crate::shape::Geometry;
use crate::types::*;
use crate::upload::{Action, Change, Refusal};
use crate::{blob, Error, Result};
use std::collections::HashSet;

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`.
/// `names`: language and name; `fields`: key and kind; both packed like tags. `dictionary_draft`: the same, see `Db::dictionary_draft`.
pub(crate) const TABLES: &str = "
CREATE TABLE IF NOT EXISTS dictionary(
    key TEXT NOT NULL, value TEXT NOT NULL, names BLOB, geometry INTEGER NOT NULL, fields BLOB, similar_key TEXT, similar_value TEXT,
    first_zoom INTEGER, description TEXT NOT NULL, hidden INTEGER NOT NULL, PRIMARY KEY(key, value)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS dictionary_draft(
    key TEXT NOT NULL, value TEXT NOT NULL, names BLOB, geometry INTEGER NOT NULL, fields BLOB, similar_key TEXT, similar_value TEXT,
    first_zoom INTEGER, description TEXT NOT NULL, hidden INTEGER NOT NULL, PRIMARY KEY(key, value)) WITHOUT ROWID;
";

/// What an entry of the dictionary asks to fill in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldKind<'a> {
    Text,
    Number,
    Metres,
    YesNo,
    /// Values separated by ";"; another one can be typed.
    Choice(&'a str),
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Field {
    pub key: String,
    /// "" for a text, "number", "metres", "yes/no", or its usual values separated by ";".
    pub kind: String,
}

impl Field {
    pub fn kind(&self) -> FieldKind<'_> {
        match self.kind.as_str() {
            "" => FieldKind::Text,
            "number" => FieldKind::Number,
            "metres" => FieldKind::Metres,
            "yes/no" => FieldKind::YesNo,
            values => FieldKind::Choice(values.trim_matches(';')),
        }
    }
}

/// A tag invented for this world, or one of OpenStreetMap's that it sees differently.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DictionaryEntry {
    pub tag: Tag,
    /// By code of language ("en", "fr").
    pub names: Vec<(String, String)>,
    /// A closed way is an area only if this says so, or `area=yes`.
    pub geometry: Geometry,
    pub fields: Vec<Field>,
    /// Drawn like this one by the styles that do not know it.
    pub similar_to: Option<Tag>,
    /// None: that of the similar tag, or the usual one.
    pub first_zoom: Option<u8>,
    pub description: String,
    /// Not offered to editors.
    pub is_hidden: bool,
}

impl DictionaryEntry {
    pub fn new(tag: Tag, geometry: Geometry) -> DictionaryEntry {
        DictionaryEntry { tag, names: Vec::new(), geometry, fields: Vec::new(), similar_to: None, first_zoom: None, description: String::new(), is_hidden: false }
    }

    /// In this language, else in another one, else the value of its tag.
    pub fn name(&self, language: &str) -> String {
        let written = |name: &&(String, String)| !name.1.is_empty();
        let name = self.names.iter().filter(written).find(|name| name.0 == language).or_else(|| self.names.iter().find(written));
        name.map_or_else(|| self.tag.1.replace('_', " "), |name| name.1.clone())
    }
}

/// Tags an invented one may be similar to one after the other.
const LONGEST_CHAIN: usize = 10;

/// The tag an entry is similar to, the one this one is similar to, and so on, each with its own entry if it has one.
pub fn models<'e>(entry: &'e DictionaryEntry, entries: &'e [DictionaryEntry]) -> Vec<(&'e Tag, Option<&'e DictionaryEntry>)> {
    let mut models: Vec<(&Tag, Option<&DictionaryEntry>)> = Vec::new();
    let mut next = entry.similar_to.as_ref();
    while let Some(tag) = next.filter(|tag| **tag != entry.tag && models.len() < LONGEST_CHAIN) {
        let own = entries.iter().find(|entry| entry.tag == *tag);
        models.push((tag, own));
        next = own.and_then(|own| own.similar_to.as_ref());
    }
    models
}

/// What an entry asks to fill in, then what the tags it is similar to ask, each key once.
pub fn all_fields(entry: &DictionaryEntry, entries: &[DictionaryEntry]) -> Vec<Field> {
    let models = models(entry, entries);
    let last = models.last().map_or(&entry.tag, |model| model.0);
    let usual = known_fields(&last.0).iter().map(|(key, kind)| Field { key: key.to_string(), kind: kind.to_string() });
    let mut fields: Vec<Field> = Vec::new();
    for field in entry.fields.iter().chain(models.iter().filter_map(|model| model.1).flat_map(|model| &model.fields)).cloned().chain(usual) {
        // one that is still being written has no key
        if !field.key.is_empty() && !fields.iter().any(|known| known.key == field.key) {
            fields.push(field);
        }
    }
    fields
}

/// Objects whose shapes are prepared, or that are uploaded, at once.
const BATCH: usize = 10_000;

impl Db {
    /// By tag.
    pub fn dictionary(&self) -> Result<Vec<DictionaryEntry>> {
        self.entries_in("dictionary")
    }

    /// The dictionary as it is being written, by tag: nothing follows it until `Edit::set_dictionary`. None: it is the dictionary.
    pub fn dictionary_draft(&self) -> Result<Option<Vec<DictionaryEntry>>> {
        if self.first("SELECT 1 FROM setting WHERE name='dictionary_draft'", [], |_| Ok(()))?.is_none() {
            return Ok(None);
        }
        self.entries_in("dictionary_draft").map(Some)
    }

    fn entries_in(&self, table: &str) -> Result<Vec<DictionaryEntry>> {
        self.rows(&format!("SELECT key, value, names, geometry, fields, similar_key, similar_value, first_zoom, description, hidden FROM {table} ORDER BY key, value"), [], |row| {
            let packed = |column: usize| blob::to_tags(row.get_ref(column)?.as_blob_or_null().map_err(rusqlite::Error::from)?);
            let similar: (Option<String>, Option<String>) = (row.get(5)?, row.get(6)?);
            Ok(DictionaryEntry {
                tag: (row.get(0)?, row.get(1)?),
                names: packed(2)?,
                geometry: *[Geometry::Point, Geometry::Line, Geometry::Area].get(row.get::<_, u8>(3)? as usize).ok_or_else(|| Error::Damaged("geometry in the dictionary".into()))?,
                fields: packed(4)?.into_iter().map(|(key, kind)| Field { key, kind }).collect(),
                similar_to: similar.0.zip(similar.1),
                first_zoom: row.get(7)?,
                description: row.get(8)?,
                is_hidden: row.get(9)?,
            })
        })
    }

    /// The tags that would not mean the same for the map with this dictionary, for `World::find_tagged`.
    pub fn tags_changed_by(&self, entries: &[DictionaryEntry]) -> Result<Vec<Tag>> {
        Ok(self.meanings()?.differences(&Meanings::of(entries)))
    }

    pub(crate) fn meanings(&self) -> Result<Meanings> {
        Ok(Meanings::of(&self.dictionary()?))
    }

    /// Tags of the objects that neither OpenStreetMap nor the dictionary has, the most used first, and those of keys unknown to
    /// this program last: they may only describe a thing. Reads all the different tags: not for the window's thread.
    pub fn unknown_tags(&self) -> Result<Vec<(Tag, u64)>> {
        let own: HashSet<Tag> = self.dictionary()?.into_iter().map(|entry| entry.tag).collect();
        let used = self.rows("SELECT key, value, uses FROM tag_use WHERE value<>'' ORDER BY uses DESC, key, value", [], |row| Ok(((row.get(0)?, row.get(1)?), row.get::<_, i64>(2)? as u64)))?;
        let mut unknown: Vec<(Tag, u64)> = used.into_iter().filter(|(tag, _): &(Tag, u64)| !is_known(&tag.0, &tag.1) && !own.contains(tag)).collect();
        unknown.sort_by_key(|unknown| !names_things(&unknown.0.0));
        Ok(unknown)
    }
}

impl Edit<'_> {
    fn write_entries(&self, table: &str, entries: &[DictionaryEntry]) -> Result<()> {
        self.0.execute(&format!("DELETE FROM {table}"), [])?;
        let mut add = self.0.prepare(&format!("INSERT OR REPLACE INTO {table} VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"))?;
        for entry in entries {
            let fields: Tags = entry.fields.iter().map(|field| (field.key.clone(), field.kind.clone())).collect();
            let similar = entry.similar_to.as_ref();
            add.execute((
                &entry.tag.0,
                &entry.tag.1,
                blob::from_tags(&entry.names),
                entry.geometry as i64,
                blob::from_tags(&fields),
                similar.map(|tag| &tag.0),
                similar.map(|tag| &tag.1),
                entry.first_zoom,
                &entry.description,
                entry.is_hidden,
            ))?;
        }
        Ok(())
    }

    /// See `Db::dictionary_draft`. None: there is nothing left to apply.
    pub fn set_dictionary_draft(&mut self, draft: Option<&[DictionaryEntry]>) -> Result<()> {
        self.write_entries("dictionary_draft", draft.unwrap_or_default())?;
        match draft {
            Some(_) => self.0.execute("INSERT OR REPLACE INTO setting VALUES('dictionary_draft', 1)", [])?,
            None => self.0.execute("DELETE FROM setting WHERE name='dictionary_draft'", [])?,
        };
        Ok(())
    }

    /// Visible objects that have one of these tags. Reads all the objects at worst, and nothing when `tag_use` tells that there
    /// are none, or when `use_found` gave them.
    fn tagged(&mut self, tags: &[Tag], progress: &mut dyn FnMut() -> Result<()>) -> Result<Vec<(Kind, i64)>> {
        if let Some(found) = self.found.take()
            && let Some(objects) = self.still_tagged(found, tags)?
        {
            return Ok(objects);
        }
        let mut found = HashSet::new();
        for tags in tags.chunks(MOST_TAGS) {
            // those of this very edit are not counted yet
            let is_counted = self.tag_uses.is_empty() && tags.iter().all(|tag| counted_value(&tag.1) == tag.1);
            let expected = tags.iter().map(|tag| self.tag_uses(&tag.0, &tag.1)).sum::<Result<u64>>()? as usize;
            if is_counted && expected == 0 {
                continue;
            }
            let packed: Vec<Vec<u8>> = tags.iter().filter_map(|tag| blob::from_tags(std::slice::from_ref(tag))).collect();
            let has_one = vec!["instr(tags, ?)"; packed.len()].join(" OR ");
            let mut count = 0;
            // the nodes are by far the longest to read
            'kinds: for kind in [Kind::Way, Kind::Relation, Kind::Node] {
                let mut statement = self.0.prepare(&format!("SELECT id FROM {} WHERE visible AND tags IS NOT NULL AND ({has_one})", kind.name()))?;
                let mut rows = statement.query(rusqlite::params_from_iter(&packed))?;
                while let Some(row) = rows.next()? {
                    found.insert((kind, row.get(0)?));
                    count += 1;
                    if count % BATCH == 0 {
                        self.check_wanted()?;
                        progress()?;
                    }
                    if is_counted && count == expected {
                        break 'kinds;
                    }
                }
            }
        }
        let mut found: Vec<(Kind, i64)> = found.into_iter().collect();
        found.sort_unstable();
        Ok(found)
    }

    /// Those that were found, but for what uploads changed since. None: they must be looked for again.
    fn still_tagged(&self, found: TaggedObjects, tags: &[Tag]) -> Result<Option<Vec<(Kind, i64)>>> {
        if !tags.iter().all(|tag| found.tags.contains(tag)) {
            return Ok(None);
        }
        let mut objects = found.objects;
        for revision in found.revision + 1..=self.current_revision()? {
            let changes = self.changes_in(revision)?;
            // an import does not say what it brought
            if changes.is_empty() {
                return Ok(None);
            }
            for (kind, id, _) in changes {
                if self.object(kind, id)?.is_some_and(|object| object.visible && object.tags.iter().any(|tag| tags.contains(tag))) {
                    objects.insert((kind, id));
                } else {
                    objects.remove(&(kind, id));
                }
            }
        }
        let mut objects: Vec<(Kind, i64)> = objects.into_iter().collect();
        objects.sort_unstable();
        Ok(Some(objects))
    }

    /// Replaces the whole dictionary. The objects that now show from another zoom, as another tag or as an area are prepared
    /// again, which makes a revision and a changeset of `user`; nothing else does. `progress` goes from 0 to 1; when it returns
    /// false, this fails: drop the edit.
    ///
    /// The time it takes follows the uses of the tags that change, and memory does not.
    pub fn set_dictionary(&mut self, user: i64, entries: &[DictionaryEntry], progress: &mut dyn FnMut(f32) -> bool) -> Result<()> {
        let mut go_on = |done: f32| if progress(done) { Ok(()) } else { Err(Error::Cancelled) };
        let before = self.meanings()?;
        self.write_entries("dictionary", entries)?;
        let changed = before.differences(&self.meanings()?);
        let objects = self.tagged(&changed, &mut || go_on(0.0))?;
        if objects.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = changed.iter().take(5).map(|tag| format!("{}={}", tag.0, tag.1)).collect();
        let changeset = self.open_changeset(user, &vec![("comment".into(), format!("Tag dictionary: {}", names.join(", "))), ("created_by".into(), "landleft".into())])?;
        let revision = self.begin_upload(changeset)?;
        let mut redrawn = Vec::new();
        for (done, batch) in objects.chunks(BATCH).enumerate() {
            go_on((done * BATCH) as f32 / objects.len() as f32)?;
            let touched = batch.iter().map(|&(kind, id)| Ok(((kind, id), self.object(kind, id)?))).collect::<Result<_>>()?;
            redrawn.extend(self.update_shapes(revision, touched, &|| self.check_wanted())?);
            redrawn = crate::shape::merge(redrawn);
        }
        self.save_redrawn(revision, redrawn)?;
        self.close_changeset(changeset, now())
    }

    /// Writes a tag instead of another one wherever it is, as an editor would: in changesets of `user`. Returns how many objects
    /// changed. Those that already have another value for the new key keep both tags.
    pub fn replace_tag(&mut self, user: i64, from: &Tag, to: &Tag) -> Result<usize, Refusal> {
        let objects = self.tagged(std::slice::from_ref(from), &mut || Ok(()))?;
        let mut count = 0;
        for batch in objects.chunks(BATCH) {
            let mut changes = Vec::new();
            for &(kind, id) in batch {
                let Some(Object { version, mut tags, data, .. }) = self.object(kind, id)? else { continue };
                if !tags.contains(from) || from.0 != to.0 && tags.iter().any(|tag| tag.0 == to.0) {
                    continue;
                }
                tags.iter_mut().filter(|tag| *tag == from).for_each(|tag| *tag = to.clone());
                changes.push(Change { action: Action::Modify, id, version, tags, data });
            }
            if !changes.is_empty() {
                let comment = format!("{}={} → {}={}", from.0, from.1, to.0, to.1);
                let changeset = self.open_changeset(user, &vec![("comment".into(), comment), ("created_by".into(), "landleft".into())])?;
                count += self.upload(changeset, &changes)?.len();
                self.close_changeset(changeset, now())?;
            }
        }
        Ok(count)
    }
}
