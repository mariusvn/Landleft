//! The copy a window has of a live document: it shows its own changes at once, sends them, and receives those of others.

use crate::content::{LiveNote, LiveText};
use crate::live::{Again, Cursor, DocumentKey, Opened, Say, Spot};
use crate::shape::{encoded, value_text, Content, Shape};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::Millis;
use yrs::types::{Delta, EntryChange};
use yrs::undo::UndoManager;
use yrs::{Assoc, ClientID, IndexedSequence, Map, Observable, StickyIndex, Subscription, Text, Transact, TransactionMut, ID};

/// Letters typed after a longer pause are another step of undo.
const ONE_STEP: Duration = Duration::from_secs(1);

/// A change of the text that somebody else made. In characters, as egui counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Move {
    pub at: usize,
    pub removed: usize,
    pub came: usize,
}

impl Move {
    /// Where a cursor is afterwards, so that it stays between the same words.
    pub fn follow(self, cursor: usize) -> usize {
        if cursor <= self.at { cursor } else { cursor.max(self.at + self.removed) - self.removed + self.came * usize::from(cursor >= self.at + self.removed) }
    }
}

/// Something typed in this window that the host did not take, to be shown to whoever wrote it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unsent {
    pub document: DocumentKey,
    /// Of the document, or the name of the note or of the style.
    pub title: String,
    pub at: Millis,
    /// The name of the value, as in `LiveCopy::entries`. None: words of the text, or all of a style as it was in this window.
    pub entry: Option<String>,
    pub words: String,
    /// The text as it was in this window, these words included. Empty for a value.
    pub whole: String,
}

/// Not in the world file yet, as far as this window knows.
struct Waiting {
    change: u64,
    update: Arc<[u8]>,
    is_apart: bool,
    at: Millis,
    words: Vec<(Option<String>, String)>,
}

/// What `yrs` says of the change it has just made.
#[derive(Default)]
struct Heard {
    update: Vec<Vec<u8>>,
    text: Vec<Piece>,
    entries: Vec<(String, Option<String>)>,
}

/// Along the text, in units of UTF-16.
enum Piece {
    Stays(usize),
    Leaves(usize),
    Comes(String),
}

/// What the next change must be about to be part of the same step of undo.
enum Step {
    /// Letters around this byte.
    Letters(usize, Instant),
    Entries(BTreeSet<String>),
    /// The same, or only some of them.
    Among(BTreeSet<String>),
}

pub struct LiveCopy {
    document: DocumentKey,
    number: u64,
    author: u64,
    shape: Shape,
    undo: UndoManager<()>,
    heard: Rc<RefCell<Heard>>,
    listening: Vec<Subscription>,
    /// What the document holds.
    text: String,
    entries: BTreeMap<String, String>,
    /// `text`, until something is typed in the window.
    field: String,
    moves: Vec<Move>,
    changes: u64,
    waiting: VecDeque<Waiting>,
    outgoing: Vec<Say>,
    step: Option<Step>,
    /// The host takes nothing more: the document is being opened again.
    is_refused: bool,
    /// Something changed in `entries` since `take_is_read_again`.
    is_read_again: bool,
    /// The last time something was changed here, since `take_is_changed`.
    changed_at: Option<Instant>,
    cursor: Option<usize>,
    sent_spot: Option<Spot>,
    is_cursor_old: bool,
    others: BTreeMap<u64, Cursor>,
}

fn units(text: &str) -> usize {
    // each character has one byte that is not a continuation, and counts twice if it takes four
    text.bytes().filter(|&byte| byte & 0xc0 != 0x80).count() + text.bytes().filter(|&byte| byte >= 0xf0).count()
}

/// How many bytes these units take, up to the end of a character.
fn bytes_of_units(text: &str, units: usize) -> usize {
    let mut left = units;
    for (at, letter) in text.char_indices() {
        if left == 0 {
            return at;
        }
        left = left.saturating_sub(letter.len_utf16());
    }
    text.len()
}

