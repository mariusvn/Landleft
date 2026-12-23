//! The lore: what a window reads of it, and what adds, removes and orders its notes and documents. What is written in them goes
//! through live documents.

use crate::host::{Change, Host, Question};
use crate::keeper::{too_long, LARGEST};
use crate::live::{News, Shared};
use crate::right::Refusal;
use i18n::tr;
use std::collections::HashMap;
use store::{fold, ChronicleEntry, Edit, LoreDocument, LoreHit, LoreNote, LoreNoteDetails, LoreVersion, Millis, RemovedLore, Right, User, LORE_KINDS};

/// Given at most by a search.
pub const MOST_LORE_HITS: usize = 200;
/// Characters of a name or a title: longer ones are cut.
const LONGEST_NAME: usize = 200;

/// All that the list, the map and the Chronicle show.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Lore {
    /// By type, as in `store::LORE_KINDS`, then events by year and the others by name.
    pub notes: Vec<LoreNote>,
    pub world_documents: Vec<LoreDocument>,
    pub removed: Vec<RemovedLore>,
    pub chronicle: Vec<ChronicleEntry>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReadLore;

impl Question for ReadLore {
    type Answer = Lore;

    fn answer(self, host: &Host) -> Result<Lore, Refusal> {
        let db = host.world.read()?;
        let mut lore = Lore { notes: db.lore_notes()?, world_documents: db.lore_documents(None)?, removed: db.removed_lore()?, chronicle: db.chronicle()? };
        // here, and not in the window, which has no time for it
        put_in_order(&mut lore);
        Ok(lore)
    }
}

fn put_in_order(lore: &mut Lore) {
    let years: HashMap<i64, i64> = lore.chronicle.iter().filter(|entry| entry.thing.document.is_none()).filter_map(|entry| Some((entry.thing.note?, entry.year))).collect();
    let rank = |word: &str| LORE_KINDS.iter().position(|kind| kind.word == word).unwrap_or(LORE_KINDS.len() - 1);
    lore.notes.sort_by_cached_key(|note| (rank(&note.kind), years.get(&note.id).copied().unwrap_or(i64::MAX), fold(&note.name), note.id));
}

/// None: there is no such note.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadLoreNote {
    pub note: i64,
}

impl Question for ReadLoreNote {
    type Answer = Option<LoreNoteDetails>;

    fn answer(self, host: &Host) -> Result<Option<LoreNoteDetails>, Refusal> {
        Ok(host.world.read()?.lore_note(self.note)?)
    }
}

/// The latest first.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadLoreVersions {
    pub document: i64,
}

impl Question for ReadLoreVersions {
    type Answer = Vec<LoreVersion>;

    fn answer(self, host: &Host) -> Result<Vec<LoreVersion>, Refusal> {
        Ok(host.world.read()?.lore_versions(self.document)?)
    }
}

/// `at` and `user`: those of a `LoreVersion`.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadLoreVersion {
    pub document: i64,
    pub at: Millis,
    pub user: i64,
}

impl Question for ReadLoreVersion {
    type Answer = Option<String>;

    fn answer(self, host: &Host) -> Result<Option<String>, Refusal> {
        Ok(host.world.read()?.lore_version_text(self.document, self.at, self.user)?)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct FindLore {
    pub text: String,
}

impl Question for FindLore {
    type Answer = Vec<LoreHit>;

    fn answer(self, host: &Host) -> Result<Vec<LoreHit>, Refusal> {
        let mut hits = host.world.read()?.find_lore(&self.text)?;
        hits.truncate(MOST_LORE_HITS);
        Ok(hits)
    }
}

/// What to take out as `.md` files.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LoreToExport {
    Document(i64),
    /// None: those of The World.
    DocumentsOf(Option<i64>),
    All,
}

/// A document to write in a file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LoreText {
    /// The name of its note; None: of The World.
    pub note: Option<String>,
    pub title: String,
    pub text: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReadLoreTexts {
    pub what: LoreToExport,
}

impl Question for ReadLoreTexts {
    type Answer = Vec<LoreText>;

