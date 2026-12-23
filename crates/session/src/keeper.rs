//! The host's side of live documents: one thread that holds them, and another one for each writing of the world file. No window ever
//! waits for either, and both sleep when nobody writes.

use crate::check::{added, AUTHORS};
use crate::content::{self, listed, LiveText};
use crate::host::{Accounts, Person};
use crate::live::{Again, Cursor, DocumentKey, News, Opened, Say, Shared, Spot};
use crate::lock;
use crate::right::Refusal;
use crate::shape::{Content, Shape};
use crate::windows::Windows;
use i18n::tr;
use map::Tiles;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::hash::{BuildHasher, RandomState};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::{LoreNote, World};

/// The number of the host among the authors of a document: what the world file held. Windows come after.
const HOST: u64 = 1;
/// From a change to its writing, with all those made meanwhile.
const PAUSE: Duration = Duration::from_millis(500);
/// After a writing that failed.
const LONG_PAUSE: Duration = Duration::from_secs(5);
/// Bytes. A long novel is a quarter of it.
pub(crate) const LARGEST: usize = 4 << 20;
/// Bytes of changes kept beside the state of a document, at least, before a new state is made.
const LEAST_CHANGES: usize = 64 << 10;

pub(crate) fn too_long() -> Refusal {
    Refusal::Failed(tr!("this document is too long").into())
}

enum Order {
    Say(Person, Say),
    /// This window is gone.
    Left(u64),
    /// This document is no longer in the world.
    Forget(DocumentKey),
    Written,
    /// At once. What it holds is dropped once this is done.
    Write(Sender<Infallible>),
    Stop,
}

/// Bytes that wait to be read, for each window.
type Unread = Arc<Mutex<BTreeMap<u64, usize>>>;

fn weight(say: &Say) -> usize {
    let content = if let Say::Change { update, .. } = say { update.len() } else { 0 };
    content + size_of::<Order>()
}

struct Running {
    orders: Sender<Order>,
    thread: JoinHandle<()>,
}

/// Starts its thread with the first document that is opened. Dropped, it writes the last words, then lets the world file go.
pub(crate) struct Keeper {
    world: Arc<World>,
    accounts: Arc<Accounts>,
    windows: Arc<Windows>,
    /// Those of the window and of the server, once they are known.
    tiles: Arc<OnceLock<Weak<Tiles>>>,
    unread: Unread,
    running: Mutex<Option<Running>>,
}

impl Keeper {
    pub fn new(world: Arc<World>, accounts: Arc<Accounts>, windows: Arc<Windows>) -> Keeper {
        Keeper { world, accounts, windows, tiles: Arc::default(), unread: Arc::default(), running: Mutex::default() }
    }

    /// From now on these show the drafts as they change, to those who look at them from elsewhere.
    pub fn follow(&self, tiles: &Arc<Tiles>) {
        let _ = self.tiles.set(Arc::downgrade(tiles));
    }

    pub fn say(&self, person: Person, say: Say) {
        let mut running = lock(&self.running);
        let running = running.get_or_insert_with(|| {
            let (orders, coming) = channel();
            let desk = Desk {
                world: self.world.clone(),
                accounts: self.accounts.clone(),
                windows: self.windows.clone(),
                tiles: self.tiles.clone(),
                unread: self.unread.clone(),
                orders: orders.clone(),
                live: BTreeMap::new(),
                writing: None,
                next_writing: None,
                is_failing: false,
            };
            Running { orders, thread: std::thread::spawn(move || desk.run(coming)) }
        });
        *lock(&self.unread).entry(person.window).or_default() += weight(&say);
        let _ = running.orders.send(Order::Say(person, say));
    }

    /// Bytes of what this window said and that was not read yet.
    pub fn unread(&self, window: u64) -> usize {
        lock(&self.unread).get(&window).copied().unwrap_or_default()
    }

    /// Writes all that was said until now, and tells it. Waits for it, but no longer than this.
    pub fn write_now(&self, patience: Duration) {
        let (working, is_over) = channel();
        self.tell(Order::Write(working));
        let _ = is_over.recv_timeout(patience);
    }

    pub fn left(&self, window: u64) {
        self.tell(Order::Left(window));
    }

    pub fn forget(&self, document: DocumentKey) {
        self.tell(Order::Forget(document));
    }

