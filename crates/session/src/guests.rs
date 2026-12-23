//! The guests of a world, on the side of the host. Each has a `Local`, as any window: this file only carries what goes between it and the
//! lines of the guest.
//!
//! A guest who is cut keeps their seat for a while: what is said meanwhile waits for them, and they go on as if nothing had happened.
//! Guests belong to the session, not to the server that lets them in.

use crate::asking::{change, question, Answer, Asker, Start};
use crate::host::{Host, Identity};
use crate::line::{Attached, Crowd, Ears, Ended, Health, Kind, Line, Packet, Reason};
use crate::live::{News, Place};
use crate::lock;
use crate::maps::{MapTile, Maps};
use crate::scram::new_secret;
use crate::wire::{decode, Reader, Rubbish, Wire};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::time::{sleep, Instant};

/// Headers of the request that opens a connection, and of its answer: which of the two lines, "live" or "bulk"; the sitting it goes on
/// with; how many kept packets whoever writes it has; the world, see `store::Db::id`.
pub const LINE: &str = "landleft-line";
pub const SITTING: &str = "landleft-sitting";
pub const RECEIVED: &str = "landleft-received";
pub const WORLD: &str = "landleft-world";

/// Both sides must have the same one: nothing translates between two versions.
pub fn protocol() -> String {
    format!("landleft/{}", include_str!("../../../VERSION").trim())
}

/// How long the seat of a guest who was cut is kept.
const LONGEST_ABSENCE: Duration = Duration::from_secs(5 * 60);
/// Windows of one account at the same time, with those that were cut and those that have left but still run what they asked.
const MOST_SITTINGS: usize = 8;
/// For the last words of the guests to be written when the world is closed.
const LAST_WORDS: Duration = Duration::from_secs(1);
/// Questions of a guest that are looked for at the same time.
const AT_ONCE: usize = 4;
/// Bytes of questions and changes that wait their turn, and of what is said about live documents. Beyond, the guest is no longer listened to until some are done.
const MOST_WAITING: usize = 4 << 20;
/// What a question or a change counts for, at least: 256 of them may wait.
const LEAST_WAITING: usize = 16 << 10;
/// A longer answer is cut, and goes with the pictures.
const PART: usize = 64 << 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Live,
    Bulk,
}

impl LineKind {
    /// In the header `LINE`.
    pub fn word(self) -> &'static str {
        match self {
            LineKind::Live => "live",
            LineKind::Bulk => "bulk",
        }
    }
}

pub struct Guests {
    host: Arc<Host>,
    sittings: Mutex<Vec<Arc<Sitting>>>,
    /// One for each sitting, with its account: it lasts until nothing of the sitting runs any more.
    places: Mutex<Vec<(i64, Weak<()>)>>,
    crowd: Crowd,
}

/// A connection that was let in, and is not there yet.
pub struct Seat {
    guests: Arc<Guests>,
    sitting: Arc<Sitting>,
    kind: LineKind,
    attached: Attached,
}

impl Guests {
    pub fn new(host: Arc<Host>) -> Arc<Guests> {
        Arc::new(Guests { host, sittings: Mutex::default(), places: Mutex::default(), crowd: Crowd::default() })
    }

    /// Not from async code: it may wait. `user` logged in with `token`. `again`: the sitting they had, and what they received of it. Live
    /// gives a new sitting to whoever has none, or one that is over, unless they have too many; Bulk only follows Live, and gives None.
    pub fn let_in(self: &Arc<Guests>, user: i64, token: &str, kind: LineKind, again: Option<(&str, u64)>) -> Option<Seat> {
        let known = again.and_then(|(number, received)| {
            let sitting = lock(&self.sittings).iter().find(|sitting| sitting.number == number && sitting.user == user).cloned()?;
            let attached = match kind {
                LineKind::Live => sitting.live.attach(received),
                LineKind::Bulk => sitting.bulk.attach(received),
            };
            Some((sitting, attached?))
        });
        let (sitting, attached) = match (known, kind) {
            // its token stays the one it has: it may have changed it since this one was read, see `asking::change`
            (Some(known), _) => known,
            (None, LineKind::Bulk) => return None,
            (None, LineKind::Live) => {
                let place = self.make_place(user)?;
                let sitting = Sitting::new(&self.host, user, &self.crowd, place);
                let attached = sitting.live.attach(0)?;
                // before `sweep` can see it
                *lock(&sitting.asker.token) = crate::scram::hash_secret(token);
                lock(&self.sittings).push(sitting.clone());
                (sitting, attached)
            }
        };
        if kind == LineKind::Live {
            // until `Seat::keep`: the guest may be gone already
            *lock(&sitting.presence) = Presence { connection: attached.connection, absent_since: Some(Instant::now()) };
        }
        Some(Seat { guests: self.clone(), sitting, kind, attached })
    }

