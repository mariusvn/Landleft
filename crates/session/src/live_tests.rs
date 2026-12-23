//! Several people on the same documents, each with a window of their own, in memory.

use crate::{ChangeAccount, DocumentKey, Documents, Host, Identity, LoreValue, News, Session};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::{Base, NewUser, NewWorld, Right, Rights, Role, World};

/// The same numbers at each run.
pub(crate) struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
}

pub(crate) struct Test {
    pub path: PathBuf,
    /// Of alice and bob.
    pub accounts: [i64; 2],
    pub note: DocumentKey,
    pub text: DocumentKey,
    // deleted last: Windows keeps the files that are open
    _directory: tempfile::TempDir,
}

impl Test {
    /// A world with two members, a note and its document.
    pub fn new() -> (Test, Arc<Host>) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("w.landleft");
        let world = World::create(&path, &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let accounts = ["alice", "bob"].map(|name| edit.add_user(&NewUser { name, role: Role::Editor, password: None }).unwrap());
        let note = edit.add_lore_note(1, "town", "Bréval", 435_000_000, 38_000_000).unwrap();
        let text = edit.add_lore_document(1, Some(note), "History", "Une ville 🏰 au bord de l'eau.").unwrap();
        edit.commit().unwrap();
        let host = Host::open(Arc::new(world)).unwrap();
        (Test { path, accounts, note: DocumentKey::Note(note), text: DocumentKey::Text(text), _directory: directory }, host)
    }
}

/// A window with documents that stay shown.
pub(crate) struct Window {
    pub session: Session,
    pub documents: Documents,
    shown: Vec<DocumentKey>,
    pub news: Vec<News>,
}

impl Window {
    pub fn new(host: &Arc<Host>, identity: Identity, shown: &[&DocumentKey]) -> Window {
        let mut window = Window::of(Session::Here(host.join(identity, || ())), shown);
        window.until(|window| window.is_open());
        window
    }

    pub fn of(session: Session, shown: &[&DocumentKey]) -> Window {
        Window { session, documents: Documents::default(), shown: shown.iter().map(|&key| key.clone()).collect(), news: vec![] }
    }

    pub fn is_open(&mut self) -> bool {
        let documents = &mut self.documents;
        // all of them, also when the first one is not there yet
        self.shown.iter().filter(|key| documents.open(key).is_none()).count() == 0
    }

    pub fn frame(&mut self) {
        for news in self.session.news() {
            self.news.extend(self.documents.came(news));
        }
        self.is_open();
        self.documents.outgoing().into_iter().for_each(|say| self.session.say(say));
    }