fn characters(text: &str) -> usize {
    text.bytes().filter(|&byte| byte & 0xc0 != 0x80).count()
}

fn byte_at(text: &str, character: usize) -> usize {
    text.char_indices().nth(character).map_or(text.len(), |(at, _)| at)
}

/// What changed between two texts, as one piece: where it begins, where it ended and where it ends, in bytes. What was typed ends at
/// the cursor: without it, a space typed before another one could be either. None: they are the same.
fn difference(before: &str, after: &str, cursor: usize) -> Option<(usize, usize, usize)> {
    if before == after {
        return None;
    }
    let (old, new) = (before.as_bytes(), after.as_bytes());
    let mut same_end = old.iter().rev().zip(new[cursor.min(new.len())..].iter().rev()).take_while(|(a, b)| a == b).count();
    while !before.is_char_boundary(old.len() - same_end) {
        same_end -= 1;
    }
    let (old_end, new_end) = (old.len() - same_end, new.len() - same_end);
    let mut start = old[..old_end].iter().zip(&new[..new_end]).take_while(|(a, b)| a == b).count();
    while !before.is_char_boundary(start) || !after.is_char_boundary(start) {
        start -= 1;
    }
    Some((start, old_end, new_end))
}

/// The long part of a copy, which can be made on another thread.
pub(crate) struct ReadCopy {
    shape: Shape,
    content: Content,
}

impl ReadCopy {
    /// None: what came cannot be read.
    pub fn new(opened: &Opened) -> Option<ReadCopy> {
        let read = || {
            let shape = Shape::new(opened.author);
            let is_read = shape.apply(&opened.state);
            is_read.then(|| ReadCopy { content: shape.content(), shape })
        };
        // a host can send anything
        catch_unwind(AssertUnwindSafe(read)).ok().flatten()
    }
}

/// Takes back what `author` does, and nothing else.
fn undo_of(shape: &Shape, author: u64) -> UndoManager<()> {
    // `begin_step` alone says where a step ends, whatever the clock
    let options: yrs::undo::Options<()> = yrs::undo::Options { capture_timeout_millis: u64::MAX, timestamp: Arc::new(|| 1u64), ..Default::default() };
    let mut undo = UndoManager::with_options(&shape.doc, options);
    undo.expand_scope(&shape.text);
    undo.expand_scope(&shape.entries);
    undo.include_origin(author);
    undo
}

impl LiveCopy {
    /// None: `yrs` does not let it be followed. `read`: made from this `opened`.
    pub(crate) fn new(document: DocumentKey, opened: &Opened, read: ReadCopy) -> Option<LiveCopy> {
        let ReadCopy { shape, content: Content { text, entries } } = read;
        let heard: Rc<RefCell<Heard>> = Rc::default();
        let listening = {
            let [of_updates, of_text, of_entries] = [heard.clone(), heard.clone(), heard.clone()];
            let updates = shape.doc.observe_update_v1(move |_, event| of_updates.borrow_mut().update.push(event.update.clone())).ok()?;
            let texts = shape.text.observe(move |transaction, event| {
                let pieces = event.delta(transaction).iter().map(|delta| match delta {
                    Delta::Retain(length, _) => Piece::Stays(*length as usize),
                    Delta::Deleted(length) => Piece::Leaves(*length as usize),
                    Delta::Inserted(value, _) => Piece::Comes(value_text(value).unwrap_or_default()),
                });
                of_text.borrow_mut().text.extend(pieces);
            });
            let values = shape.entries.observe(move |transaction, event| {
                let changed = event.keys(transaction).iter().map(|(name, change)| {
                    let value = match change {
                        EntryChange::Inserted(value) | EntryChange::Updated(_, value) => value_text(value),
                        EntryChange::Removed(_) => None,
                    };
                    (name.to_string(), value)
                });
                of_entries.borrow_mut().entries.extend(changed);
            });
            vec![updates, texts, values]
        };
        let undo = undo_of(&shape, opened.author);
        Some(LiveCopy {
            document,
            number: opened.number,
            author: opened.author,
            shape,
            undo,
            heard,
            listening,
            field: text.clone(),
            text,
            entries,
            moves: Vec::new(),
            changes: opened.changes,
            waiting: VecDeque::new(),
            outgoing: Vec::new(),
            step: None,
            is_refused: false,
            is_read_again: true,
            changed_at: None,
            cursor: None,
            sent_spot: None,
            is_cursor_old: false,
            others: BTreeMap::new(),
        })
    }