    fn answer(self, host: &Host) -> Result<Vec<LoreText>, Refusal> {
        let db = host.world.read()?;
        let mut texts = Vec::new();
        let mut take = |note: Option<&str>, document: i64| -> store::Result<()> {
            if let Some((document, text)) = db.lore_document(document)? {
                texts.push(LoreText { note: note.map(str::to_string), title: document.title, text });
            }
            Ok(())
        };
        match self.what {
            LoreToExport::Document(document) => take(None, document)?,
            LoreToExport::DocumentsOf(note) => {
                for document in db.lore_documents(note)? {
                    take(None, document.id)?;
                }
            }
            LoreToExport::All => {
                for document in db.lore_documents(None)? {
                    take(None, document.id)?;
                }
                for note in db.lore_notes()? {
                    for document in db.lore_documents(Some(note.id))? {
                        take(Some(&note.name), document.id)?;
                    }
                }
            }
        }
        Ok(texts)
    }
}

fn no_note() -> Refusal {
    Refusal::Failed(tr!("this note is not there any more").into())
}

/// On one line, and not longer than what a list can show.
pub(crate) fn as_name(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST_NAME).collect()
}

/// Windows read all of the lore at once.
fn tell(host: &Host) {
    host.tell(News::ReadAgain(Shared::LoreNotes));
}

/// Gives its number. `kind`: a word of `store::LORE_KINDS`; the coordinates are those of a node.
#[derive(Clone, PartialEq, Debug)]
pub struct AddLoreNote {
    pub kind: String,
    pub name: String,
    pub lat: i32,
    pub lon: i32,
}

impl Change for AddLoreNote {
    type Done = i64;
    const RIGHT: Right = Right::Lore;

    fn make(self, edit: &mut Edit, by: &User) -> Result<i64, Refusal> {
        Ok(edit.add_lore_note(by.id, &self.kind, &as_name(&self.name), self.lat, self.lon)?)
    }

    fn committed(host: &Host, _done: &Self::Done) {
        tell(host);
    }
}

/// Removes a note or a document, or takes it back.
#[derive(Clone, PartialEq, Debug)]
pub struct RemoveLore {
    pub what: LoreId,
    pub is_removed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LoreId {
    Note(i64),
    Document(i64),
}

impl Change for RemoveLore {
    type Done = ();
    const RIGHT: Right = Right::Lore;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<(), Refusal> {
        match self.what {
            LoreId::Note(note) => edit.set_lore_note_removed(note, self.is_removed)?,
            LoreId::Document(document) => edit.set_lore_document_removed(document, self.is_removed)?,
        }
        Ok(())
    }

    fn committed(host: &Host, _done: &Self::Done) {
        tell(host);
    }
}

/// After those the note has, or The World if there is none. Gives their numbers. `documents`: titles and texts.
#[derive(Clone, PartialEq, Debug)]
pub struct AddLoreDocuments {
    pub note: Option<i64>,
    pub documents: Vec<(String, String)>,
}

impl Change for AddLoreDocuments {
    type Done = Vec<i64>;
    const RIGHT: Right = Right::Lore;

    fn make(self, edit: &mut Edit, by: &User) -> Result<Vec<i64>, Refusal> {
        if let Some(note) = self.note && edit.lore_note(note)?.is_none() {
            return Err(no_note());
        }
        // it could be read, and never written in
        if self.documents.iter().any(|(_, text)| text.len() + LONGEST_NAME * 4 > LARGEST) {
            return Err(too_long());
        }
        Ok(self.documents.iter().map(|(title, text)| edit.add_lore_document(by.id, self.note, &as_name(title), text)).collect::<store::Result<_>>()?)
    }

    fn committed(host: &Host, _done: &Self::Done) {
        tell(host);
    }
}

/// Puts it before another one of the same note, or last.
#[derive(Clone, PartialEq, Debug)]
pub struct MoveLoreDocument {
    pub document: i64,
    pub before: Option<i64>,
}

impl Change for MoveLoreDocument {
    type Done = ();
    const RIGHT: Right = Right::Lore;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<(), Refusal> {
        Ok(edit.move_lore_document(self.document, self.before)?)
    }