    fn until(&mut self, is_done: impl Fn(&mut Window) -> bool) {
        let since = Instant::now();
        loop {
            self.frame();
            if is_done(self) {
                return;
            }
            assert!(since.elapsed() < Duration::from_secs(20), "it never comes");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Replaces characters of the text, as a field does.
    pub fn write(&mut self, key: &DocumentKey, at: usize, length: usize, words: &str) {
        let copy = self.documents.open(key).unwrap();
        let field = copy.field();
        let byte = |character: usize| field.char_indices().nth(character).map_or(field.len(), |(at, _)| at);
        let place = byte(at)..byte(at + length);
        field.replace_range(place, words);
        copy.typed(at + words.chars().count());
    }

    pub fn text(&mut self, key: &DocumentKey) -> String {
        self.documents.open(key).unwrap().text().to_string()
    }

    pub fn entries(&mut self, key: &DocumentKey) -> BTreeMap<String, String> {
        self.documents.open(key).unwrap().entries().clone()
    }

    /// Anything somebody may do to the note and its document.
    pub fn act(&mut self, dice: &mut Dice, step: i32, test: &Test) {
        let pieces = ["é", "ville ", "🏰", "\n", "Église Saint-Rémi", "a", "— ", "œuvre"];
        match dice.roll(12) {
            // what is typed leaves late, and what comes is seen late
            0..4 => self.frame(),
            4..9 => {
                let length = self.text(&test.text).chars().count();
                let (at, words) = (dice.roll(length + 1), pieces[dice.roll(pieces.len())]);
                let removed = if dice.roll(3) == 0 { dice.roll(6) } else { 0 };
                self.write(&test.text, at, removed, if removed > 0 && dice.roll(2) == 0 { "" } else { words });
            }
            9 => {
                let copy = self.documents.open(&test.note).unwrap();
                copy.edit_note(|note| match dice.roll(4) {
                    0 => note.name = format!("Bréval {step}"),
                    1 => (note.lat, note.lon) = (step, -step),
                    2 => drop(note.properties.insert("population".into(), LoreValue::Text(step.to_string()))),
                    _ => drop(note.properties.remove("population")),
                });
            }
            10 => drop(self.documents.undo(None)),
            _ => drop(self.documents.redo([None, Some(&test.text)][dice.roll(2)])),
        }
    }
}

fn settle(windows: &mut [Window]) {
    windows.iter_mut().for_each(|window| window.until(|window| window.documents.unsafe_changes() == 0));
    // what the others wrote was told before it was written to the file
    windows.iter_mut().for_each(Window::frame);
}

#[test]
fn everybody_ends_with_the_same() {
    let mut dice = Dice(20_261_223);
    for round in 0..6 {
        let (test, host) = Test::new();
        let both = [&test.note, &test.text];
        // alice has two windows
        let people = [Identity::Here, Identity::Account(test.accounts[0]), Identity::Account(test.accounts[1]), Identity::Account(test.accounts[0])];
        let mut windows: Vec<Window> = people.into_iter().map(|identity| Window::new(&host, identity, &both)).collect();
        for step in 0..1200 {
            let who = dice.roll(windows.len());
            windows[who].act(&mut dice, step, &test);
        }
        settle(&mut windows);
        let (text, entries) = (windows[0].text(&test.text), windows[0].entries(&test.note));
        for window in &mut windows {
            assert_eq!((window.text(&test.text), window.entries(&test.note)), (text.clone(), entries.clone()), "round {round}");
            assert_eq!(*window.documents.open(&test.text).unwrap().field(), text);
            assert!(window.news.iter().all(|news| !matches!(news, News::Refused { .. })) && window.documents.take_unsent().is_empty(), "{:?}", window.news);
        }
        let note = windows[0].documents.open(&test.note).unwrap().note();
        drop((windows, host));

        let world = World::open(&test.path).unwrap();
        let snapshot = world.read().unwrap();
        let (DocumentKey::Note(note_id), DocumentKey::Text(text_id)) = (&test.note, &test.text) else { panic!() };
        assert_eq!(snapshot.lore_document(*text_id).unwrap().unwrap().1, text);
        let kept = snapshot.lore_note(*note_id).unwrap().unwrap();
        let population = note.properties.get("population").map(|value| if let LoreValue::Text(text) = value { text.clone() } else { panic!() });
        assert_eq!((kept.note.name, kept.note.lat, kept.note.lon, kept.properties.first().map(|property| property.value.clone())), (note.name, note.lat, note.lon, population));
        let authors: Vec<i64> = snapshot.lore_versions(*text_id).unwrap().iter().map(|version| version.user).collect();
        assert!([1, test.accounts[0], test.accounts[1]].iter().all(|user| authors.contains(user)), "each has a version: {authors:?}");
    }
}

#[test]
fn words_of_others_do_not_move_the_cursor() {
    let (test, host) = Test::new();
    let key = &test.text;
    let [mut alice, mut bob] = test.accounts.map(|account| Window::new(&host, Identity::Account(account), &[key]));
    // after "ville 🏰"
    alice.documents.open(key).unwrap().set_cursor(Some(11));
    alice.frame();
    bob.until(|bob| !bob.documents.open(key).unwrap().cursors().is_empty());
    bob.write(key, 0, 3, "La 🏰 ");
    assert_eq!(bob.documents.open(key).unwrap().cursors(), [("alice".to_string(), 13)], "after the same word");
    bob.frame();
    alice.until(|alice| alice.text(key).starts_with("La"));
    let copy = alice.documents.open(key).unwrap();
    assert_eq!(copy.take_moves().into_iter().fold(11, |cursor, by| by.follow(cursor)), 13);
    assert_eq!(copy.text().chars().take(13).collect::<String>(), "La 🏰  ville 🏰");

    // each takes back what they did, never what the other did
    alice.write(key, 13, 0, " ancienne");
    alice.frame();
    bob.until(|bob| bob.text(key).contains("ancienne"));
    assert_eq!(bob.documents.undo(None).as_ref(), Some(key));
    assert_eq!(bob.text(key), "Une ville 🏰 ancienne au bord de l'eau.");
    drop(alice);
    bob.until(|bob| bob.documents.open(key).unwrap().cursors().is_empty());
}

#[test]
fn a_right_that_is_taken_away_stops_the_next_letter() {
    let (test, host) = Test::new();
    let key = &test.text;
    let owner = host.join(Identity::Here, || ());
    let mut alice = Window::new(&host, Identity::Account(test.accounts[0]), &[key]);
    alice.write(key, 0, 0, "Before. ");
    alice.until(|alice| alice.documents.unsafe_changes() == 0);
    let rights = Rights::NEW.with(Right::Lore, false);
    owner.change(ChangeAccount::SetRights { user: test.accounts[0], rights: Some(rights) }).wait().unwrap();
    alice.write(key, 0, 0, "After. ");
    alice.until(|alice| alice.news.iter().any(|news| matches!(news, News::Refused { .. })) && alice.text(key).starts_with("Before. "));
    let unsent = alice.documents.take_unsent();
    assert_eq!(unsent.iter().map(|unsent| unsent.words.as_str()).collect::<Vec<_>>(), ["After. "]);
    assert!(alice.news.iter().any(|news| matches!(news, News::Account(myself) if myself.rights == rights)), "{:?}", alice.news);
    // looking goes on, and so does writing once it is allowed again
    owner.change(ChangeAccount::SetRights { user: test.accounts[0], rights: Some(Rights::NEW) }).wait().unwrap();
    alice.write(key, 0, 0, "Again. ");
    alice.until(|alice| alice.documents.unsafe_changes() == 0);
    assert!(alice.text(key).starts_with("Again. Before. "));
}

#[test]
fn a_cut_loses_nothing() {
    let (test, host) = Test::new();
    let key = &test.text;
    let mut bob = Window::new(&host, Identity::Account(test.accounts[1]), &[key]);
    let mut alice = Window::new(&host, Identity::Account(test.accounts[0]), &[key]);
    alice.write(key, 0, 0, "One. ");
    alice.frame();
    // what she says no longer arrives, and bob goes on
    alice.write(key, 5, 0, "Two. ");
    drop(alice.documents.outgoing());
    bob.write(key, 0, 0, "Bob. ");
    bob.until(|bob| bob.documents.unsafe_changes() == 0);
    let come_back = |alice: &mut Window, host: &Arc<Host>| {
        alice.session = Session::Here(host.join(Identity::Account(test.accounts[0]), || ()));
        alice.documents.start_again();
        alice.until(|alice| alice.documents.unsafe_changes() == 0);
    };
    come_back(&mut alice, &host);
    let text = alice.text(key);
    assert!(["One. ", "Two. ", "Bob. "].iter().all(|words| text.matches(words).count() == 1), "{text}");
    assert!(alice.documents.take_unsent().is_empty());
    bob.until(|bob| bob.text(key) == text);

    // the host starts again: the document is another one, and what did not arrive is given back
    alice.write(key, 0, 0, "Three. ");
    drop(alice.documents.outgoing());
    let Window { session, documents, shown, news } = alice;
    drop((session, bob, host));
    let host = Host::open(Arc::new(World::open(&test.path).unwrap())).unwrap();
    let session = Session::Here(host.join(Identity::Account(test.accounts[0]), || ()));
    let mut alice = Window { session, documents, shown, news };
    come_back(&mut alice, &host);
    assert_eq!(alice.text(key), text);
    let unsent = alice.documents.take_unsent();
    assert_eq!((unsent.len(), unsent[0].words.as_str()), (1, "Three. "));
}

#[test]
fn a_long_document_goes_on_after_a_cut() {
    let (test, host) = Test::new();
    let key = &test.text;
    let [mut alice, mut bob] = test.accounts.map(|account| Window::new(&host, Identity::Account(account), &[key]));
    alice.write(key, 0, 0, &"Une longue histoire 🏰. ".repeat(3000));
    alice.until(|alice| alice.documents.unsafe_changes() == 0);
    bob.until(|bob| bob.text(key).starts_with("Une longue"));
    alice.documents.open(key).unwrap().end_step();
    // what she says no longer arrives
    alice.write(key, 0, 0, "One. ");
    drop(alice.documents.outgoing());
    bob.write(key, 0, 3, "Bob. ");
    bob.until(|bob| bob.documents.unsafe_changes() == 0);
    alice.session = Session::Here(host.join(Identity::Account(test.accounts[0]), || ()));
    alice.documents.start_again();
    // she goes on while the document opens again
    alice.write(key, 5, 0, "Two. ");
    alice.frame();
    alice.write(key, 10, 0, "Three. ");
    alice.until(|alice| alice.documents.unsafe_changes() == 0);
    let text = alice.text(key);
    assert!(["One. Two. Three. ", "Bob. "].iter().all(|words| text.matches(words).count() == 1), "{:?}", text.chars().take(80).collect::<String>());
    assert!(alice.documents.take_unsent().is_empty() && alice.news.iter().all(|news| !matches!(news, News::Refused { .. })));
    bob.until(|bob| bob.text(key) == text);
    assert_eq!(alice.documents.undo(None).as_ref(), Some(key));
    assert!(!alice.text(key).contains("Three. "));
}

#[test]
fn a_document_that_everybody_closed_is_let_go() {
    let (test, host) = Test::new();
    let key = &test.text;
    let [mut alice, mut bob] = test.accounts.map(|account| Window::new(&host, Identity::Account(account), &[key]));
    let number = |window: &mut Window| window.documents.open(key).unwrap().number();
    let close = |window: &mut Window| {
        window.shown.clear();
        (0..3).for_each(|_| window.frame());
    };
    let open = |window: &mut Window| {
        window.shown.push(key.clone());
        window.until(|window| window.is_open());
    };
    let first = number(&mut alice);
    close(&mut bob);
    open(&mut bob);
    assert_eq!(number(&mut bob), first, "alice still has it");
    close(&mut bob);
    close(&mut alice);
    open(&mut bob);
    let second = number(&mut bob);
    assert_ne!(second, first);
    // whoever is cut may come back
    drop(bob);
    open(&mut alice);
    assert_eq!(number(&mut alice), second);
}

#[test]
fn undo_follows_what_was_done() {
    let (test, host) = Test::new();
    let (note, text) = (&test.note, &test.text);
    let mut window = Window::new(&host, Identity::Here, &[note, text]);
    // a note that is dragged is one step
    for lat in 1..20 {
        window.documents.open(note).unwrap().edit_note(|note| note.lat = lat);
        window.frame();
    }
    window.documents.open(note).unwrap().end_step();
    window.write(text, 0, 0, "a");
    window.write(text, 1, 0, "b");
    window.documents.open(note).unwrap().edit_note(|note| note.name = "Orsan".into());
    // the panels are closed, but what was done can still be taken back
    window.shown.clear();
    (0..3).for_each(|_| window.frame());
    assert_eq!((window.documents.undo_steps(None), window.documents.undo_steps(Some(text))), (3, 1));
    let undone: Vec<_> = (0..4).map(|_| window.documents.undo(None)).collect();
    assert_eq!(undone, [Some(note.clone()), Some(text.clone()), Some(note.clone()), None]);
    let now = window.documents.open(note).unwrap().note();
    assert_eq!((now.name.as_str(), now.lat, window.documents.redo_steps(None)), ("Bréval", 435_000_000, 3));
    assert_eq!(window.documents.redo(None).as_ref(), Some(note));
    assert_eq!(window.documents.open(note).unwrap().note().lat, 19);
    // something new: what was undone elsewhere does not come back
    window.documents.open(note).unwrap().edit_note(|note| note.kind = "village".into());
    assert_eq!(window.documents.undo(None).as_ref(), Some(note));
    assert_eq!((window.documents.redo_steps(None), window.text(text).as_str()), (1, "Une ville 🏰 au bord de l'eau."));
}