    // ---------------- the text ----------------

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The same, for a field to write in. `typed` must be called after each change of it.
    pub fn field(&mut self) -> &mut String {
        &mut self.field
    }

    /// `cursor`: where it is in the field now, in characters.
    pub fn typed(&mut self, cursor: usize) {
        self.replace(byte_at(&self.field, cursor), None);
    }

    /// An older version comes back, as a version of its own.
    pub fn take_back(&mut self, title: &str, text: &str) {
        self.field = text.into();
        self.end_step();
        self.replace(0, Some(title));
        self.end_step();
    }

    /// Makes the text what `field` is. `title`: that of the version it is taken from.
    fn replace(&mut self, cursor: usize, title: Option<&str>) {
        let changed = difference(&self.text, &self.field, cursor);
        let title = title.filter(|title| *title != self.about().title).map(|title| {
            let about = self.about();
            self.with(&about.entries(), &LiveText { title: title.into(), ..about }.entries())
        });
        if self.is_refused || changed.is_none() && title.is_none() {
            self.field.clone_from(&self.text);
            return;
        }
        let (start, old_end, new_end) = changed.unwrap_or_default();
        let came = self.field[start..new_end].to_string();
        let (at, length) = (units(&self.text[..start]) as u32, units(&self.text[start..old_end]) as u32);
        let goes_on = matches!(self.step, Some(Step::Letters(last, when)) if (start..=old_end).contains(&last) && when.elapsed() < ONE_STEP);
        self.begin_step(goes_on, Step::Letters(new_end, Instant::now()));
        let words = if came.is_empty() { Vec::new() } else { vec![(None, came.clone())] };
        let before = self.entries.clone();
        self.change(title.is_some(), words, |shape, transaction| {
            if length > 0 {
                shape.text.remove_range(transaction, at, length);
            }
            if !came.is_empty() {
                shape.text.insert(transaction, at, &came);
            }
            if let Some(entries) = &title {
                put(shape, transaction, &before, entries);
            }
        });
    }

    /// What others did to the text since the last call, one after the other: the cursor of the field must follow each of them.
    pub fn take_moves(&mut self) -> Vec<Move> {
        std::mem::take(&mut self.moves)
    }

    /// Where the cursor is in the text, in characters, for the others. None: nobody writes here any more.
    pub fn set_cursor(&mut self, cursor: Option<usize>) {
        if self.cursor != cursor {
            (self.cursor, self.is_cursor_old) = (cursor, true);
        }
    }

    /// Those of the others: a name, and where, in characters.
    pub fn cursors(&self) -> Vec<(String, usize)> {
        if self.others.is_empty() {
            return Vec::new();
        }
        let transaction = self.shape.doc.transact();
        let place = |spot: Spot| match spot.after {
            None => Some(0),
            Some((author, rank)) => {
                let found = StickyIndex::from_id(ID::new(ClientID::new(author), rank), Assoc::Before).get_offset(&transaction)?;
                Some(characters(&self.text[..bytes_of_units(&self.text, found.index as usize)]))
            }
        };
        self.others.values().filter_map(|cursor| Some((cursor.name.clone(), place(cursor.spot?)?))).collect()
    }

    // ---------------- names and values ----------------

    pub fn entries(&self) -> &BTreeMap<String, String> {
        &self.entries
    }

