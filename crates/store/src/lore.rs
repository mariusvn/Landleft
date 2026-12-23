//! The lore: notes on the map, their properties and documents, and those of the whole world. Apart from the objects: no
//! upload, revision nor restore point touches it, and no editor receives it.
//!
//! Nothing is ever erased: what is removed can be taken back, and a document keeps its versions.

mod kinds;

use crate::edit::Edit;
use crate::query::Db;
use crate::search::fold;
use crate::types::{now, Millis};
use crate::Result;
pub use kinds::{lore_field, lore_kind, LoreField, LoreFieldKind, LoreKind, LORE_KINDS};
use rayon::prelude::*;
use rusqlite::Row;
use std::collections::HashMap;

/// Made when the world is opened, also in those that were there before: each with `IF NOT EXISTS`.
///
/// `lore_property`: only those that are filled in; `target`: the note a link leads to. `lore_document`: `note` is NULL for those
/// of the world; `date` is what is read, the years are what sorts it; the text comes last, so that SQLite does not go through it
/// to read the rest. `removed`: when it was. `lore_version`: what each person left at the end of each sitting; the last one is
/// the document as it is.
pub(crate) const TABLES: &str = "
CREATE TABLE IF NOT EXISTS lore_note(
    id INTEGER PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, lat INTEGER NOT NULL, lon INTEGER NOT NULL,
    created INTEGER NOT NULL, user INTEGER NOT NULL, removed INTEGER);
CREATE TABLE IF NOT EXISTS lore_property(
    note INTEGER NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL, target INTEGER, PRIMARY KEY(note, name)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS lore_property_target ON lore_property(target);
CREATE TABLE IF NOT EXISTS lore_document(
    id INTEGER PRIMARY KEY, note INTEGER, rank REAL NOT NULL, title TEXT NOT NULL,
    date TEXT, year INTEGER, last_year INTEGER, removed INTEGER, text TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS lore_document_note ON lore_document(note);
CREATE TABLE IF NOT EXISTS lore_version(
    document INTEGER NOT NULL, at INTEGER NOT NULL, user INTEGER NOT NULL, title TEXT NOT NULL, text TEXT NOT NULL,
    PRIMARY KEY(document, at, user));
";

/// What someone writes without stopping for longer than this is one version.
const ONE_SITTING: Millis = 10 * 60 * 1000;

/// What the list and the map show of a note.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreNote {
    pub id: i64,
    /// A word of `LORE_KINDS`, or one of a later version of this program.
    pub kind: String,
    pub name: String,
    pub lat: i32,
    pub lon: i32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreProperty {
    /// A word of `lore_field`, or the name somebody gave it.
    pub name: String,
    /// For a link, the present name of the note it leads to.
    pub value: String,
    /// The note a link leads to.
    pub target: Option<i64>,
    pub is_target_removed: bool,
}

/// When something happened, in the years of the world.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LoreDate {
    /// As one likes to write it: "around 1280". Can be empty.
    pub text: String,
    pub year: Option<i64>,
    pub last_year: Option<i64>,
}

/// A document without its text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreDocument {
    pub id: i64,
    /// None: of the world.
    pub note: Option<i64>,
    pub title: String,
    pub date: LoreDate,
    /// When its last version was written, and by whom.
    pub written: Millis,
    pub author: String,
}

/// Everything about one note.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreNoteDetails {
    pub note: LoreNote,
    pub created: Millis,
    pub author: String,
    pub removed: Option<Millis>,
    /// Those that are filled in, by name.
    pub properties: Vec<LoreProperty>,
    pub documents: Vec<LoreDocument>,
    /// The notes with a link to this one, and the property that holds it.
    pub linked_from: Vec<(LoreNote, String)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreVersion {
    pub at: Millis,
    pub user: i64,
    pub author: String,
    /// The one the document had.
    pub title: String,
    /// How many there are in its text.
    pub words: usize,
}

