//! The window of a guest: what `Local` does, over a line that may break.
//!
//! One thread holds the connections, comes back after a cut and receives. The functions of `Remote` only leave something for it, or take
//! what it received: they never wait.
//!
//! After a cut, the line goes on where it was. When the host no longer knows this window (it was restarted, or the cut was too long), it
//! starts again from the present: `News::StartAgain` tells it to whoever keeps live documents, questions are asked again, and a change
//! without an answer is refused: nobody knows whether it was made.

use crate::asking::{Travels, CHANGE_PASSWORD, OFFER_PASSWORD};
use crate::guests::LineKind;
use crate::host::{Change, Identity, Person, Question};
use crate::line::{Ears, Ended, Health, Kind, Line, Packet, Reason, MOST_KEPT};
use crate::live::{DocumentKey, Myself, News, Say};
use crate::local::Asked;
use crate::lock;
use crate::maps::{MapNews, WantedTiles, MAPS};
use crate::password::{new_password, PasswordOffer};
use crate::reaching::{Address, Dial, Door, NotLetIn, Refused};
use crate::right::Refusal;
use crate::windows::Windows;
use crate::wire::{decode, Rubbish, Wire};
use i18n::tr;
use map::{TileId, TileNews};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{Right, Role};
use tokio::sync::Notify;
use tokio::time::{sleep, timeout, Instant};

/// Given to a connection to open.
const TRY: Duration = Duration::from_secs(5);
/// Between two tries. The first one is made at once.
const WAITS: [u64; 5] = [1, 2, 4, 8, 15];
/// A line that comes back within this time is not worth a word.
const PATIENCE: Duration = Duration::from_secs(1);
/// For the goodbye of a window that closes.
const PARTING: Duration = Duration::from_millis(300);
/// Bytes of the file of a tile. One of a fine screen has 768 KB of pixels.
const LARGEST_TILE: usize = 2 << 20;
/// `Windows` for one.
const MINE: u64 = 0;

#[derive(Clone, PartialEq, Debug)]
pub enum Connection {
    /// The first one is being opened.
    Joining,
    Connected(Health),
    /// It tries again by itself.
    Interrupted { lasting: Duration, next_try: Duration },
    /// It does not come back by itself, see `Remote::reconnect`.
    Over(Over),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Over {
    /// Nobody answered when joining.
    Unreachable(io::ErrorKind),
    Refused(Refused),
    /// What the host said when it closed.
    Told(Reason),
}

pub struct Remote {
    guest: Arc<Guest>,
    /// Closed once the thread has ended.
    end: Mutex<Receiver<Infallible>>,
}

impl Remote {
    /// `world`: the one that must answer, if it is already known. `token`: given by the login. `wake`: called from another thread each time
    /// an answer, news or something about the connection is there. It must not wait.
    pub fn join(address: Address, world: Option<String>, token: String, wake: impl Fn() + Send + Sync + 'static) -> Remote {
        let (remote, guest, ending) = Remote::new(token, wake);
        std::thread::spawn(move || {
            match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => {
                    runtime.block_on(stay(&guest, &Door::new(address, world)));
                    // a name that is still being looked for is not waited for
                    runtime.shutdown_background();
                }
                Err(e) => guest.end(Over::Unreachable(e.kind())),
            }
            drop(ending);
        });
        remote
    }

    fn new(token: String, wake: impl Fn() + Send + Sync + 'static) -> (Remote, Arc<Guest>, Sender<Infallible>) {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let news = Windows::default();
        news.add(Person { identity: Identity::Here, window: MINE }, wake.clone());
        let present = Present { live: Arc::new(Line::live()), bulk: Arc::new(Line::bulk()), sitting: None, last_id: 0, asked: BTreeMap::new() };
        let guest = Arc::new(Guest {
            wake,
            news,
            myself: Mutex::default(),
            token: Mutex::new(token),
            present: Mutex::new(present),
            state: Mutex::new(State::Joining),
            hurried: Notify::new(),
            is_leaving: AtomicBool::new(false),
            maps: Mutex::default(),
        });
        let (ending, end) = channel();
        (Remote { guest: guest.clone(), end: Mutex::new(end) }, guest, ending)
    }