    /// Changes those that differ, and touches no other. As long as the same ones change, it is one step of undo: see `end_step`.
    pub fn set_entries(&mut self, after: &BTreeMap<String, String>) {
        let names: BTreeSet<String> = self.entries.keys().chain(after.keys()).filter(|name| self.entries.get(*name) != after.get(*name)).cloned().collect();
        if names.is_empty() || self.is_refused {
            return;
        }
        let words = names.iter().filter_map(|name| Some((Some(name.clone()), after.get(name)?.clone()))).collect();
        let goes_on = match &self.step {
            Some(Step::Entries(last)) => *last == names,
            Some(Step::Among(last)) => names.is_subset(last),
            _ => false,
        };
        self.begin_step(goes_on, Step::Entries(names));
        let before = self.entries.clone();
        self.change(false, words, |shape, transaction| put(shape, transaction, &before, after));
    }

    /// Changes some of them only; None takes one away. `goes_on`: in the same step of undo as the last change. False: nothing was
    /// different.
    pub fn change_entries(&mut self, mut changes: BTreeMap<String, Option<String>>, goes_on: bool) -> bool {
        changes.retain(|name, value| self.entries.get(name) != value.as_ref());
        if changes.is_empty() || self.is_refused {
            return false;
        }
        self.begin_step(goes_on, Step::Entries(changes.keys().cloned().collect()));
        let words = changes.iter().filter_map(|(name, value)| Some((Some(name.clone()), value.clone()?))).collect();
        self.change(false, words, |shape, transaction| {
            for (name, value) in &changes {
                if let Some(value) = value {
                    shape.entries.insert(transaction, name.as_str(), value.as_str());
                } else {
                    shape.entries.remove(transaction, name);
                }
            }
        });
        true
    }

    /// Whether others, or undo, changed names and values since the last call: whoever keeps something made of them makes it again. Also
    /// true the first time.
    pub fn take_is_read_again(&mut self) -> bool {
        std::mem::take(&mut self.is_read_again)
    }

    /// What a `DocumentKey::Note` holds.
    pub fn note(&self) -> LiveNote {
        LiveNote::of(&self.entries)
    }

    pub fn edit_note(&mut self, change: impl FnOnce(&mut LiveNote)) {
        let mut note = self.note();
        let before = note.entries();
        change(&mut note);
        self.set_entries(&self.with(&before, &note.entries()));
    }

    /// What goes with the text of a `DocumentKey::Text`.
    pub fn about(&self) -> LiveText {
        LiveText::of(&self.entries)
    }

    pub fn edit_about(&mut self, change: impl FnOnce(&mut LiveText)) {
        let mut about = self.about();
        let before = about.entries();
        change(&mut about);
        self.set_entries(&self.with(&before, &about.entries()));
    }

    /// All entries, with this change. What this program does not know, which a later one may have written, stays as it is.
    fn with(&self, before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut entries = self.entries.clone();
        entries.retain(|name, _| !before.contains_key(name) || after.contains_key(name));
        entries.extend(after.iter().filter(|(name, value)| before.get(*name) != Some(value)).map(|(name, value)| (name.clone(), value.clone())));
        entries
    }

    // ---------------- undo ----------------

    /// What comes next is another step of undo: the mouse was released, the field was left.
    pub fn end_step(&mut self) {
        self.step = None;
    }

    /// A change to only some of the names of the last one goes on with it: a first letter also makes what it is written in.
    pub(crate) fn widen_step(&mut self) {
        if let Some(Step::Entries(names)) = self.step.take() {
            self.step = Some(Step::Among(names));
        }
    }

    fn begin_step(&mut self, goes_on: bool, step: Step) {
        if !goes_on {
            self.undo.reset();
        }
        self.step = Some(step);
    }

    /// How many steps can be undone, and redone.
    pub(crate) fn steps(&self) -> (usize, usize) {
        if self.is_refused { (0, 0) } else { (self.undo.undo_stack().len(), self.undo.redo_stack().len()) }
    }

    /// False: nothing of it was left to take back.
    pub(crate) fn step_back(&mut self, is_redo: bool) -> bool {
        if self.is_refused {
            return false;
        }
        let is_done = if is_redo { self.undo.redo_blocking() } else { self.undo.undo_blocking() };
        self.undo.reset();
        self.step = None;
        self.send(false, Vec::new());
        self.hear(true);
        is_done
    }