    fn committed(host: &Host, _done: &Self::Done) {
        tell(host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeAccount, Identity};
    use std::sync::Arc;
    use store::{Base, LoreThing, NewWorld, Rights, World};

    #[test]
    fn notes_go_by_type_then_by_year_or_name() {
        let kinds = [("event", "Fire"), ("town", "Sète"), ("event", "Charter"), ("a type of 2030", "Odd"), ("town", "Agde"), ("event", "Lost")];
        let notes = kinds.iter().enumerate().map(|(i, (kind, name))| LoreNote { id: i as i64, kind: kind.to_string(), name: name.to_string(), lat: 0, lon: 0 }).collect();
        let event = |note: i64, year: i64| ChronicleEntry { thing: LoreThing { note: Some(note), document: None, name: String::new() }, date: String::new(), year, last_year: year };
        let mut lore = Lore { notes, chronicle: vec![event(0, 1640), event(2, 1214)], ..Default::default() };
        put_in_order(&mut lore);
        assert_eq!(lore.notes.iter().map(|note| note.name.as_str()).collect::<Vec<_>>(), ["Agde", "Sète", "Charter", "Fire", "Lost", "Odd"]);
    }

    #[test]
    fn only_who_may_writes_and_everybody_reads() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let host = Host::open(Arc::new(world)).unwrap();
        let owner = host.join(Identity::Here, || ());
        let users = owner.change(ChangeAccount::Add { name: "alice".into(), rights: Some(Rights::NONE), password: "hash".into() }).wait().unwrap();
        let alice = users[1].id;
        let guest = host.join(Identity::Account(alice), || ());
        let add = || AddLoreNote { kind: "town".into(), name: " Vall\nmoure ".into(), lat: 1, lon: 2 };
        let refused = |answer: Result<i64, Refusal>| assert!(matches!(answer, Err(Refusal::NotAllowed { right: Right::Lore, .. })), "{answer:?}");
        refused(guest.change(add()).wait());
        let town = owner.change(add()).wait().unwrap();
        assert_eq!(guest.ask(ReadLore).wait().unwrap().notes[0].name, "Vall moure");

        owner.change(ChangeAccount::SetRights { user: alice, rights: Some(Rights::NONE.with(Right::Lore, true)) }).wait().unwrap();
        let of_town = AddLoreDocuments { note: Some(town), documents: vec![("History".into(), "Salt.".into()), ("Economy".into(), "Boats.".into())] };
        let documents = guest.change(of_town.clone()).wait().unwrap();
        assert!(matches!(guest.change(AddLoreDocuments { note: Some(99), ..of_town }).wait(), Err(Refusal::Failed(_))));
        assert!(matches!(guest.change(AddLoreDocuments { note: None, documents: vec![("Long".into(), "a".repeat(LARGEST))] }).wait(), Err(Refusal::Failed(_))));
        guest.change(AddLoreDocuments { note: None, documents: vec![("Peoples".into(), "Two.".into())] }).wait().unwrap();
        let written = owner.ask(ReadLoreNote { note: town }).wait().unwrap().unwrap();
        assert_eq!((written.author.as_str(), written.documents[0].author.as_str(), written.documents[1].id), ("mvan", "alice", documents[1]));
        let texts = |what| owner.ask(ReadLoreTexts { what }).wait().unwrap().into_iter().map(|text| (text.note, text.title)).collect::<Vec<_>>();
        assert_eq!(texts(LoreToExport::All), [(None, "Peoples".into()), (Some("Vall moure".to_string()), "History".to_string()), (Some("Vall moure".into()), "Economy".into())]);

        guest.change(RemoveLore { what: LoreId::Note(town), is_removed: true }).wait().unwrap();
        let lore = owner.ask(ReadLore).wait().unwrap();
        assert_eq!((lore.notes.len(), lore.removed.len(), lore.world_documents.len(), texts(LoreToExport::All).len()), (0, 1, 1, 1));
    }
}