    /// For the window, to grey out what would be refused and say why; the host checks again. Never waits.
    pub fn check(&self, right: Right) -> Result<(), Refusal> {
        let is_connected = matches!(*lock(&self.guest.state), State::Connected);
        match &*lock(&self.guest.myself) {
            Some(myself) if is_connected => myself.check(right),
            _ => Err(no_connection()),
        }
    }

    /// The account of this window; None until the host said it.
    pub fn myself(&self) -> Option<Myself> {
        lock(&self.guest.myself).clone()
    }

    /// Never waits. Questions are answered in any order, and may not see a change that is not finished.
    pub fn ask<Q: Question + Travels>(&self, question: Q) -> Asked<Q::Answer>
    where
        Q::Answer: Wire,
    {
        self.guest.ask(Kind::Question, Q::NUMBER, question)
    }

    /// Never waits. The changes of a window are made one after the other, in the order in which it asked for them.
    pub fn change<C: Change + Travels>(&self, change: C) -> Asked<C::Done>
    where
        C::Done: Wire,
    {
        self.guest.ask(Kind::Change, C::NUMBER, change)
    }

    /// Changes the host has not answered yet: it may not have received them. Never waits.
    pub fn unanswered_changes(&self) -> usize {
        lock(&self.guest.present).asked.values().filter(|waiting| waiting.kind == Kind::Change).count()
    }

    /// Something about a live document, see `Documents`. Never waits.
    pub fn say(&self, say: Say) {
        self.guest.say(say);
    }

    /// Those that came since the last call, for each frame. Never waits.
    pub fn news(&self) -> Vec<News> {
        self.guest.news.take(MINE)
    }

    /// What shows of one of the `MAPS`: its tiles come one after the other, and again when they change. Never waits. To be said again after
    /// `News::StartAgain`.
    pub fn show_map(&self, map: u8, wanted: WantedTiles) {
        if let Some(shown) = lock(&self.guest.maps).get_mut(map as usize) {
            shown.tiles = wanted.tiles.iter().map(|tile| tile.0).collect();
            let ShownMap { tiles, came, .. } = shown;
            came.retain(|tile, _| tiles.contains(tile));
            shown.has_failed = false;
        }
        if let Some(packet) = Packet::new(Kind::Tiles, &(map, wanted)) {
            lock(&self.guest.present).live.say_latest(Latest::Map(map), packet);
        }
    }

    /// The tiles of a map that came since the last call. Never waits.
    pub fn pictures(&self, map: u8) -> Vec<TileNews> {
        lock(&self.guest.maps).get_mut(map as usize).map(|shown| shown.came.drain().map(|(_, news)| news).collect()).unwrap_or_default()
    }

    /// Whether the host could not draw some of what shows of this map. It tries again by itself. Never waits.
    pub fn has_map_failed(&self, map: u8) -> bool {
        lock(&self.guest.maps).get(map as usize).is_some_and(|shown| shown.has_failed)
    }

    /// Whoever logged in from afar has one.
    pub fn has_password(&self) -> Asked<bool> {
        let (sender, answer) = channel();
        let _ = sender.send(Ok(true));
        Asked::from_afar(answer, || ())
    }

    /// Never waits. The answer is the token to log in with from now on: this window already has it, the others are logged out.
    pub fn change_password(&self, old: String, new: String) -> Asked<Option<String>> {
        let (guest, (sender, answer)) = (self.guest.clone(), channel());
        std::thread::spawn(move || {
            // None: the window is gone
            let change = || -> Option<Result<Option<String>, Refusal>> {
                let offer = match guest.send::<PasswordOffer>(Kind::Question, OFFER_PASSWORD, ()).1.recv().ok()? {
                    Ok(offer) => offer,
                    Err(refusal) => return Some(Err(refusal)),
                };
                let new = match new_password(&offer, &old, &new) {
                    Ok(new) => new,
                    Err(refusal) => return Some(Err(refusal)),
                };
                guest.send::<Option<String>>(Kind::Change, CHANGE_PASSWORD, new).1.recv().ok()
            };
            if let Some(answer) = change() {
                if let Ok(Some(token)) = &answer {
                    *lock(&guest.token) = token.clone();
                }
                let _ = sender.send(answer);
                (guest.wake)();
            }
        });
        Asked::from_afar(answer, || ())
    }