    pub(crate) fn forget_steps(&mut self) {
        self.undo.clear();
    }

    /// Whether something was changed here since the last call, but for undo.
    pub(crate) fn take_is_changed(&mut self) -> bool {
        self.changed_at.take().is_some()
    }

    pub(crate) fn changed_at(&self) -> Option<Instant> {
        self.changed_at
    }

    // ---------------- to and from the host ----------------

    fn change(&mut self, is_apart: bool, words: Vec<(Option<String>, String)>, change: impl FnOnce(&Shape, &mut TransactionMut)) {
        change(&self.shape, &mut self.shape.doc.transact_mut_with(self.author));
        self.changed_at = Some(Instant::now());
        self.send(is_apart, words);
        self.hear(false);
    }

    fn send(&mut self, is_apart: bool, mut words: Vec<(Option<String>, String)>) {
        let updates = std::mem::take(&mut self.heard.borrow_mut().update);
        for update in updates {
            self.changes += 1;
            let waiting = Waiting { change: self.changes, update: update.into(), is_apart, at: store::now(), words: std::mem::take(&mut words) };
            let say = self.say(&waiting);
            self.outgoing.push(say);
            self.waiting.push_back(waiting);
        }
    }

    fn say(&self, waiting: &Waiting) -> Say {
        Say::Change { document: self.document.clone(), number: self.number, change: waiting.change, update: waiting.update.clone(), is_apart: waiting.is_apart }
    }

    /// Does to `text` and `entries` what was done to the document. `is_from_afar`: the cursor of the field does not know of it.
    fn hear(&mut self, is_from_afar: bool) {
        let Heard { update: _, text, entries } = std::mem::take(&mut *self.heard.borrow_mut());
        self.is_read_again |= is_from_afar && !entries.is_empty();
        for (name, value) in entries {
            match value {
                Some(value) => drop(self.entries.insert(name, value)),
                None => drop(self.entries.remove(&name)),
            }
        }
        if text.is_empty() {
            return;
        }
        let mut at = 0;
        for piece in text {
            let (removed, came) = match piece {
                Piece::Stays(length) => {
                    at += bytes_of_units(&self.text[at..], length);
                    continue;
                }
                Piece::Leaves(length) => (bytes_of_units(&self.text[at..], length), String::new()),
                Piece::Comes(words) => (0, words),
            };
            if is_from_afar {
                self.moves.push(Move { at: characters(&self.text[..at]), removed: characters(&self.text[at..at + removed]), came: characters(&came) });
            }
            self.text.replace_range(at..at + removed, &came);
            at += came.len();
        }
        self.field.clone_from(&self.text);
        self.is_cursor_old = true;
    }

    /// False: it cannot be read, and the document must be opened again.
    pub(crate) fn came(&mut self, update: &[u8]) -> bool {
        let come = || {
            let is_read = self.shape.apply(update);
            // ours alone are sent
            self.heard.borrow_mut().update.clear();
            self.hear(true);
            is_read
        };
        catch_unwind(AssertUnwindSafe(come)).unwrap_or_else(|_| {
            self.give_up();
            false
        })
    }

    /// After a panic of `yrs`, its document stays locked: to use it again, or only to drop it, would never end or panic again.
    fn give_up(&mut self) {
        self.is_refused = true;
        self.outgoing.clear();
        let shape = Shape::new(self.author);
        let undo = undo_of(&shape, self.author);
        std::mem::forget((std::mem::replace(&mut self.undo, undo), std::mem::replace(&mut self.shape, shape), std::mem::take(&mut self.listening)));
    }

    pub(crate) fn number(&self) -> u64 {
        self.number
    }

    pub(crate) fn author(&self) -> u64 {
        self.author
    }

    pub(crate) fn again(&self) -> Option<Again> {
        (!self.is_refused).then_some(Again { number: self.number, author: self.author })
    }

