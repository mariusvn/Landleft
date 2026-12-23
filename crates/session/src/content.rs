//! What the names of a live document mean, and how it is read from the world file and written back.

use crate::dictionary;
use crate::live::DocumentKey;
use crate::lore::as_name;
use crate::shape::Content;
use crate::styles;
use std::collections::{BTreeMap, BTreeSet};
use store::{Db, Edit, LoreDate, LoreNote};

pub(crate) type Entries = BTreeMap<String, String>;

const NAME: &str = "name";
const KIND: &str = "kind";
/// Latitude and longitude, which move together.
const SPOT: &str = "spot";
/// Followed by the name of the property.
const PROPERTY: &str = "property/";
const TITLE: &str = "title";
const DATE: &str = "date";
const YEAR: &str = "year";
const LAST_YEAR: &str = "last_year";

/// A note as it is being written.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LiveNote {
    /// A word of `store::LORE_KINDS`, or one of a later version of this program.
    pub kind: String,
    pub name: String,
    pub lat: i32,
    pub lon: i32,
    /// Those that are filled in: an empty text takes one away.
    pub properties: BTreeMap<String, LoreValue>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LoreValue {
    Text(String),
    /// To the note of this number.
    Link(i64),
}

/// What goes with the text of a document.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LiveText {
    pub title: String,
    pub date: LoreDate,
}

impl LoreValue {
    fn to_entry(&self) -> String {
        match self {
            LoreValue::Text(text) => format!("text {text}"),
            LoreValue::Link(note) => format!("note {note}"),
        }
    }

    fn from_entry(entry: &str) -> Option<LoreValue> {
        match entry.split_once(' ')? {
            ("text", text) => Some(LoreValue::Text(text.into())),
            ("note", note) => note.parse().ok().map(LoreValue::Link),
            _ => None,
        }
    }
}

/// What a name of a document and its value say, to be told to somebody.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LiveEntry {
    Name(String),
    /// A word of `store::LORE_KINDS`.
    Kind(String),
    Spot(i32, i32),
    /// Its name, as in `LiveNote::properties`.
    Property(String, LoreValue),
    Title(String),
    /// As it is read, or one of its years.
    Date(String),
    /// Of a later version of this program.
    Other,
}

pub fn read_entry(name: &str, value: &str) -> LiveEntry {
    match name {
        NAME => LiveEntry::Name(value.into()),
        KIND => LiveEntry::Kind(value.into()),
        SPOT => spot(value).map_or(LiveEntry::Other, |(lat, lon)| LiveEntry::Spot(lat, lon)),
        TITLE => LiveEntry::Title(value.into()),
        DATE | YEAR | LAST_YEAR => LiveEntry::Date(value.into()),
        _ => match name.strip_prefix(PROPERTY).zip(LoreValue::from_entry(value)) {
            Some((name, value)) => LiveEntry::Property(name.into(), value),
            None => LiveEntry::Other,
        },
    }
}

fn spot_of(entries: &Entries) -> Option<(i32, i32)> {
    spot(entries.get(SPOT)?)
}

fn spot(value: &str) -> Option<(i32, i32)> {
    let (lat, lon) = value.split_once(' ')?;
    let (lat, lon): (i32, i32) = (lat.parse().ok()?, lon.parse().ok()?);
    (lat.unsigned_abs() <= 900_000_000 && lon.unsigned_abs() <= 1_800_000_000).then_some((lat, lon))
}

fn text_of(entries: &Entries, name: &str) -> String {
    entries.get(name).cloned().unwrap_or_default()
}

impl LiveNote {
    /// What makes no sense is left out.
    pub(crate) fn of(entries: &Entries) -> LiveNote {
        let (lat, lon) = spot_of(entries).unwrap_or_default();
        let properties = entries.iter().filter_map(|(name, value)| Some((name.strip_prefix(PROPERTY)?.to_string(), LoreValue::from_entry(value)?))).collect();
        LiveNote { kind: text_of(entries, KIND), name: text_of(entries, NAME), lat, lon, properties }
    }

    pub(crate) fn entries(&self) -> Entries {
        let own = [(KIND, self.kind.clone()), (NAME, self.name.clone()), (SPOT, format!("{} {}", self.lat, self.lon))].map(|(name, value)| (name.to_string(), value));
        let properties = self.properties.iter().filter(|(_, value)| !matches!(value, LoreValue::Text(text) if text.is_empty()));
        own.into_iter().chain(properties.map(|(name, value)| (format!("{PROPERTY}{name}"), value.to_entry()))).collect()
    }
}