    pub fn connection(&self) -> Connection {
        let health = {
            let live = lock(&self.guest.present).live.clone();
            live.health()
        };
        let now = Instant::now();
        match &*lock(&self.guest.state) {
            State::Joining => Connection::Joining,
            State::Connected => Connection::Connected(health),
            State::Interrupted { since, next_try } => Connection::Interrupted { lasting: now - *since, next_try: next_try.saturating_duration_since(now) },
            State::Over(why) => Connection::Over(why.clone()),
        }
    }

    /// Tries now, also when it was over. `token`: from a new login.
    pub fn reconnect(&self, token: Option<String>) {
        if let Some(token) = token {
            *lock(&self.guest.token) = token;
        }
        self.guest.hurried.notify_one();
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.guest.is_leaving.store(true, Ordering::Relaxed);
        let live = {
            let mut present = lock(&self.guest.present);
            present.asked.clear();
            present.live.clone()
        };
        live.close(Reason::Leaving);
        self.guest.hurried.notify_one();
        let is_connected = matches!(*lock(&self.guest.state), State::Connected);
        if is_connected {
            // the others see this window leave at once instead of in five minutes
            let ended = lock(&self.end).recv_timeout(PARTING);
            if ended == Err(RecvTimeoutError::Timeout) {
                log::info!("left without a goodbye: the line is slow");
            }
        }
    }
}

impl Myself {
    /// As `may`, for the account of a guest.
    fn check(&self, right: Right) -> Result<(), Refusal> {
        if self.is_disabled {
            return Err(Refusal::NoAccount);
        }
        if self.role == Role::Owner || self.rights.has(right) { Ok(()) } else { Err(Refusal::NotAllowed { right, owner: self.owner.clone() }) }
    }
}

fn no_connection() -> Refusal {
    Refusal::Failed(tr!("there is no connection to the host").into())
}

/// Of a change that has no answer: the host may have received it.
fn perhaps_made() -> Refusal {
    Refusal::Failed(tr!("the connection was lost before the answer: look whether it was done").into())
}

fn too_long() -> Refusal {
    Refusal::Failed(tr!("this is too long to be sent to the host").into())
}

/// What the window and the thread of its connections share.
struct Guest {
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Those that wait for this window.
    news: Windows,
    myself: Mutex<Option<Myself>>,
    token: Mutex<String>,
    present: Mutex<Present>,
    state: Mutex<State>,
    /// Asked not to wait for the next try, or to leave.
    hurried: Notify,
    is_leaving: AtomicBool,
    maps: Mutex<[ShownMap; MAPS as usize]>,
}

/// One of the maps of this window.
#[derive(Default)]
struct ShownMap {
    /// What was asked for last: nothing else is kept.
    tiles: HashSet<TileId>,
    /// Those that came and were not taken yet.
    came: HashMap<TileId, TileNews>,
    has_failed: bool,
}

enum State {
    Joining,
    Connected,
    Interrupted { since: Instant, next_try: Instant },
    Over(Over),
}

/// What a guest says of which only the last word counts.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Latest {
    Cursor(DocumentKey),
    /// What shows of a map.
    Map(u8),
}

/// The present sitting. A line calls `Ears::hear` while it is locked itself: nothing that waits for a line to receive may hold this.
struct Present {
    live: Arc<Line<Latest>>,
    bulk: Arc<Line<()>>,
    /// None: the host has not given one yet.
    sitting: Option<String>,
    last_id: u32,
    asked: BTreeMap<u32, Waiting>,
}

type Give = Box<dyn FnOnce(Result<&[u8], Refusal>) -> Result<(), Rubbish> + Send>;

/// Asked of the host, which has not answered yet.
struct Waiting {
    kind: Kind,
    packet: Packet,
    /// Of a long answer, those that came.
    parts: Vec<u8>,
    give: Give,
}

impl Guest {
    fn set_state(&self, state: State) {
        *lock(&self.state) = state;
        (self.wake)();
    }

    /// `next_try`: from now.
    fn interrupt(&self, next_try: Duration) {
        let now = Instant::now();
        {
            let mut state = lock(&self.state);
            let since = match *state {
                State::Interrupted { since, .. } => since,
                _ => now,
            };
            *state = State::Interrupted { since, next_try: now + next_try };
        }
        (self.wake)();
    }