    /// What this copy holds, for `missing`. None: it cannot go on, the document was made again meanwhile.
    pub(crate) fn known_of(&self, opened: &Opened) -> Option<Vec<u8>> {
        self.is_of(opened).then(|| encoded(&self.shape.known()))
    }

    fn is_of(&self, opened: &Opened) -> bool {
        !self.is_refused && (self.number, self.author) == (opened.number, opened.author)
    }

    /// After a cut. `missing`: what this copy lacks of the state, or all of it. False: it cannot go on.
    pub(crate) fn go_on(&mut self, opened: &Opened, missing: &[u8]) -> bool {
        if !self.is_of(opened) || !self.came(missing) {
            return false;
        }
        self.outgoing = self.waiting.iter().filter(|waiting| waiting.change > opened.changes).map(|waiting| self.say(waiting)).collect();
        (self.sent_spot, self.is_cursor_old) = (None, true);
        // those who are still there will say where they are
        self.others.clear();
        true
    }

    /// Up to this change.
    pub(crate) fn are_safe(&mut self, changes: u64) {
        while self.waiting.front().is_some_and(|waiting| waiting.change <= changes) {
            self.waiting.pop_front();
        }
    }

    pub(crate) fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The host took nothing after this change.
    pub(crate) fn refuse(&mut self, taken: u64) {
        self.are_safe(taken);
        self.is_refused = true;
        self.outgoing.clear();
    }

    /// What only this copy has, once it is given up.
    pub(crate) fn unsent(&self) -> Vec<Unsent> {
        if let DocumentKey::Draft(_) = self.document {
            // its values say nothing to whoever moved a slider
            let of_style = |last: &Waiting| {
                let style = map::Style::from_entries(&self.entries);
                Unsent { document: self.document.clone(), title: style.name.clone(), at: last.at, entry: None, words: style.to_string(), whole: String::new() }
            };
            return self.waiting.back().map(of_style).into_iter().collect();
        }
        let mut unsent: Vec<Unsent> = Vec::new();
        let title = if self.document.has_text() { self.about().title } else { self.note().name };
        for waiting in &self.waiting {
            for (entry, words) in &waiting.words {
                match unsent.iter_mut().find(|other| other.entry == *entry) {
                    // the last value is the one that was wanted; letters go on with those before
                    Some(other) if entry.is_some() => (other.at, other.words) = (waiting.at, words.clone()),
                    Some(other) => {
                        other.at = waiting.at;
                        other.words += words;
                    }
                    None => {
                        let whole = if entry.is_none() { self.text.clone() } else { String::new() };
                        unsent.push(Unsent { document: self.document.clone(), title: title.clone(), at: waiting.at, entry: entry.clone(), words: words.clone(), whole });
                    }
                }
            }
        }
        unsent
    }

    pub(crate) fn move_cursor(&mut self, cursor: Cursor) {
        if cursor.spot.is_some() { drop(self.others.insert(cursor.window, cursor)) } else { drop(self.others.remove(&cursor.window)) }
    }

    pub(crate) fn outgoing(&mut self) -> Vec<Say> {
        if std::mem::take(&mut self.is_cursor_old) && !self.is_refused {
            let spot = self.cursor.and_then(|cursor| {
                let at = units(&self.text[..byte_at(&self.text, cursor)]) as u32;
                let place = self.shape.text.sticky_index(&self.shape.doc.transact(), at, Assoc::Before)?;
                Some(Spot { after: place.id().map(|id| (id.client.get(), id.clock)) })
            });
            if spot != self.sent_spot {
                self.sent_spot = spot;
                self.outgoing.push(Say::Cursor { document: self.document.clone(), number: self.number, spot });
            }
        }
        std::mem::take(&mut self.outgoing)
    }
}

fn put(shape: &Shape, transaction: &mut TransactionMut, before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) {
    for (name, value) in after.iter().filter(|(name, value)| before.get(*name) != Some(value)) {
        shape.entries.insert(transaction, name.as_str(), value.as_str());
    }
    for name in before.keys().filter(|name| !after.contains_key(*name)) {
        shape.entries.remove(transaction, name);
    }
}