impl LiveText {
    pub(crate) fn of(entries: &Entries) -> LiveText {
        let year = |name: &str| entries.get(name).and_then(|year| year.parse().ok());
        LiveText { title: text_of(entries, TITLE), date: LoreDate { text: text_of(entries, DATE), year: year(YEAR), last_year: year(LAST_YEAR) } }
    }

    pub(crate) fn entries(&self) -> Entries {
        let year = |year: Option<i64>| year.map(|year| year.to_string()).unwrap_or_default();
        let all = [(TITLE, self.title.clone()), (DATE, self.date.text.clone()), (YEAR, year(self.date.year)), (LAST_YEAR, year(self.date.last_year))];
        all.into_iter().filter(|(_, value)| !value.is_empty()).map(|(name, value)| (name.to_string(), value)).collect()
    }
}

/// What the list and the map show of a note.
pub(crate) fn listed(id: i64, entries: &Entries) -> LoreNote {
    let LiveNote { kind, name, lat, lon, .. } = LiveNote::of(entries);
    LoreNote { id, kind, name: as_name(&name), lat, lon }
}

/// None: there is no such thing in the world. Also gives the note a document is of.
pub(crate) fn read(db: &Db, document: &DocumentKey) -> store::Result<Option<(Content, Option<i64>)>> {
    Ok(match *document {
        DocumentKey::Note(id) => db.lore_note(id)?.map(|details| {
            let properties = details.properties.into_iter().map(|property| (property.name, property.target.map_or(LoreValue::Text(property.value), LoreValue::Link))).collect();
            let LoreNote { kind, name, lat, lon, .. } = details.note;
            (Content { text: String::new(), entries: LiveNote { kind, name, lat, lon, properties }.entries() }, None)
        }),
        DocumentKey::Text(id) => db.lore_document(id)?.map(|(found, text)| (Content { text, entries: LiveText { title: found.title, date: found.date }.entries() }, found.note)),
        DocumentKey::Draft(ref word) => styles::read_draft(db, word)?.map(|style| (Content { text: String::new(), entries: style.entries() }, None)),
        DocumentKey::Dictionary => Some((Content { text: String::new(), entries: dictionary::read_draft(db)? }, None)),
    })
}

/// Writes what `user` changed since `before`. True: `Shared::Styles` must be read again.
pub(crate) fn write(edit: &mut Edit, document: &DocumentKey, user: i64, before: &Content, now: &Content, is_apart: bool) -> store::Result<bool> {
    match *document {
        DocumentKey::Note(id) => {
            let (was, is) = (LiveNote::of(&before.entries), LiveNote::of(&now.entries));
            if is.name != was.name {
                edit.rename_lore_note(id, &as_name(&is.name))?;
            }
            if is.kind != was.kind {
                edit.set_lore_kind(id, &is.kind)?;
            }
            if let Some((lat, lon)) = spot_of(&now.entries).filter(|&spot| spot != (was.lat, was.lon)) {
                edit.move_lore_note(id, lat, lon)?;
            }
            for name in was.properties.keys().chain(is.properties.keys()).collect::<BTreeSet<_>>() {
                let value = is.properties.get(name);
                if value == was.properties.get(name) {
                    continue;
                }
                match value {
                    None => edit.set_lore_property(id, name, "", None)?,
                    Some(LoreValue::Text(text)) => edit.set_lore_property(id, name, text, None)?,
                    // a link to nothing stays out of the file
                    Some(&LoreValue::Link(target)) => {
                        if let Some(target_name) = edit.lore_note(target)?.map(|details| details.note.name) {
                            edit.set_lore_property(id, name, &target_name, Some(target))?;
                        }
                    }
                }
            }
        }
        DocumentKey::Text(id) => {
            let (was, is) = (LiveText::of(&before.entries), LiveText::of(&now.entries));
            if is.date != was.date {
                edit.set_lore_date(id, &is.date)?;
            }
            edit.write_lore_version(user, id, &as_name(&is.title), &now.text, is_apart)?;
        }
        DocumentKey::Draft(ref word) => return styles::write_draft(edit, word, user, &now.entries),
        DocumentKey::Dictionary => dictionary::write_draft(edit, &now.entries)?,
    }
    Ok(false)
}