    /// Nothing is open as long as it does not run.
    fn tell(&self, order: Order) {
        if let Some(running) = &*lock(&self.running) {
            let _ = running.orders.send(order);
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        if let Some(running) = lock(&self.running).take() {
            let _ = running.orders.send(Order::Stop);
            let _ = running.thread.join();
        }
    }
}

/// Somebody who opened a document, once.
struct Author {
    user: i64,
    /// Where it is still open.
    window: Option<u64>,
    /// They closed it, with nothing left to undo or to send. Those who are only gone may come back, and go on.
    is_done: bool,
    /// How many of their changes were taken, and how many are in the world file.
    changes: u64,
    safe: u64,
    /// One was not taken: those after it mean nothing.
    is_refused: bool,
}

/// What somebody wrote, to be a version of its own.
struct Turn {
    user: i64,
    is_apart: bool,
    /// The document when they stopped, because somebody else began. None: they are the last ones.
    content: Option<Content>,
}

struct LiveDocument {
    key: DocumentKey,
    number: u64,
    shape: Shape,
    /// From which it can be made again: a state, and the changes since.
    state: Arc<[u8]>,
    since: Vec<Arc<[u8]>>,
    since_size: usize,
    /// Bytes, at most.
    size: usize,
    authors: BTreeMap<u64, Author>,
    /// Not in the world file yet.
    turns: Vec<Turn>,
    /// As it is in the world file. Empty while it is being written.
    written: Content,
    last_writer: Option<i64>,
    /// As others see it in their list, if it is a note.
    listed: Option<LoreNote>,
    /// The note it is a document of.
    note: Option<i64>,
}

impl LiveDocument {
    fn new(key: &DocumentKey, written: Content, note: Option<i64>) -> LiveDocument {
        let shape = Shape::new(HOST);
        shape.fill(&written);
        let listed = if let DocumentKey::Note(id) = key { Some(listed(*id, &written.entries)) } else { None };
        LiveDocument {
            key: key.clone(),
            // never the same twice, also after the program started again
            number: RandomState::new().hash_one(key),
            state: shape.state().into(),
            shape,
            since: Vec::new(),
            since_size: 0,
            size: written.size(),
            authors: BTreeMap::new(),
            turns: Vec::new(),
            written,
            last_writer: None,
            listed,
            note,
        }
    }

    fn author_in(&mut self, window: u64) -> Option<(u64, &mut Author)> {
        self.authors.iter_mut().find(|(_, author)| author.window == Some(window)).map(|(&number, author)| (number, author))
    }

    /// The other windows where it is open.
    fn others(&self, window: u64) -> Vec<u64> {
        self.authors.values().filter_map(|author| author.window).filter(|&other| other != window).collect()
    }

    fn renew_state(&mut self) {
        self.state = self.shape.state().into();
        self.since.clear();
        self.since_size = 0;
    }

    /// As it was before the last change, which was not kept.
    fn go_back(&mut self) {
        self.shape = Shape::new(HOST);
        for update in std::iter::once(&self.state).chain(&self.since) {
            self.shape.apply(update);
        }
    }

    fn take(&mut self, author: u64, update: &Arc<[u8]>) -> Result<(), Refusal> {
        let known = self.shape.known();
        let unreadable = || Refusal::Failed(tr!("this change could not be read").into());
        let added = added(update, author, &known, self.key.has_text()).ok_or_else(unreadable)?;
        // not even looked at
        if added.size > 2 * LARGEST {
            return Err(too_long());
        }
        if !catch_unwind(AssertUnwindSafe(|| self.shape.apply(update))).unwrap_or(false) {
            log::error!("a change of {:?} was put aside", self.key);
            self.go_back();
            return Err(unreadable());
        }
        if added.has_values && !self.shape.is_text_whole() {
            self.go_back();
            return Err(unreadable());
        }
        self.size += added.size;
        if self.size > LARGEST {
            // what was removed did not count until now
            self.size = self.shape.content().size();
            if self.size > LARGEST {
                self.go_back();
                self.size = self.shape.content().size();
                return Err(too_long());
            }
        }
        self.since_size += update.len();
        self.since.push(update.clone());
        if self.since_size > self.state.len().max(LEAST_CHANGES) {
            self.renew_state();
        }
        Ok(())
    }