    // ---------------- from the window ----------------

    fn ask<T: Wire + Send + 'static>(self: &Arc<Guest>, kind: Kind, number: u8, content: impl Wire) -> Asked<T> {
        let (id, answer) = self.send(kind, number, content);
        let guest = Arc::downgrade(self);
        Asked::from_afar(answer, move || {
            if let Some(guest) = guest.upgrade() {
                guest.forget(id);
            }
        })
    }

    fn send<T: Wire + Send + 'static>(&self, kind: Kind, number: u8, content: impl Wire) -> (u32, Receiver<Result<T, Refusal>>) {
        let (sender, answer) = channel();
        let mut present = lock(&self.present);
        // once `end` has emptied `asked`, nothing more goes there
        let is_over = matches!(*lock(&self.state), State::Over(_));
        present.last_id = present.last_id.wrapping_add(1);
        let id = present.last_id;
        let refusal = if is_over { Some(no_connection()) } else { None };
        match Packet::new(kind, &(id, (number, content))).filter(|_| refusal.is_none()) {
            None => drop(sender.send(Err(refusal.unwrap_or_else(too_long)))),
            Some(packet) => {
                let give: Give = Box::new(move |answer: Result<&[u8], Refusal>| {
                    let answer = match answer {
                        Ok(bytes) => decode::<Result<T, Refusal>>(bytes)?,
                        Err(refusal) => Err(refusal),
                    };
                    let _ = sender.send(answer);
                    Ok(())
                });
                present.live.say(packet.clone(), None);
                present.asked.insert(id, Waiting { kind, packet, parts: Vec::new(), give });
            }
        }
        (id, answer)
    }

    /// A change is made all the same, and still counts as long as it has no answer.
    fn forget(&self, id: u32) {
        let mut present = lock(&self.present);
        if present.asked.get(&id).is_none_or(|waiting| waiting.kind == Kind::Change) {
            return;
        }
        present.asked.remove(&id);
        if let Some(packet) = Packet::new(Kind::Forget, &id) {
            present.live.say(packet, None);
        }
    }

    fn say(&self, say: Say) {
        let present = lock(&self.present);
        let live = &present.live;
        match &say {
            Say::Cursor { document, .. } => {
                if let Some(packet) = Packet::new(Kind::Latest, &say) {
                    live.say_latest(Latest::Cursor(document.clone()), packet);
                }
            }
            Say::Hurry | Say::CancelWork { .. } => {
                if let Some(packet) = Packet::new(Kind::Say, &say) {
                    live.say(packet, None);
                }
            }
            Say::Open { document, .. } | Say::Close { document } | Say::Change { document, .. } => match Packet::new(Kind::Say, &say) {
                Some(packet) => live.say(packet, matches!(say, Say::Close { .. }).then(|| Latest::Cursor(document.clone())).as_ref()),
                None => {
                    if let Say::Change { number, change, .. } = say {
                        self.news.tell(MINE, News::Refused { document: document.clone(), number, taken: change.saturating_sub(1), because: too_long() });
                    }
                }
            },
        }
    }

    // ---------------- from the host ----------------

    fn answered(&self, id: u32, bytes: &[u8]) -> Result<(), Rubbish> {
        // None: it was no longer wanted
        let waiting = lock(&self.present).asked.remove(&id);
        if let Some(waiting) = waiting {
            (waiting.give)(Ok(bytes))?;
            (self.wake)();
        }
        Ok(())
    }

    /// From the present, with a host who does not know this window.
    fn start_again(&self) {
        let lost = {
            let mut present = lock(&self.present);
            if present.sitting.take().is_none() {
                return;
            }
            present.live = Arc::new(Line::live());
            present.bulk = Arc::new(Line::bulk());
            let (questions, changes) = std::mem::take(&mut present.asked).into_iter().partition::<BTreeMap<_, _>, _>(|(_, waiting)| waiting.kind == Kind::Question);
            for (id, mut waiting) in questions {
                waiting.parts.clear();
                present.live.say(waiting.packet.clone(), None);
                present.asked.insert(id, waiting);
            }
            changes
        };
        for waiting in lost.into_values() {
            let _ = (waiting.give)(Err(perhaps_made()));
        }
        self.news.tell(MINE, News::StartAgain);
        (self.wake)();
    }

    /// Nothing that waits will be answered, nor sent: whoever asked is told so.
    fn end(&self, why: Over) {
        self.set_state(State::Over(why));
        let asked = {
            let mut present = lock(&self.present);
            present.sitting = None;
            present.live = Arc::new(Line::live());
            present.bulk = Arc::new(Line::bulk());
            std::mem::take(&mut present.asked)
        };
        for waiting in asked.into_values() {
            let _ = (waiting.give)(Err(if waiting.kind == Kind::Change { perhaps_made() } else { no_connection() }));
        }
        (self.wake)();
    }

    fn is_leaving(&self) -> bool {
        self.is_leaving.load(Ordering::Relaxed)
    }
}