    /// None: this account has as many windows as it may, and all of them are there, or still run something.
    fn make_place(&self, user: i64) -> Option<Arc<()>> {
        if let Some(place) = self.free_place(user) {
            return Some(place);
        }
        let leaving = {
            let sittings = lock(&self.sittings);
            let theirs: Vec<&Arc<Sitting>> = sittings.iter().filter(|sitting| sitting.user == user).collect();
            // otherwise one is already leaving
            if theirs.len() >= MOST_SITTINGS {
                let absent = theirs.into_iter().filter_map(|sitting| Some((lock(&sitting.presence).absent_since?, sitting)));
                let (_, longest) = absent.min_by_key(|(since, _)| *since)?;
                Some(longest.clone())
            } else {
                None
            }
        };
        if let Some(leaving) = leaving {
            leaving.close(Reason::TooFarBehind);
            self.forget(&leaving);
            let_go(leaving, false);
        }
        // a millisecond, but for one that runs a long question
        (0..10).find_map(|_| {
            std::thread::sleep(Duration::from_millis(5));
            self.free_place(user)
        })
    }

    fn free_place(&self, user: i64) -> Option<Arc<()>> {
        let mut places = lock(&self.places);
        places.retain(|(_, place)| place.strong_count() > 0);
        if places.iter().filter(|(of, _)| *of == user).count() >= MOST_SITTINGS {
            return None;
        }
        let place = Arc::new(());
        places.push((user, Arc::downgrade(&place)));
        Some(place)
    }

    /// After `close`: until nothing of the guests runs any more, but no longer than this. Not from async code: it waits.
    pub fn wait_for_ends(&self, patience: Duration) {
        let since = Instant::now();
        while lock(&self.places).iter().any(|(_, place)| place.strong_count() > 0) && since.elapsed() < patience {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Says why to everybody. Not from async code: it may wait.
    pub fn close(&self, reason: Reason) {
        // also that of somebody who has already left
        self.host.cancel(None, |person| person.identity != Identity::Here);
        if reason == Reason::Stopping {
            // what they typed last is written, and they are told before the goodbye: they would believe it lost, and write it again
            let sittings = lock(&self.sittings).clone();
            if !sittings.is_empty() {
                self.host.keeper.write_now(LAST_WORDS);
            }
            for sitting in sittings {
                sitting.carry_what_is_there();
            }
        }
        for sitting in std::mem::take(&mut *lock(&self.sittings)) {
            sitting.close(reason);
            let_go(sitting, false);
        }
    }

    /// The line of each guest, by `Person::window`. None: it was cut, and may come back.
    pub fn lines(&self) -> Vec<(u64, Option<Health>)> {
        let is_there = |sitting: &Arc<Sitting>| lock(&sitting.presence).absent_since.is_none();
        lock(&self.sittings).iter().map(|sitting| (sitting.asker.local.person().window, is_there(sitting).then(|| sitting.live.health()))).collect()
    }

    /// Gives up the seats of those who were cut for too long, and closes those who are logged out or disabled; to be called every few
    /// seconds. Not from async code: it may wait.
    pub fn sweep(&self) {
        let sittings = lock(&self.sittings).clone();
        if !sittings.is_empty() {
            self.host.follow_accounts();
        }
        for sitting in sittings {
            let is_gone = lock(&sitting.presence).absent_since.is_some_and(|since| since.elapsed() > LONGEST_ABSENCE);
            if is_gone || sitting.close_if_logged_out() {
                self.forget(&sitting);
                let_go(sitting, false);
            }
        }
    }

    fn forget(&self, sitting: &Arc<Sitting>) {
        lock(&self.sittings).retain(|other| !Arc::ptr_eq(other, sitting));
    }
}

impl Seat {
    /// For the guest to come back with.
    pub fn sitting(&self) -> &str {
        &self.sitting.number
    }

    pub fn received(&self) -> u64 {
        self.attached.received
    }

    /// Until the connection ends.
    pub async fn keep(self, stream: impl AsyncRead + AsyncWrite + Unpin + Send) {
        let Seat { guests, sitting, kind, attached: Attached { connection, .. } } = self;
        let ended = match kind {
            LineKind::Bulk => tokio::select! {
                ended = sitting.bulk.keep(stream, connection, &Deaf) => ended,
                never = sitting.maps.send(&sitting.host, &sitting.bulk) => match never {},
            },
            LineKind::Live => {
                sitting.set_absent(connection, None);
                // also when a server that stops without a word drops this
                let _leaving = Leaving { sitting: &sitting, connection };
                tokio::select! {
                    ended = sitting.live.keep(stream, connection, &*sitting) => ended,
                    never = sitting.carry() => match never {},
                }
            }
        };
        match &ended {
            Ended::Told(reason) | Ended::Closed(reason) => {
                sitting.close(*reason);
                guests.forget(&sitting);
            }
            Ended::Cut(_) | Ended::Silent | Ended::Replaced => {}
        }
        let is_leaving = matches!(ended, Ended::Told(Reason::Leaving)) && kind == LineKind::Live;
        let_go(sitting, is_leaving);
    }
}

/// Whoever lets go of a sitting last waits for what it runs, which can take minutes: not one of the few threads that answer everybody.
fn let_go(sitting: Arc<Sitting>, finishes_changes: bool) {
    std::thread::spawn(move || {
        if finishes_changes {
            sitting.finish_changes();
        }
        drop(sitting);
    });
}

struct Leaving<'a> {
    sitting: &'a Sitting,
    connection: u64,
}

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.sitting.set_absent(self.connection, Some(Instant::now()));
    }
}