    /// Before a change of `user`: what somebody else wrote until now is theirs.
    fn begin_turn(&mut self, user: i64, is_apart: bool) {
        if !is_apart && self.turns.last().is_some_and(|last| last.user == user) {
            return;
        }
        if self.turns.last().is_some_and(|last| last.content.is_none()) {
            let content = self.shape.content();
            if let Some(last) = self.turns.last_mut() {
                last.content = Some(content);
            }
        }
        if !is_apart {
            // their last words of this second are enough
            self.turns.retain(|turn| turn.user != user || turn.is_apart);
        }
        self.turns.push(Turn { user, is_apart, content: None });
    }
}

/// A document on its way to the world file.
struct Writing {
    key: DocumentKey,
    before: Content,
    turns: Vec<Turn>,
    /// For each author, the changes that are in it.
    changes: Vec<(u64, u64)>,
    /// Whether everybody must read `Shared::Styles` again.
    result: Result<bool, String>,
}

struct Desk {
    world: Arc<World>,
    accounts: Arc<Accounts>,
    windows: Arc<Windows>,
    tiles: Arc<OnceLock<Weak<Tiles>>>,
    unread: Unread,
    orders: Sender<Order>,
    live: BTreeMap<DocumentKey, LiveDocument>,
    /// One at a time.
    writing: Option<JoinHandle<Vec<Writing>>>,
    next_writing: Option<Instant>,
    /// The last writing failed, and the windows were told.
    is_failing: bool,
}

impl Desk {
    fn run(mut self, coming: Receiver<Order>) {
        loop {
            let order = match self.next_writing.filter(|_| self.writing.is_none()) {
                None => coming.recv().map_err(|_| RecvTimeoutError::Disconnected),
                // also when orders never stop coming
                Some(at) if at <= Instant::now() => Err(RecvTimeoutError::Timeout),
                Some(at) => coming.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match order {
                Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => self.begin_writing(),
                Ok(Order::Written) => self.end_writing(),
                Ok(Order::Write(_until_done)) => {
                    self.end_writing();
                    self.begin_writing();
                    self.end_writing();
                }
                Ok(order) => {
                    let read = if let Order::Say(person, say) = &order { Some((person.window, weight(say))) } else { None };
                    // one document must not take the others with it; what happened is in the log
                    let _ = catch_unwind(AssertUnwindSafe(|| match order {
                        Order::Say(person, say) => self.hear(person, say),
                        Order::Left(window) => self.live.keys().cloned().collect::<Vec<_>>().iter().for_each(|document| self.close(window, document, false)),
                        Order::Forget(document) => self.forget(&document),
                        Order::Written | Order::Write(_) | Order::Stop => {}
                    }));
                    if let Some((window, weight)) = read {
                        let mut unread = lock(&self.unread);
                        let left = unread.remove(&window).unwrap_or_default().saturating_sub(weight);
                        if left > 0 {
                            unread.insert(window, left);
                        }
                    }
                }
            }
        }
        self.end_writing();
        self.begin_writing();
        self.end_writing();
        for document in self.live.values().filter(|document| !document.turns.is_empty()) {
            log::error!("the last words of {:?} could not be written", document.key);
        }
    }

    fn hear(&mut self, person: Person, say: Say) {
        self.accounts.follow(&self.world);
        match say {
            Say::Open { document, again } => {
                let opened = self.open(person, &document, again);
                // told before a cut, perhaps, but not heard
                let safe = opened.as_ref().ok().and_then(|opened| Some((opened.number, opened.author, self.live.get(&document)?.authors.get(&opened.author)?.safe)));
                self.windows.tell(person.window, News::Opened { document: document.clone(), opened });
                if let Some((number, author, changes)) = safe.filter(|safe| safe.2 > 0) {
                    self.windows.tell(person.window, News::Safe { document, number, author, changes });
                }
            }
            Say::Close { document } => {
                self.close(person.window, &document, true);
                self.put_away();
            }
            Say::Change { document, number, change, update, is_apart } => self.change(person, &document, number, change, &update, is_apart),
            Say::Cursor { document, number, spot } => self.move_cursor(person, &document, number, spot),
            // the host has already heard it
            Say::CancelWork { .. } => {}
            Say::Hurry => {
                if self.live.values().any(|document| !document.turns.is_empty()) {
                    self.next_writing = Some(Instant::now());
                }
            }
        }
    }

    fn open(&mut self, person: Person, key: &DocumentKey, again: Option<Again>) -> Result<Opened, Refusal> {
        let user = self.accounts.of(&person).ok_or(Refusal::NoAccount)?.id;
        if !self.live.contains_key(key) {
            let (content, note) = content::read(&*self.world.read()?, key)?.ok_or(Refusal::Gone)?;
            self.live.insert(key.clone(), LiveDocument::new(key, content, note));
        }
        let document = self.live.get_mut(key).ok_or(Refusal::NoAccount)?;
        let is_back = |document: &LiveDocument, again: &Again| {
            let is_theirs = |author: &Author| author.user == user && !author.is_refused && author.window.is_none_or(|window| window == person.window);
            again.number == document.number && document.authors.get(&again.author).is_some_and(is_theirs)
        };
        let number = match again.filter(|again| is_back(document, again)) {
            Some(again) => again.author,
            None => HOST + 1 + document.authors.len() as u64,
        };
        if let Some((other, author)) = document.author_in(person.window)
            && other != number
        {
            (author.window, author.is_done) = (None, true);
        }
        let author = document.authors.entry(number).or_insert(Author { user, window: None, is_done: false, changes: 0, safe: 0, is_refused: false });
        (author.window, author.is_done) = (Some(person.window), false);
        let changes = author.changes;
        if !document.since.is_empty() {
            document.renew_state();
        }
        Ok(Opened { number: document.number, author: number, changes, state: document.state.clone() })
    }

    fn close(&mut self, window: u64, key: &DocumentKey, is_done: bool) {
        let Some(document) = self.live.get_mut(key) else { return };
        let Some((_, author)) = document.author_in(window) else { return };
        (author.window, author.is_done) = (None, is_done);
        let (number, others) = (document.number, document.others(window));
        for other in others {
            self.windows.tell(other, News::Cursor { document: key.clone(), number, cursor: Cursor { window, name: String::new(), spot: None } });
        }
    }

    /// Lets go of the documents that everybody has closed, once they are in the world file: they are made again from it.
    fn put_away(&mut self) {
        // what is being written may have to be written again
        if self.writing.is_none() {
            self.live.retain(|_, document| !document.turns.is_empty() || document.authors.values().any(|author| !author.is_done));
        }
    }

    fn forget(&mut self, key: &DocumentKey) {
        let document = self.live.remove(key);
        for window in document.iter().flat_map(|document| document.authors.values()).filter_map(|author| author.window) {
            self.windows.tell(window, News::Opened { document: key.clone(), opened: Err(Refusal::Gone) });
        }
        self.show_draft(key);
    }

    /// Costs nothing while nobody looks at it from elsewhere: the window of the host draws its own.
    fn show_draft(&self, key: &DocumentKey) {
        let DocumentKey::Draft(word) = key else { return };
        let Some(tiles) = self.tiles.get().and_then(Weak::upgrade).filter(|tiles| tiles.wants_draft(word)) else { return };
        tiles.show_draft(word, self.live.get(key).map(|document| document.shape.content().entries));
    }

    fn change(&mut self, person: Person, key: &DocumentKey, number: u64, change: u64, update: &Arc<[u8]>, is_apart: bool) {
        let Some(document) = self.live.get_mut(key).filter(|document| document.number == number) else { return };
        let Some((author_number, author)) = document.author_in(person.window) else { return };
        // sent twice, or after one that was refused
        if author.is_refused || change <= author.changes {
            return;
        }
        let (taken, user) = (author.changes, author.user);
        let checked = if change > taken + 1 { Err(Refusal::Failed(tr!("this change could not be read").into())) } else { self.accounts.check(&person, Some(key.right()), false) };
        let done = checked.and_then(|()| {
            document.begin_turn(user, is_apart);
            document.take(author_number, update)
        });
        let Some((_, author)) = document.author_in(person.window) else { return };
        if let Err(because) = done {
            author.is_refused = true;
            self.windows.tell(person.window, News::Refused { document: key.clone(), number, taken, because });
            return;
        }
        author.changes = change;
        for other in document.others(person.window) {
            self.windows.tell(other, News::Changed { document: key.clone(), number, update: update.clone() });
        }
        if let DocumentKey::Note(id) = *key {
            let now = Some(listed(id, &document.shape.content().entries));
            if now != document.listed {
                document.listed = now;
                self.tell_note(key, Some(person.window));
            }
        }
        self.show_draft(key);
        self.next_writing.get_or_insert_with(|| Instant::now() + PAUSE);
    }

    fn tell_note(&self, key: &DocumentKey, but: Option<u64>) {
        let Some(note) = self.live.get(key).and_then(|document| document.listed.clone()) else { return };
        for person in self.windows.people().into_iter().filter(|person| Some(person.window) != but) {
            self.windows.tell(person.window, News::Note(note.clone()));
        }
    }

    fn move_cursor(&mut self, person: Person, key: &DocumentKey, number: u64, spot: Option<Spot>) {
        let Some(document) = self.live.get_mut(key).filter(|document| document.number == number) else { return };
        let is_spot = spot.is_none_or(|spot| spot.after.is_none_or(|(author, _)| author < AUTHORS));
        let Some(name) = self.accounts.of(&person).map(|user| user.name).filter(|_| is_spot) else { return };
        if document.author_in(person.window).is_none() {
            return;
        }
        for other in document.others(person.window) {
            self.windows.tell(other, News::Cursor { document: key.clone(), number, cursor: Cursor { window: person.window, name: name.clone(), spot } });
        }
    }

    fn begin_writing(&mut self) {
        self.next_writing = None;
        let mut writings = Vec::new();
        for document in self.live.values_mut().filter(|document| !document.turns.is_empty()) {
            let Ok(now) = catch_unwind(AssertUnwindSafe(|| document.shape.content())) else { continue };
            let mut turns = std::mem::take(&mut document.turns);
            if let Some(last) = turns.last_mut() {
                last.content.get_or_insert(now);
            }
            let changes = document.authors.iter().map(|(&number, author)| (number, author.changes)).collect();
            writings.push(Writing { key: document.key.clone(), before: std::mem::take(&mut document.written), turns, changes, result: Ok(false) });
        }
        if writings.is_empty() {
            return;
        }
        let (world, accounts, orders) = (self.world.clone(), self.accounts.clone(), self.orders.clone());
        self.writing = Some(std::thread::spawn(move || {
            write(&world, &mut writings);
            // a tick that another program changed counts for the next letters
            if let Err(e) = accounts.read(&world) {
                log::error!("reading the accounts again: {e}");
            }
            let _ = orders.send(Order::Written);
            writings
        }));
    }

    fn end_writing(&mut self) {
        let Some(writing) = self.writing.take() else { return };
        // nothing in this thread is left to panic: see `write`
        let Ok(writings) = writing.join() else { return };
        let mut failure = None;
        for Writing { key, before, mut turns, changes, result } in writings {
            let Some(document) = self.live.get_mut(&key) else { continue };
            let must_read_styles = result.as_ref().is_ok_and(|must_read| *must_read);
            if let Err(e) = result {
                failure = Some(e);
                document.written = before;
                // still to be written, before what came meanwhile
                if document.turns.is_empty()
                    && let Some(last) = turns.last_mut()
                {
                    last.content = None;
                }
                turns.append(&mut document.turns);
                document.turns = turns;
                self.next_writing = Some(Instant::now() + LONG_PAUSE);
                continue;
            }
            let Some(last) = turns.pop() else { continue };
            document.written = last.content.unwrap_or_default();
            for (number, changes) in changes {
                let Some(author) = document.authors.get_mut(&number) else { continue };
                if author.safe != changes {
                    author.safe = changes;
                    if let Some(window) = author.window {
                        self.windows.tell(window, News::Safe { document: key.clone(), number: document.number, author: number, changes });
                    }
                }
            }
            let is_another_writer = document.last_writer.replace(last.user) != Some(last.user);
            match key {
                DocumentKey::Note(id) => {
                    let is_changed = document.written.entries != before.entries;
                    self.tell_note(&key, None);
                    if is_changed {
                        self.windows.tell_all(News::ReadAgain(Shared::LoreNote(id)));
                    }
                }
                DocumentKey::Text(_) => {
                    if is_another_writer || LiveText::of(&document.written.entries) != LiveText::of(&before.entries) {
                        self.windows.tell_all(News::ReadAgain(Shared::LoreDocuments(document.note)));
                    }
                }
                DocumentKey::Draft(_) => {
                    for Person { window, .. } in self.windows.people() {
                        if must_read_styles || document.author_in(window).is_none() {
                            self.windows.tell(window, News::ReadAgain(Shared::Styles));
                        }
                    }
                    // somebody may have asked for it since it changed, and read what was in the file before
                    self.show_draft(&key);
                }
                // nothing follows it until it is applied
                DocumentKey::Dictionary => {}
            }
        }
        if failure.is_some() || self.is_failing {
            self.is_failing = failure.is_some();
            self.windows.tell_all(News::NotSaved(failure));
        }
        // what came while this was being written
        if self.live.values().any(|document| !document.turns.is_empty()) {
            self.next_writing.get_or_insert_with(|| Instant::now() + PAUSE);
        }
        self.put_away();
    }
}

/// All in one transaction. A document that cannot be written keeps none of the others from it.
fn write(world: &World, writings: &mut [Writing]) {
    let write_all = |writings: &mut [Writing]| -> store::Result<()> {
        let mut edit = world.write()?;
        for writing in writings {
            let write_one = || -> store::Result<bool> {
                let (mut before, mut must_read_styles) = (&writing.before, false);
                for turn in &writing.turns {
                    let Some(now) = &turn.content else { continue };
                    must_read_styles |= content::write(&mut edit, &writing.key, turn.user, before, now, turn.is_apart)?;
                    before = now;
                }
                Ok(must_read_styles)
            };
            writing.result = catch_unwind(AssertUnwindSafe(write_one)).unwrap_or_else(|_| Err(store::Error::Damaged(format!("{:?}", writing.key)))).map_err(|e| e.to_string());
        }
        edit.commit()
    };
    if let Err(e) = write_all(&mut *writings) {
        let e = e.to_string();
        writings.iter_mut().for_each(|writing| writing.result = Err(e.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::{LiveCopy, ReadCopy};

    fn copy_of(key: &DocumentKey, opened: &Opened) -> LiveCopy {
        ReadCopy::new(opened).and_then(|read| LiveCopy::new(key.clone(), opened, read)).unwrap()
    }

    /// In the format of `check.rs`.
    const VALUES_AFTER: u8 = 0b1000_1000;

    #[test]
    fn rubbish_changes_nothing() {
        let key = DocumentKey::Text(1);
        let content = Content { text: "Une ville 🏰 au bord de l'eau.".into(), entries: [("title".to_string(), "History".to_string())].into() };
        let mut document = LiveDocument::new(&key, content, None);
        // the same numbers at each run
        let mut last = 20_261_223u64;
        let mut roll = |sides: usize| {
            last ^= last << 13;
            last ^= last >> 7;
            last ^= last << 17;
            (last % sides as u64) as usize
        };
        let (mut taken, mut refused) = (0, 0);
        for author in 2..3000 {
            let opened = Opened { number: document.number, author, changes: 0, state: document.shape.state().into() };
            let mut copy = copy_of(&key, &opened);
            match roll(3) {
                0 => copy.edit_about(|about| about.date.text = format!("around {author}")),
                1 => copy.take_back(&format!("Another {author}"), "🏰 rien"),
                _ => {
                    let at = roll(copy.text().chars().count() + 1);
                    let byte = copy.text().char_indices().nth(at).map_or(copy.text().len(), |(byte, _)| byte);
                    copy.field().insert_str(byte, "é🏰b");
                    copy.typed(at + 3);
                }
            }
            let Some(Say::Change { update, .. }) = copy.outgoing().into_iter().next() else { panic!() };
            let mut bytes = update.to_vec();
            for _ in 0..roll(4) {
                let at = roll(bytes.len());
                match roll(4) {
                    0 => bytes[at] = roll(256) as u8,
                    1 => bytes[at] ^= 1 << roll(8),
                    2 => bytes.truncate(at + 1),
                    _ => bytes.insert(at, roll(256) as u8),
                }
            }
            let before = document.shape.content();
            match document.take(author, &bytes.clone().into()) {
                Ok(()) => taken += 1,
                Err(_) => {
                    refused += 1;
                    assert_eq!(document.shape.content(), before, "{bytes:?}");
                }
            }
            if bytes == *update {
                assert_eq!(document.shape.content().text, copy.text(), "what our own copies make is taken");
            }
        }
        assert!(taken > 300 && refused > 300, "{taken} {refused}");

        // a value that says it stands after the first letter of the text
        let (blocks, after_first_letter, value) = ([1u8, 1, 7, 0], [VALUES_AFTER, HOST as u8, 0], [1u8, 119, 1, b'x']);
        let mut town = LiveDocument::new(&key, Content { text: "Une ville".into(), ..Default::default() }, None);
        let before = town.shape.content();
        assert!(town.take(7, &[&blocks[..], &after_first_letter, &value, &[0]].concat().into()).is_err());
        assert!(town.shape.is_text_whole() && town.shape.content() == before);

        // too much for one document
        let opened = Opened { number: document.number, author: 5000, changes: 0, state: document.shape.state().into() };
        let mut copy = copy_of(&key, &opened);
        *copy.field() = "a".repeat(LARGEST);
        copy.typed(LARGEST);
        let before = document.shape.content();
        let Some(Say::Change { update, .. }) = copy.outgoing().into_iter().next() else { panic!() };
        assert!(document.take(5000, &update).is_err() && document.shape.content() == before);
    }
}