impl Ears for Guest {
    fn hear(&self, kind: Kind, content: Vec<u8>) -> Result<(), Rubbish> {
        match kind {
            Kind::Answer => {
                let (id, answer) = decode::<(u32, Vec<u8>)>(&content)?;
                self.answered(id, &answer)
            }
            Kind::Part => {
                let (id, (is_last, part)) = decode::<(u32, (bool, Vec<u8>))>(&content)?;
                let whole = {
                    let mut present = lock(&self.present);
                    let Some(waiting) = present.asked.get_mut(&id) else { return Ok(()) };
                    // the host cannot keep more than that for a line
                    if waiting.parts.len() + part.len() > MOST_KEPT {
                        return Err(Rubbish);
                    }
                    waiting.parts.extend(part);
                    is_last.then(|| std::mem::take(&mut waiting.parts))
                };
                whole.map_or(Ok(()), |answer| self.answered(id, &answer))
            }
            Kind::News | Kind::Latest => {
                let news = decode::<News>(&content)?;
                if let News::Account(myself) = &news {
                    *lock(&self.myself) = Some(myself.clone());
                }
                // it wakes the window, if nothing else had
                self.news.tell(MINE, news);
                Ok(())
            }
            Kind::Picture => {
                let (map, news) = decode::<MapNews>(&content)?;
                let mut maps = lock(&self.maps);
                let shown = maps.get_mut(map as usize).ok_or(Rubbish)?;
                shown.has_failed = news.is_none();
                if let Some(mut news) = news {
                    if news.png.as_ref().is_some_and(|png| png.len() > LARGEST_TILE) {
                        return Err(Rubbish);
                    }
                    if !shown.tiles.contains(&news.tile) {
                        // it has left the screen while it was on its way
                        return Ok(());
                    }
                    if news.png.is_none() && let Some(before) = shown.came.get_mut(&news.tile).filter(|before| before.version == news.version) {
                        // the window has not seen it yet
                        news.png = before.png.take();
                    }
                    shown.came.insert(news.tile, news);
                }
                (self.wake)();
                Ok(())
            }
            Kind::Question | Kind::Change | Kind::Forget | Kind::Say | Kind::Tiles => Err(Rubbish),
        }
    }
}

// ---------------- connections ----------------

/// Until the window leaves.
async fn stay(guest: &Guest, dial: &impl Dial) {
    let (mut has_joined, mut tries) = (false, 0);
    while !guest.is_leaving() {
        let why = match open(guest, dial).await {
            Ok((stream, connection)) => {
                has_joined = true;
                guest.set_state(State::Connected);
                let start = Instant::now();
                let ended = talk(guest, dial, stream, connection).await;
                // one that does not last is as good as none
                if start.elapsed() > PATIENCE {
                    tries = 0;
                }
                match ended {
                    Ended::Told(Reason::TooFarBehind) | Ended::Closed(Reason::TooFarBehind) => guest.start_again(),
                    Ended::Told(reason) | Ended::Closed(reason) => {
                        over(guest, Over::Told(reason)).await;
                        continue;
                    }
                    Ended::Silent => guest.interrupt(Duration::ZERO),
                    Ended::Cut(_) | Ended::Replaced => {}
                }
                if start.elapsed() > PATIENCE {
                    continue;
                }
                None
            }
            Err(NotLetIn::Refused(why)) => {
                if let Refused::NotThere(answer) = &why {
                    log::warn!("this is not a world to join: {:?}", answer.chars().take(200).collect::<String>());
                }
                Some(Over::Refused(why))
            }
            Err(NotLetIn::Unreachable(e)) if !has_joined => Some(Over::Unreachable(e.kind())),
            Err(NotLetIn::Over) if !has_joined => Some(Over::Refused(Refused::TooManyWindows)),
            Err(NotLetIn::Unreachable(_) | NotLetIn::Over) => None,
        };
        if let Some(why) = why {
            over(guest, why).await;
            (has_joined, tries) = (false, 0);
            continue;
        }
        let wait = wait_before(tries);
        tries += 1;
        guest.interrupt(wait);
        let _ = timeout(wait, guest.hurried.notified()).await;
    }
}

