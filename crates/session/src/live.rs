//! Live documents: what is being written by several people at once. This file holds what travels between a window and its host; all of
//! it is plain data that owns what it holds.
//!
//! - The **host** keeps one `yrs` document for each one that is open somewhere (`keeper.rs`). It is made from the world file, which only
//!   holds the text, and is written back to it shortly after each change.
//! - A **window** has a copy of those it shows (`Documents`, `LiveCopy`). Its own changes show at once and are sent with `Say::Change`; those of
//!   others come as `News::Changed`. All copies end the same, whatever the order in which each one received them.
//! - A change is **safe** once it is in the world file, and `News::Safe` says so. Until then the window keeps it, to send it again after a
//!   cut.

use crate::right::Refusal;
use map::WorldChange;
use std::sync::Arc;
use store::{LoreNote, Right, Rights, Role};

/// Which document.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum DocumentKey {
    /// A note of the lore: its name, type, spot and properties. `store::LoreNote::id`.
    Note(i64),
    /// A document of the lore: its text, title and date. `store::LoreDocument::id`.
    Text(i64),
    /// What is being made of a style, by its word: `map::Style::entries`.
    Draft(String),
    /// The dictionary as it is being written, see `ApplyDictionary`.
    Dictionary,
}

impl DocumentKey {
    /// To change it. Everybody may open it.
    pub fn right(&self) -> Right {
        match self {
            DocumentKey::Note(_) | DocumentKey::Text(_) => Right::Lore,
            DocumentKey::Draft(_) | DocumentKey::Dictionary => Right::Styles,
        }
    }

    /// Those of the lore are undone together, in the order in which they were changed; the others only by themselves.
    pub(crate) fn is_lore(&self) -> bool {
        matches!(self, DocumentKey::Note(_) | DocumentKey::Text(_))
    }

    /// The others are only names with their values.
    pub(crate) fn has_text(&self) -> bool {
        matches!(self, DocumentKey::Text(_))
    }
}

/// What a window tells its host. In order, and nothing is answered but by news.
#[derive(Clone, PartialEq, Debug)]
pub enum Say {
    /// Answered by `News::Opened`; its changes follow until `Close`.
    Open { document: DocumentKey, again: Option<Again> },
    Close { document: DocumentKey },
    /// `number`: see `Opened`. `change`: 1 for the first one this author makes, then one more each time: sent twice, it counts once.
    /// `is_apart`: a version of its own, which replaces none of what this person was writing.
    Change { document: DocumentKey, number: u64, change: u64, update: Arc<[u8]>, is_apart: bool },
    /// This window is about to leave: what is not in the world file yet is written at once, also after a failure.
    Hurry,
    /// To stop this change and no other, both as in `Applying`, whatever the percentage. That of another window: only from the computer
    /// that has the world. Not heard if it has not begun yet, or is over.
    CancelWork { window: Option<u64>, what: LongWork },
    /// Where one is writing. None: one stopped.
    Cursor { document: DocumentKey, number: u64, spot: Option<Spot> },
}

/// A window that comes back after a cut still has its copy: it goes on as the same author if the document is the same one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Again {
    pub number: u64,
    pub author: u64,
}

/// A document as it is now.
#[derive(Clone, PartialEq, Debug)]
pub struct Opened {
    /// Another one each time the document is made again from the world file: changes made to one life of it mean nothing in the next.
    pub number: u64,
    /// Who this window is in the document.
    pub author: u64,
    /// How many changes of this author the host has received.
    pub changes: u64,
    /// All of it, as one update of `yrs`.
    pub state: Arc<[u8]>,
}

/// A place between two letters, which stays there whatever is written around: after this letter, or before all of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    /// Its author, and its rank among theirs.
    pub after: Option<(u64, u32)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Cursor {
    /// `Person::window`.
    pub window: u64,
    pub name: String,
    pub spot: Option<Spot>,
}