/// A note, or a document.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreThing {
    /// None: a document of the world.
    pub note: Option<i64>,
    /// None: the note itself.
    pub document: Option<i64>,
    /// Of the document, else of the note.
    pub name: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChronicleEntry {
    pub thing: LoreThing,
    /// What a document wrote for its date.
    pub date: String,
    pub year: i64,
    /// The same as `year` for what did not last.
    pub last_year: i64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RemovedLore {
    pub thing: LoreThing,
    /// The type of a note; None for a document.
    pub kind: Option<String>,
    pub at: Millis,
}

/// Where the words were found.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LoreFound {
    Name,
    /// The name of the property, as in `LoreProperty`, and its value.
    Property(String, String),
    /// The words around, in the text of a document.
    Text(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreHit {
    pub thing: LoreThing,
    /// The note itself, or the one the document is of. None: The World.
    pub note: Option<LoreNote>,
    pub found: LoreFound,
}

const NOTE: &str = "SELECT n.id, n.kind, n.name, n.lat, n.lon";
const DOCUMENT: &str = "SELECT d.id, d.note, d.title, coalesce(d.date, ''), d.year, d.last_year, v.at, u.name";
const FROM_DOCUMENT: &str = "FROM lore_document d
    JOIN lore_version v ON v.document = d.id AND v.at = (SELECT max(at) FROM lore_version WHERE document = d.id) JOIN user u ON u.id = v.user";
/// Documents that are there: a removed note hides its own.
const PRESENT_DOCUMENTS: &str = "FROM lore_document d LEFT JOIN lore_note n ON n.id = d.note WHERE d.removed IS NULL AND n.removed IS NULL";

fn note(row: &Row) -> Result<LoreNote> {
    Ok(LoreNote { id: row.get(0)?, kind: row.get(1)?, name: row.get(2)?, lat: row.get(3)?, lon: row.get(4)? })
}

fn document(row: &Row) -> Result<LoreDocument> {
    let date = LoreDate { text: row.get(3)?, year: row.get(4)?, last_year: row.get(5)? };
    Ok(LoreDocument { id: row.get(0)?, note: row.get(1)?, title: row.get(2)?, date, written: row.get(6)?, author: row.get(7)? })
}

/// None: it has no year.
fn chronicle_entry(thing: LoreThing, date: LoreDate) -> Option<ChronicleEntry> {
    let (first, last) = (date.year.or(date.last_year)?, date.last_year.or(date.year)?);
    Some(ChronicleEntry { thing, date: date.text, year: first.min(last), last_year: first.max(last) })
}

/// Words shown before and after the one that was found.
const WORDS_BEFORE: usize = 5;
const WORDS_AFTER: usize = 12;

/// The words around the first one that holds this, which is folded.
fn excerpt(text: &str, wanted: &str) -> String {
    let words: Vec<&str> = text.lines().find(|line| fold(line).contains(wanted)).unwrap_or_default().split_whitespace().collect();
    let at = words.iter().position(|word| fold(word).contains(wanted)).unwrap_or(0);
    let (from, to) = (at.saturating_sub(WORDS_BEFORE), words.len().min(at + WORDS_AFTER));
    format!("{}{}{}", if from > 0 { "… " } else { "" }, words[from..to].join(" "), if to < words.len() { " …" } else { "" })
}

impl Db {
    /// Those that are not removed, in the order they were made.
    pub fn lore_notes(&self) -> Result<Vec<LoreNote>> {
        self.rows(&format!("{NOTE} FROM lore_note n WHERE n.removed IS NULL ORDER BY n.id"), [], note)
    }

    /// Also a removed one.
    pub fn lore_note(&self, id: i64) -> Result<Option<LoreNoteDetails>> {
        let found = self.first(&format!("{NOTE}, n.created, u.name, n.removed FROM lore_note n JOIN user u ON u.id = n.user WHERE n.id=?"), [id], |row| {
            Ok((note(row)?, row.get(5)?, row.get(6)?, row.get(7)?))
        })?;
        let Some((found, created, author, removed)) = found else { return Ok(None) };
        let properties = self.rows(
            "SELECT p.name, coalesce(t.name, p.value), p.target, t.removed IS NOT NULL FROM lore_property p LEFT JOIN lore_note t ON t.id = p.target WHERE p.note=? ORDER BY p.name",
            [id],
            |row| Ok(LoreProperty { name: row.get(0)?, value: row.get(1)?, target: row.get(2)?, is_target_removed: row.get(3)? }),
        )?;
        let linked_from = format!("{NOTE}, p.name FROM lore_property p JOIN lore_note n ON n.id = p.note WHERE p.target=? AND n.removed IS NULL ORDER BY n.id, p.name");
        let linked_from = self.rows(&linked_from, [id], |row| Ok((note(row)?, row.get(5)?)))?;
        Ok(Some(LoreNoteDetails { note: found, created, author, removed, properties, documents: self.lore_documents(Some(id))?, linked_from }))
    }

    /// Those of a note, or of the world, that are not removed, in the order they are shown.
    pub fn lore_documents(&self, note: Option<i64>) -> Result<Vec<LoreDocument>> {
        self.rows(&format!("{DOCUMENT} {FROM_DOCUMENT} WHERE d.note IS ? AND d.removed IS NULL ORDER BY d.rank, d.id"), [note], document)
    }

    /// With its text; also a removed one.
    pub fn lore_document(&self, id: i64) -> Result<Option<(LoreDocument, String)>> {
        self.first(&format!("{DOCUMENT}, d.text {FROM_DOCUMENT} WHERE d.id=?"), [id], |row| Ok((document(row)?, row.get(8)?)))
    }

    /// The latest first: that one is the document as it is. Reads all their texts.
    pub fn lore_versions(&self, document: i64) -> Result<Vec<LoreVersion>> {
        self.rows("SELECT v.at, v.user, u.name, v.title, v.text FROM lore_version v JOIN user u ON u.id = v.user WHERE v.document=? ORDER BY v.at DESC", [document], |row| {
            Ok(LoreVersion { at: row.get(0)?, user: row.get(1)?, author: row.get(2)?, title: row.get(3)?, words: row.get::<_, String>(4)?.split_whitespace().count() })
        })
    }

    /// `at` and `user`: those of a version.
    pub fn lore_version_text(&self, document: i64, at: Millis, user: i64) -> Result<Option<String>> {
        self.first("SELECT text FROM lore_version WHERE document=? AND at=? AND user=?", (document, at, user), |row| Ok(row.get(0)?))
    }

    /// Notes and documents, the last one removed first.
    pub fn removed_lore(&self) -> Result<Vec<RemovedLore>> {
        let removed = "SELECT id, NULL, name, removed, kind FROM lore_note WHERE removed IS NOT NULL
            UNION ALL SELECT note, id, title, removed, NULL FROM lore_document WHERE removed IS NOT NULL ORDER BY 4 DESC, 1, 2";
        self.rows(removed, [], |row| Ok(RemovedLore { thing: LoreThing { note: row.get(0)?, document: row.get(1)?, name: row.get(2)? }, at: row.get(3)?, kind: row.get(4)? }))
    }

    /// The events and the documents that have a year, by year; among those of the same one, the longest first.
    pub fn chronicle(&self) -> Result<Vec<ChronicleEntry>> {
        let events = "SELECT n.id, n.name, f.value, t.value FROM lore_note n
            LEFT JOIN lore_property f ON f.note = n.id AND f.name = ?2 LEFT JOIN lore_property t ON t.note = n.id AND t.name = ?3
            WHERE n.kind = ?1 AND n.removed IS NULL";
        let events = self.rows(events, [kinds::EVENT, kinds::EVENT_FROM, kinds::EVENT_TO], |row| {
            // the file holds what was typed
            let year = |column: usize| Ok::<_, rusqlite::Error>(row.get::<_, Option<String>>(column)?.and_then(|text| text.trim().parse::<i64>().ok()));
            Ok(chronicle_entry(LoreThing { note: row.get(0)?, document: None, name: row.get(1)? }, LoreDate { text: String::new(), year: year(2)?, last_year: year(3)? }))
        })?;
        let documents = format!("SELECT d.note, d.id, d.title, coalesce(d.date, ''), d.year, d.last_year {PRESENT_DOCUMENTS} AND coalesce(d.year, d.last_year) IS NOT NULL");
        let documents = self.rows(&documents, [], |row| {
            Ok(chronicle_entry(LoreThing { note: row.get(0)?, document: row.get(1)?, name: row.get(2)? }, LoreDate { text: row.get(3)?, year: row.get(4)?, last_year: row.get(5)? }))
        })?;
        let mut entries: Vec<ChronicleEntry> = events.into_iter().chain(documents).flatten().collect();
        entries.sort_by(|a, b| (a.year, b.last_year, &a.thing.name, a.thing.note, a.thing.document).cmp(&(b.year, a.last_year, &b.thing.name, b.thing.note, b.thing.document)));
        Ok(entries)
    }

    /// The notes and documents that hold all these words, whatever their case and accents: first those found by their name, the
    /// closest one first, then by a property, then in a text. Reads all the texts: not for the window's thread.
    pub fn find_lore(&self, text: &str) -> Result<Vec<LoreHit>> {
        let folded = fold(text);
        let words: Vec<&str> = folded.split_whitespace().collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let line = words.join(" ");
        let holds = |folded: &str| words.iter().all(|&word| folded.contains(word));
        // how far a name is from what was typed, and its length
        let closeness = |name: &str| {
            let name = fold(name);
            let rank = if name == line {
                0
            } else if name.starts_with(&line) {
                1
            } else {
                2
            };
            holds(&name).then_some((rank, name.len()))
        };
        const BY_PROPERTY: (u8, usize) = (3, 0);
        const BY_TEXT: (u8, usize) = (4, 0);

        let mut properties: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        let filled_in = "SELECT p.note, p.name, coalesce(t.name, p.value) FROM lore_property p LEFT JOIN lore_note t ON t.id = p.target ORDER BY p.note, p.name";
        for (note, name, value) in self.rows(filled_in, [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))? {
            properties.entry(note).or_default().push((name, value));
        }
        let mut hits: Vec<((u8, usize), LoreHit)> = Vec::new();
        let notes: HashMap<i64, LoreNote> = self.lore_notes()?.into_iter().map(|note| (note.id, note)).collect();
        for note in notes.values() {
            let (id, name) = (note.id, note.name.clone());
            let by_property = || {
                properties.remove(&id)?.into_iter().find_map(|(name, value)| {
                    let field = lore_field(&name);
                    // as it is read in the window
                    let shown = field.and_then(|field| field.choice_name(&value)).map_or(value.as_str(), |name| i18n::translate(name));
                    let is_found = holds(&fold(shown)) || field.is_none() && holds(&fold(&format!("{name} {value}")));
                    is_found.then(|| (BY_PROPERTY, LoreFound::Property(name, value)))
                })
            };
            let found = closeness(&name).map(|closeness| (closeness, LoreFound::Name)).or_else(by_property);
            hits.extend(found.map(|(rank, found)| (rank, LoreHit { thing: LoreThing { note: Some(id), document: None, name }, note: Some(note.clone()), found })));
        }

        let documents = self.rows(&format!("SELECT d.note, d.id, d.title, d.text {PRESENT_DOCUMENTS}"), [], |row| {
            Ok((LoreThing { note: row.get(0)?, document: Some(row.get(1)?), name: row.get(2)? }, row.get::<_, String>(3)?))
        })?;
        let in_document = |(thing, text): (LoreThing, String)| {
            let (rank, found) = match closeness(&thing.name) {
                Some(closeness) => (closeness, LoreFound::Name),
                None => {
                    let (title, folded) = (fold(&thing.name), fold(&text));
                    if !words.iter().all(|&word| folded.contains(word) || title.contains(word)) {
                        return None;
                    }
                    let first = words.iter().find(|&&word| folded.contains(word))?;
                    (BY_TEXT, LoreFound::Text(excerpt(&text, first)))
                }
            };
            let note = thing.note.and_then(|note| notes.get(&note).cloned());
            Some((rank, LoreHit { thing, note, found }))
        };
        hits.par_extend(documents.into_par_iter().filter_map(in_document));
        hits.sort_by(|(a_rank, a), (b_rank, b)| (a_rank, &a.thing.name, a.thing.note, a.thing.document).cmp(&(b_rank, &b.thing.name, b.thing.note, b.thing.document)));
        Ok(hits.into_iter().map(|hit| hit.1).collect())
    }
}

impl Edit<'_> {
    /// Gives its number. `kind`: a word of `LORE_KINDS`.
    pub fn add_lore_note(&mut self, user: i64, kind: &str, name: &str, lat: i32, lon: i32) -> Result<i64> {
        self.0.execute("INSERT INTO lore_note(kind, name, lat, lon, created, user) VALUES(?, ?, ?, ?, ?, ?)", (kind, name, lat, lon, now(), user))?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn move_lore_note(&mut self, note: i64, lat: i32, lon: i32) -> Result<()> {
        self.0.execute("UPDATE lore_note SET lat=?, lon=? WHERE id=?", (lat, lon, note))?;
        Ok(())
    }

    /// The links to it follow.
    pub fn rename_lore_note(&mut self, note: i64, name: &str) -> Result<()> {
        self.0.execute("UPDATE lore_note SET name=? WHERE id=?", (name, note))?;
        Ok(())
    }

    /// Its properties stay, also those the new type does not ask for.
    pub fn set_lore_kind(&mut self, note: i64, kind: &str) -> Result<()> {
        self.0.execute("UPDATE lore_note SET kind=? WHERE id=?", (kind, note))?;
        Ok(())
    }

    /// Removed, or taken back with everything it had.
    pub fn set_lore_note_removed(&mut self, note: i64, is_removed: bool) -> Result<()> {
        self.0.execute("UPDATE lore_note SET removed=? WHERE id=?", (is_removed.then(now), note))?;
        Ok(())
    }

    /// `target`: the note a link leads to; `value` is then its name. Without a value nor a target, the property is no longer
    /// filled in.
    pub fn set_lore_property(&mut self, note: i64, name: &str, value: &str, target: Option<i64>) -> Result<()> {
        if value.is_empty() && target.is_none() {
            self.0.execute("DELETE FROM lore_property WHERE note=? AND name=?", (note, name))?;
        } else {
            self.0.execute("INSERT OR REPLACE INTO lore_property VALUES(?, ?, ?, ?)", (note, name, value, target))?;
        }
        Ok(())
    }

    /// After the others of the note, or of the world if there is none. Gives its number.
    pub fn add_lore_document(&mut self, user: i64, note: Option<i64>, title: &str, text: &str) -> Result<i64> {
        let add = "INSERT INTO lore_document(note, rank, title, text) VALUES(?1, (SELECT coalesce(max(rank), 0) + 1 FROM lore_document WHERE note IS ?1), ?2, ?3)";
        self.0.execute(add, (note, title, text))?;
        let document = self.0.last_insert_rowid();
        self.keep_lore_version(document, user, true)?;
        Ok(document)
    }

    /// The title and the text at once. What the same person writes in the same ten minutes is one version. `is_apart`: a version that
    /// replaces none.
    pub fn write_lore_version(&mut self, user: i64, document: i64, title: &str, text: &str, is_apart: bool) -> Result<()> {
        let write = "UPDATE lore_document SET title=?2, text=?3 WHERE id=?1 AND (title<>?2 OR text<>?3)";
        if self.0.prepare_cached(write)?.execute((document, title, text))? > 0 {
            self.keep_lore_version(document, user, is_apart)?;
        }
        Ok(())
    }

    pub fn set_lore_date(&mut self, document: i64, date: &LoreDate) -> Result<()> {
        let text = Some(&date.text).filter(|text| !text.is_empty());
        self.0.execute("UPDATE lore_document SET date=?, year=?, last_year=? WHERE id=?", (text, date.year, date.last_year, document))?;
        Ok(())
    }

    /// Puts it before another one of the same note, or last.
    pub fn move_lore_document(&mut self, document: i64, before: Option<i64>) -> Result<()> {
        // with the removed ones, which come back where they were
        let others = "SELECT id FROM lore_document WHERE note IS (SELECT note FROM lore_document WHERE id=?1) AND id<>?1 ORDER BY rank, id";
        let mut order = self.rows(others, [document], |row| Ok(row.get::<_, i64>(0)?))?;
        let at = before.and_then(|before| order.iter().position(|&other| other == before)).unwrap_or(order.len());
        order.insert(at, document);
        for (rank, id) in order.into_iter().enumerate() {
            self.0.prepare_cached("UPDATE lore_document SET rank=?2 WHERE id=?1 AND rank<>?2")?.execute((id, rank as f64))?;
        }
        Ok(())
    }

    /// Removed, or taken back, with its note if that one was removed too: it would not be seen.
    pub fn set_lore_document_removed(&mut self, document: i64, is_removed: bool) -> Result<()> {
        self.0.execute("UPDATE lore_document SET removed=? WHERE id=?", (is_removed.then(now), document))?;
        if !is_removed {
            self.0.execute("UPDATE lore_note SET removed=NULL WHERE id=(SELECT note FROM lore_document WHERE id=?)", [document])?;
        }
        Ok(())
    }

    /// After a change of the title or the text. `is_apart`: it does not go on with what this person was writing.
    fn keep_lore_version(&mut self, document: i64, user: i64, is_apart: bool) -> Result<()> {
        let last = self.first("SELECT max(at) FROM lore_version WHERE document=?", [document], |row| Ok(row.get::<_, Option<Millis>>(0)?))?.flatten();
        // the last one is the document as it is, also when the clock went back
        let at = now().max(last.map_or(0, |last| last + 1));
        if !is_apart {
            let same_sitting = "DELETE FROM lore_version WHERE document=?1 AND user=?2 AND at=(SELECT max(at) FROM lore_version WHERE document=?1 AND user=?2) AND at/?3 = ?4/?3";
            self.0.prepare_cached(same_sitting)?.execute((document, user, ONE_SITTING, at))?;
        }
        self.0.prepare_cached("INSERT INTO lore_version SELECT id, ?2, ?3, title, text FROM lore_document WHERE id=?1")?.execute((document, at, user))?;
        Ok(())
    }
}