struct Presence {
    /// The last one of Live.
    connection: u64,
    absent_since: Option<Instant>,
}

struct Sitting {
    number: String,
    user: i64,
    host: Arc<Host>,
    asker: Asker,
    live: Line<Place>,
    bulk: Arc<Line<MapTile>>,
    maps: Arc<Maps>,
    asked: Mutex<AllAsked>,
    /// There may be an answer or news to carry.
    woken: Arc<Notify>,
    /// Something that waited its turn no longer does.
    eased: Notify,
    presence: Mutex<Presence>,
    /// Held while answers and news go to the lines: they stay in their order.
    carrying: Mutex<()>,
    /// The last field: `asker` waits for its threads when it is dropped.
    _place: Arc<()>,
}

impl Sitting {
    fn new(host: &Arc<Host>, user: i64, crowd: &Crowd, place: Arc<()>) -> Arc<Sitting> {
        let woken = Arc::new(Notify::new());
        let local = host.join(Identity::Account(user), {
            let woken = woken.clone();
            move || woken.notify_one()
        });
        Arc::new(Sitting {
            number: new_secret(),
            user,
            host: host.clone(),
            asker: Asker { local, token: Arc::default() },
            live: Line::live(),
            bulk: Arc::new(Line::bulk_among(crowd)),
            maps: Arc::default(),
            asked: Mutex::new(AllAsked { questions: Queue::new(AT_ONCE), changes: Queue::new(1) }),
            woken,
            eased: Notify::new(),
            presence: Mutex::new(Presence { connection: 0, absent_since: None }),
            carrying: Mutex::default(),
            _place: place,
        })
    }

    /// Unless another connection has come meanwhile.
    fn set_absent(&self, connection: u64, since: Option<Instant>) {
        let mut presence = lock(&self.presence);
        if presence.connection == connection {
            presence.absent_since = since;
            // still locked: the last one to say so is right
            self.host.set_away(&self.asker.local.person(), since.is_some());
        }
    }

    fn close(&self, reason: Reason) {
        self.live.close(reason);
        self.bulk.close(reason);
    }