/// What a window is told without having asked, see `Local::news`.
#[derive(Clone, PartialEq, Debug)]
pub enum News {
    Opened { document: DocumentKey, opened: Result<Opened, Refusal> },
    /// Somebody else changed it.
    Changed { document: DocumentKey, number: u64, update: Arc<[u8]> },
    /// The changes of this window after this one were not taken, nor any that comes now. The window opens the document again.
    Refused { document: DocumentKey, number: u64, taken: u64, because: Refusal },
    /// The changes of this author, see `Opened`, are in the world file, up to this one.
    Safe { document: DocumentKey, number: u64, author: u64, changes: u64 },
    /// The world file could not be written, and why. It is tried again. None: now it could.
    NotSaved(Option<String>),
    Cursor { document: DocumentKey, number: u64, cursor: Cursor },
    /// The name, the type or the spot of a note, while somebody else changes it: for the list and the map, whether it is open or not.
    Note(LoreNote),
    /// An upload, whoever made it: where the map is another one. Everywhere, when a style was published. A window reads again what it
    /// shows of the world, see `ReadContent`; the pictures of what it does not show are no longer good.
    WorldChanged(WorldChange),
    /// Something that is not live changed in the world file.
    ReadAgain(Shared),
    /// Somebody changes much at once, and uploads wait. None: no longer.
    Applying(Option<Applying>),
    /// The account this window speaks for: when it joins, then each time it changes, its password included. Whoever logged in with a
    /// token must have it checked again.
    Account(Myself),
    /// Everybody who is there, this window included.
    People(Vec<Present>),
    /// More was waiting than is kept: what is open must be opened again, and what was read, read again.
    StartAgain,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Applying {
    /// Their name.
    pub by: String,
    /// Theirs, see `Person::window`. None: the one that is told.
    pub window: Option<u64>,
    pub what: LongWork,
}

/// What can keep uploads waiting for half a minute in a large world.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LongWork {
    /// Applying the dictionary. `percent`: of the objects to prepare again for the map.
    Dictionary { percent: u8 },
    /// Writing a tag instead of another one wherever it is.
    Tag,
    /// Undoing a changeset, or bringing the world back to a restore point.
    Undo,
}

impl LongWork {
    /// Whatever the percentage.
    pub fn is_same_kind(self, other: LongWork) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

/// What windows read with a question, and keep.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Shared {
    /// The list of notes: one was added, removed or taken back.
    LoreNotes,
    /// The properties of this note, thus what it is linked to and its years.
    LoreNote(i64),
    /// The documents of this note, or of the world: one was added, removed, moved, or has another title or date.
    LoreDocuments(Option<i64>),
    SavedViews,
    Accounts,
    RestorePoints,
    /// One was added, removed or published, its draft has another writer, or was changed by somebody while this window does not have
    /// it open.
    Styles,
    /// It was applied, or a tag was corrected.
    Dictionary,
    /// Those of the world: its name, its credit…
    Properties,
}

/// What a window may do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Myself {
    pub name: String,
    pub role: Role,
    pub rights: Rights,
    pub is_disabled: bool,
    /// Someone who can give rights.
    pub owner: String,
}

/// A window that is there. Somebody may have several.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Present {
    pub window: u64,
    /// `store::User::id`.
    pub user: i64,
    pub name: String,
    /// On the computer that has the world.
    pub is_host: bool,
    /// Their line was cut, and may come back.
    pub is_away: bool,
}

/// What news are about when only the last ones count.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Place {
    Safe(DocumentKey),
    NotSaved,
    Cursor(DocumentKey, u64),
    Note(i64),
    ReadAgain(Shared),
    Applying,
    Account,
    People,
}

impl News {
    /// None: all of them must arrive, in their order. Otherwise these replace those that still wait for the same place.
    pub fn place(&self) -> Option<Place> {
        match self {
            News::Opened { .. } | News::Changed { .. } | News::Refused { .. } | News::WorldChanged(_) | News::StartAgain => None,
            News::Safe { document, .. } => Some(Place::Safe(document.clone())),
            News::NotSaved(_) => Some(Place::NotSaved),
            News::Cursor { document, cursor, .. } => Some(Place::Cursor(document.clone(), cursor.window)),
            News::Note(note) => Some(Place::Note(note.id)),
            News::ReadAgain(shared) => Some(Place::ReadAgain(shared.clone())),
            News::Applying(_) => Some(Place::Applying),
            News::Account(_) => Some(Place::Account),
            News::People(_) => Some(Place::People),
        }
    }

    /// About how many bytes it takes.
    pub(crate) fn size(&self) -> usize {
        match self {
            News::Opened { opened: Ok(opened), .. } => opened.state.len(),
            News::Changed { update, .. } => update.len(),
            _ => 0,
        }
    }
}