fn wait_before(tries: usize) -> Duration {
    Duration::from_secs(WAITS[tries.min(WAITS.len() - 1)])
}

/// Until it is asked to come back, or to leave.
async fn over(guest: &Guest, why: Over) {
    // one that hurried while the line was there: it is not about what comes next
    let _ = timeout(Duration::ZERO, guest.hurried.notified()).await;
    if guest.is_leaving() {
        return;
    }
    guest.end(why);
    guest.hurried.notified().await;
    guest.news.tell(MINE, News::StartAgain);
    guest.set_state(State::Joining);
}

/// Opens Live: the stream, and the number of its connection.
async fn open<D: Dial>(guest: &Guest, dial: &D) -> Result<(D::Stream, u64), NotLetIn> {
    let (live, sitting) = {
        let present = lock(&guest.present);
        (present.live.clone(), present.sitting.clone())
    };
    let token = lock(&guest.token).clone();
    let opening = timeout(TRY, dial.dial(LineKind::Live, sitting.clone().map(|sitting| (sitting, live.received())), token));
    tokio::pin!(opening);
    let opened = match timeout(PATIENCE, &mut opening).await {
        Ok(opened) => opened,
        Err(_) => {
            let is_joining = matches!(*lock(&guest.state), State::Joining);
            if !is_joining {
                guest.interrupt(Duration::ZERO);
            }
            opening.await
        }
    };
    let opened = opened.map_err(|_| NotLetIn::Unreachable(io::ErrorKind::TimedOut.into()))??;
    if sitting.is_some_and(|sitting| sitting != opened.sitting) {
        guest.start_again();
    }
    let live = {
        let mut present = lock(&guest.present);
        present.sitting = Some(opened.sitting);
        present.live.clone()
    };
    match live.attach(opened.received) {
        Some(attached) => Ok((opened.stream, attached.connection)),
        // out of step, or leaving
        None => {
            guest.start_again();
            Err(NotLetIn::Unreachable(io::ErrorKind::InvalidData.into()))
        }
    }
}

async fn talk<D: Dial>(guest: &Guest, dial: &D, stream: D::Stream, connection: u64) -> Ended {
    let (live, bulk, sitting) = {
        let present = lock(&guest.present);
        (present.live.clone(), present.bulk.clone(), present.sitting.clone().unwrap_or_default())
    };
    tokio::select! {
        ended = live.keep(stream, connection, guest) => ended,
        never = keep_bulk(guest, dial, &live, &bulk, sitting) => match never {},
    }
}

/// As long as Live is there. Its cuts are nobody's business: pictures only come later.
async fn keep_bulk(guest: &Guest, dial: &impl Dial, live: &Line<Latest>, bulk: &Line<()>, sitting: String) -> Infallible {
    let mut tries = 0;
    loop {
        let start = Instant::now();
        let token = lock(&guest.token).clone();
        if let Ok(Ok(opened)) = timeout(TRY, dial.dial(LineKind::Bulk, Some((sitting.clone(), bulk.received())), token)).await
            && let Some(attached) = bulk.attach(opened.received)
            && let Ended::Closed(reason) = bulk.keep(opened.stream, attached.connection, guest).await
        {
            live.close(reason);
        }
        if start.elapsed() > PATIENCE * 10 {
            tries = 0;
        }
        sleep(wait_before(tries)).await;
        tries += 1;
    }
}

#[cfg(test)]
mod tests;
