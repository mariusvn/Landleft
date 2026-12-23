//! The guests of a world, on the side of the host. Each has a `Local`, as any window: this file only carries what goes between it and the
//! lines of the guest.
//!
//! A guest who is cut keeps their seat for a while: what is said meanwhile waits for them, and they go on as if nothing had happened.
//! Guests belong to the session, not to the server that lets them in.

use crate::asking::{change, question, Answer, Asker, Start};
use crate::host::{Host, Identity};
use crate::line::{Attached, Ears, Ended, Health, Kind, Line, Packet, Reason};
use crate::live::{News, Place};
use crate::lock;
use crate::scram::new_secret;
use crate::wire::{decode, Reader, Rubbish, Wire};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::time::Instant;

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
/// Questions of a guest that are looked for at the same time.
const AT_ONCE: usize = 4;
/// Bytes of questions and changes that wait their turn. Beyond, the guest is no longer listened to until some are done.
const MOST_WAITING: usize = 4 << 20;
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
        Arc::new(Guests { host, sittings: Mutex::default() })
    }

    /// Not from async code: it may wait. `user` logged in with `token`. `again`: the sitting they had, and what they received of it. Live
    /// gives a new sitting to whoever has none, or one that is over; Bulk only follows Live, and gives None.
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
            (Some(known), _) => known,
            (None, LineKind::Bulk) => return None,
            (None, LineKind::Live) => {
                let sitting = Sitting::new(&self.host, user);
                let attached = sitting.live.attach(0)?;
                lock(&self.sittings).push(sitting.clone());
                (sitting, attached)
            }
        };
        if kind == LineKind::Live {
            *lock(&sitting.asker.token) = crate::scram::hash_secret(token);
            // until `Seat::keep`: the guest may be gone already
            *lock(&sitting.presence) = Presence { connection: attached.connection, absent_since: Some(Instant::now()) };
        }
        Some(Seat { guests: self.clone(), sitting, kind, attached })
    }

    /// Says why to everybody. Not from async code: it may wait.
    pub fn close(&self, reason: Reason) {
        for sitting in std::mem::take(&mut *lock(&self.sittings)) {
            sitting.close(reason);
        }
    }

    /// The line of each guest, by `Person::window`. None: it was cut, and may come back.
    pub fn lines(&self) -> Vec<(u64, Option<Health>)> {
        let is_there = |sitting: &Arc<Sitting>| lock(&sitting.presence).absent_since.is_none();
        lock(&self.sittings).iter().map(|sitting| (sitting.asker.local.person().window, is_there(sitting).then(|| sitting.live.health()))).collect()
    }

    /// Gives up the seats of those who were cut for too long, and closes those who are logged out; to be called every few seconds. Not
    /// from async code: it may wait.
    pub fn sweep(&self) {
        let sittings = lock(&self.sittings).clone();
        for sitting in sittings {
            let is_gone = lock(&sitting.presence).absent_since.is_some_and(|since| since.elapsed() > LONGEST_ABSENCE);
            if is_gone || sitting.close_if_logged_out() {
                self.forget(&sitting);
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
            LineKind::Bulk => sitting.bulk.keep(stream, connection, &Deaf).await,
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
        match ended {
            Ended::Told(reason) | Ended::Closed(reason) => {
                sitting.close(reason);
                guests.forget(&sitting);
            }
            Ended::Cut(_) | Ended::Silent | Ended::Replaced => {}
        }
        // the last one to leave waits for what was asked
        tokio::task::spawn_blocking(move || drop(sitting));
    }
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
    bulk: Line<()>,
    asked: Mutex<AllAsked>,
    /// There may be an answer or news to carry.
    woken: Arc<Notify>,
    /// Something that waited its turn no longer does.
    eased: Notify,
    presence: Mutex<Presence>,
}

impl Sitting {
    fn new(host: &Arc<Host>, user: i64) -> Arc<Sitting> {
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
            bulk: Line::bulk(),
            asked: Mutex::new(AllAsked { questions: Queue::new(AT_ONCE), changes: Queue::new(1) }),
            woken,
            eased: Notify::new(),
            presence: Mutex::new(Presence { connection: 0, absent_since: None }),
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
        let token = lock(&self.asker.token).clone();
        let reason = match self.host.world.read().and_then(|db| db.token(&token)) {
            Ok(None) => Reason::LoggedOut,
            Ok(Some(token)) if token.user.disabled => Reason::Disabled,
            Ok(Some(_)) => return false,
            Err(e) => {
                log::error!("looking for a token: {e}");
                return false;
            }
        };
        // this guest is changing their password: the token that goes with the new one is on its way
        let is_changing = !lock(&self.asked).changes.running.is_empty() || *lock(&self.asker.token) != token;
        if !is_changing {
            self.close(reason);
        }
        !is_changing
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
                let mut asked = lock(&self.asked);
                let queue = if kind == Kind::Question { &mut asked.questions } else { &mut asked.changes };
                queue.waiting.push_back(Waiting { id, size: content.len(), start });
                queue.size += content.len();
                self.woken.notify_one();
            }
            Kind::Forget => lock(&self.asked).questions.forget(decode(&content)?),
            Kind::Say | Kind::Latest => self.asker.local.say(decode(&content)?),
            Kind::Answer | Kind::Part | Kind::News | Kind::Tiles | Kind::Picture => return Err(Rubbish),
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
            if size < MOST_WAITING {
                return;
            }
            eased.await;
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

struct Queue {
    at_once: usize,
    waiting: VecDeque<Waiting>,
    /// Bytes of those that wait.
    size: usize,
    running: Vec<(u32, Answer)>,
}

impl Queue {
    fn new(at_once: usize) -> Queue {
        Queue { at_once, waiting: VecDeque::new(), size: 0, running: Vec::new() }
    }

    fn advance(&mut self, asker: &Asker, answers: &mut Vec<(u32, Vec<u8>)>) {
        self.running.retain_mut(|(id, answer)| match answer() {
            Some(answer) => {
                answers.push((*id, answer));
                false
            }
            None => true,
        });
        while self.running.len() < self.at_once {
            let Some(Waiting { id, size, start }) = self.waiting.pop_front() else { return };
            self.size -= size;
            self.running.push((id, start(asker)));
        }
    }

    fn forget(&mut self, id: u32) {
        self.running.retain(|(running, _)| *running != id);
        self.waiting.retain(|waiting| waiting.id != id);
        self.size = self.waiting.iter().map(|waiting| waiting.size).sum();
    }
}