    /// Reads the file.
    fn close_if_logged_out(&self) -> bool {
        let find_reason = || -> store::Result<Option<Reason>> {
            // locked meanwhile: they may be changing their password, see `asking::change`
            let token = lock(&self.asker.token);
            let db = self.host.world.read()?;
            if db.token(&token)?.is_some_and(|token| !token.user.disabled) {
                return Ok(None);
            }
            // whoever is disabled has no token left
            let is_disabled = db.user(self.user)?.is_some_and(|user| user.disabled);
            Ok(Some(if is_disabled { Reason::Disabled } else { Reason::LoggedOut }))
        };
        match find_reason() {
            Ok(Some(reason)) => {
                self.close(reason);
                true
            }
            Ok(None) => false,
            Err(e) => {
                log::error!("looking for a token: {e}");
                false
            }
        }
    }

    /// The guest has left: what they asked for before is made all the same, but for what takes long, as in `Local`. It waits.
    fn finish_changes(&self) {
        let window = self.asker.local.person().window;
        loop {
            // each time: another one may have begun
            self.host.cancel(None, |person| person.window == window);
            {
                let mut asked = lock(&self.asked);
                asked.changes.advance(&self.asker, &mut Vec::new());
                if asked.changes.running.is_empty() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// As long as there is a connection; otherwise all of it waits in the session.
    async fn carry(self: &Arc<Sitting>) -> Infallible {
        loop {
            if self.carry_what_is_there() {
                let sitting = self.clone();
                tokio::task::spawn_blocking(move || sitting.close_if_logged_out());
            }
            self.woken.notified().await;
        }
    }

    /// Whether something was said about the account.
    fn carry_what_is_there(&self) -> bool {
        let _alone = lock(&self.carrying);
        let mut answers = Vec::new();
        {
            let mut asked = lock(&self.asked);
            let AllAsked { questions, changes } = &mut *asked;
            questions.advance(&self.asker, &mut answers);
            changes.advance(&self.asker, &mut answers);
        }
        self.eased.notify_waiters();
        for (id, answer) in answers {
            self.answer(id, answer);
        }
        let mut is_account_changed = false;
        for news in self.asker.local.news() {
            is_account_changed |= matches!(news, News::Account(_));
            match news.place() {
                None => say(&self.live, Kind::News, &news),
                Some(place) => match Packet::new(Kind::Latest, &news) {
                    Some(packet) => self.live.say_latest(place, packet),
                    None => log::error!("too long to be sent: {place:?}"),
                },
            }
        }
        is_account_changed
    }

    fn answer(&self, id: u32, answer: Vec<u8>) {
        if answer.len() <= PART {
            return say(&self.live, Kind::Answer, &(id, answer));
        }
        let count = answer.len().div_ceil(PART);
        for (rank, part) in answer.chunks(PART).enumerate() {
            say(&self.bulk, Kind::Part, &(id, (rank + 1 == count, part.to_vec())));
        }
    }
}

fn say<K: PartialEq + Send>(line: &Line<K>, kind: Kind, content: &impl Wire) {
    match Packet::new(kind, content) {
        Some(packet) => line.say(packet, None),
        None => log::error!("too long to be sent: {kind:?}"),
    }
}

impl Ears for Sitting {
    fn hear(&self, kind: Kind, content: Vec<u8>) -> Result<(), Rubbish> {
        match kind {
            Kind::Question | Kind::Change => {
                let mut reader = Reader::new(&content);
                let (id, number) = (u32::get(&mut reader)?, u8::get(&mut reader)?);
                let start = if kind == Kind::Question { question(number, reader.rest())? } else { change(number, reader.rest())? };
                let size = content.len().max(LEAST_WAITING);
                let mut asked = lock(&self.asked);
                let queue = if kind == Kind::Question { &mut asked.questions } else { &mut asked.changes };
                queue.waiting.push_back(Waiting { id, size, start });
                queue.size += size;
                self.woken.notify_one();
            }
            Kind::Forget => lock(&self.asked).questions.forget(decode(&content)?),
            Kind::Say | Kind::Latest => self.asker.local.say(decode(&content)?),
            Kind::Tiles => {
                let (map, wanted) = decode(&content)?;
                self.maps.want(map, wanted)?;
            }
            Kind::Answer | Kind::Part | Kind::News | Kind::Picture => return Err(Rubbish),
        }
        Ok(())
    }

    async fn ready(&self) {
        loop {
            // before looking: what is done from here on is not missed
            let eased = self.eased.notified();
            let size = {
                let asked = lock(&self.asked);
                asked.questions.size + asked.changes.size
            };
            if size >= MOST_WAITING {
                eased.await;
            } else if self.host.keeper.unread(self.asker.local.person().window) >= MOST_WAITING {
                sleep(Duration::from_millis(20)).await;
            } else {
                return;
            }
        }
    }
}

/// A guest says nothing on Bulk.
struct Deaf;

impl Ears for Deaf {
    fn hear(&self, _: Kind, _: Vec<u8>) -> Result<(), Rubbish> {
        Err(Rubbish)
    }
}

struct AllAsked {
    questions: Queue,
    /// One at a time, in their order.
    changes: Queue,
}

struct Waiting {
    /// Given by the guest, repeated in the answer.
    id: u32,
    size: usize,
    start: Start,
}

struct Running {
    id: u32,
    answer: Answer,
    is_wanted: bool,
}

struct Queue {
    at_once: usize,
    waiting: VecDeque<Waiting>,
    /// What those that wait count for.
    size: usize,
    running: Vec<Running>,
}

impl Queue {
    fn new(at_once: usize) -> Queue {
        Queue { at_once, waiting: VecDeque::new(), size: 0, running: Vec::new() }
    }

    fn advance(&mut self, asker: &Asker, answers: &mut Vec<(u32, Vec<u8>)>) {
        self.running.retain_mut(|running| match (running.answer)(running.is_wanted) {
            Some(answer) => {
                if running.is_wanted {
                    answers.push((running.id, answer));
                }
                false
            }
            None => true,
        });
        while self.running.len() < self.at_once {
            let Some(Waiting { id, size, start }) = self.waiting.pop_front() else { return };
            self.size -= size;
            self.running.push(Running { id, answer: start(asker), is_wanted: true });
        }
    }

    /// One that runs keeps its place until it ends: many cannot stop.
    fn forget(&mut self, id: u32) {
        self.running.retain_mut(|running| {
            running.is_wanted &= running.id != id;
            running.is_wanted || (running.answer)(false).is_none()
        });
        self.waiting.retain(|waiting| waiting.id != id);
        self.size = self.waiting.iter().map(|waiting| waiting.size).sum();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_tests::Test;
    use crate::wire::encode;
    use crate::{LoreId, RemoveLore, Travels};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn small_changes_do_not_pile_up() {
        let (test, host) = Test::new();
        let sitting = Sitting::new(&host, test.accounts[0], &Crowd::default(), Arc::default());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let mut count = 0;
        while runtime.block_on(async { tokio::time::timeout(Duration::ZERO, sitting.ready()).await }).is_ok() {
            assert!(count < 1_000, "a guest is listened to without end");
            let change = RemoveLore { what: LoreId::Document(1_000 + count), is_removed: true };
            assert!(sitting.hear(Kind::Change, encode(&(count as u32, (RemoveLore::NUMBER, change)))).is_ok());
            count += 1;
        }
        assert_eq!(count, 256);
        sitting.finish_changes();
        let asked = lock(&sitting.asked);
        assert_eq!((asked.changes.waiting.len(), asked.changes.size), (0, 0));
    }

    #[test]
    fn a_forgotten_question_keeps_its_place_until_it_ends() {
        let (_test, host) = Test::new();
        let asker = Asker { local: host.join(Identity::Here, || ()), token: Arc::default() };
        let (started, is_over) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (mut queue, mut answers) = (Queue::new(2), Vec::new());
        let mut ask = |queue: &mut Queue, id: u32| {
            let (started, is_over) = (started.clone(), is_over.clone());
            let start: Start = Box::new(move |_: &Asker| -> Answer {
                started.fetch_add(1, Ordering::Relaxed);
                Box::new(move |_| is_over.load(Ordering::Relaxed).then(Vec::new))
            });
            queue.waiting.push_back(Waiting { id, size: 1, start });
            queue.size += 1;
            queue.advance(&asker, &mut answers);
        };
        for id in 0..100 {
            ask(&mut queue, id);
            queue.forget(id);
        }
        assert_eq!((started.load(Ordering::Relaxed), queue.running.len(), queue.waiting.len(), queue.size), (2, 2, 0, 0));
        is_over.store(true, Ordering::Relaxed);
        ask(&mut queue, 100);
        queue.advance(&asker, &mut answers);
        assert!(queue.running.is_empty(), "their places are free again");
        assert_eq!(answers, [(100, Vec::new())]);
    }
}
