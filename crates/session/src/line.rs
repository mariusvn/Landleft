//! A line between two landleft: what each side has to say, whatever happens to the connections under it.
//!
//! - A `Line` lasts as long as a guest stays, connections come and go: `attach` says where the last one stopped, `keep` holds the new
//!   one until it ends. A guest has two lines, so that a picture never holds up a letter: Live, and Bulk (`Line::bulk`).
//! - Two kinds of news. What is **kept** arrives once and in order, also after a cut: it is only forgotten once the other side said
//!   that it had it. Of what is **latest only**, the last one replaces the one that waits, and is not sent into a line that is stuck;
//!   it always arrives in the end, perhaps twice if the line was cut.
//! - A packet is the length of its content, its kind, its content. The other side counts what it receives and says how far it is.
//! - Bulk only has on its way what the line carries in a short while: the rest of the line is for Live, and what is no longer wanted
//!   can still be taken back.
//! - One task for each connection: what guards the server only wakes the last one that waited for it.

use crate::lock;
use crate::wire::{decode, wire, Reader, Rubbish, Wire};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::watch;
use tokio::time::{sleep, sleep_until, timeout, Instant};

/// Between two signs of life. Short enough for a silence of three seconds not to pass for a cut.
const BEAT: Duration = Duration::from_secs(1);
/// Without a byte from the other side for this long, the connection is given up.
pub const SILENCE: Duration = Duration::from_secs(5);
/// For a goodbye to get through.
const PARTING: Duration = Duration::from_secs(1);
/// What was received is said after this long, or this many bytes.
const TELL_AFTER: Duration = Duration::from_millis(20);
const TELL_EACH: u64 = 8 * 1024;
/// What waits for the other side to have it. Beyond, it starts again from the present.
pub(crate) const MOST_KEPT: usize = 32 << 20;
/// Small packets sent together.
const TOGETHER: usize = 16 * 1024;
/// Bytes sent at once: 33 ms on a line of 1 Mbit/s.
const PIECE: usize = 4 * 1024;
const READ_AT_ONCE: usize = 64 * 1024;
/// Pictures that wait on Bulk: enough for the line never to be idle, few enough to be those that show.
const AHEAD: usize = 4;

/// Length of the content, then kind.
const HEAD: usize = 5;
/// Kinds of the line itself: neither counted nor kept.
const ALIVE: u8 = 0;
const RECEIVED: u8 = 1;
const GOODBYE: u8 = 2;
const FIRST_KIND: u8 = 3;
const LARGEST_OF_LINE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Question,
    Change,
    /// A question whose answer is no longer wanted.
    Forget,
    Answer,
    /// Of an answer too long for one packet.
    Part,
    Say,
    News,
    /// Of `Say` or `News`, what the next one replaces.
    Latest,
    /// What a guest looks at.
    Tiles,
    Picture,
}

impl Kind {
    const ALL: [Kind; 10] = [Kind::Question, Kind::Change, Kind::Forget, Kind::Answer, Kind::Part, Kind::Say, Kind::News, Kind::Latest, Kind::Tiles, Kind::Picture];

    fn from_number(number: u8) -> Option<Kind> {
        Kind::ALL.get(number.checked_sub(FIRST_KIND)? as usize).copied()
    }

    /// Bytes of its content.
    pub fn largest(self) -> usize {
        match self {
            Kind::Forget => 64,
            Kind::Answer | Kind::Part | Kind::Latest | Kind::Tiles => 70 << 10,
            // a style travels with some of them
            Kind::Question => 1 << 20,
            // a long document that is pasted or imported
            Kind::Change | Kind::Say => 4 << 20,
            // a whole live document is larger than its text
            Kind::News | Kind::Picture => 16 << 20,
        }
    }

    /// The others are latest only.
    fn is_kept(self) -> bool {
        !matches!(self, Kind::Latest | Kind::Tiles | Kind::Picture)
    }
}

/// Why a side closes for good.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    /// The world is being closed.
    Stopping,
    /// The guest leaves.
    Leaving,
    /// The account was disabled.
    Disabled,
    /// The way in of this guest is no longer valid: a new password, or logged out.
    LoggedOut,
    /// Too much waits for the other side: it must start again from the present.
    TooFarBehind,
    /// What came makes no sense.
    Misunderstood,
}
wire!(enum Reason { 0 Stopping, 1 Leaving, 2 Disabled, 3 LoggedOut, 4 TooFarBehind, 5 Misunderstood });

impl Reason {
    /// Goodbye comes after what was still to be said.
    fn lets_finish(self) -> bool {
        matches!(self, Reason::Stopping | Reason::Leaving)
    }
}

/// How a connection ended.
#[derive(Debug)]
pub enum Ended {
    /// Broken: another one can follow.
    Cut(io::Error),
    /// Nothing came for `SILENCE`: another one can follow.
    Silent,
    /// Another one took its place.
    Replaced,
    /// The other side said why. This is the end of the line.
    Told(Reason),
    /// This side closed the line.
    Closed(Reason),
}

impl From<Rubbish> for Ended {
    fn from(_: Rubbish) -> Ended {
        Ended::Closed(Reason::Misunderstood)
    }
}

/// Ready to be sent, to one or to many.
#[derive(Clone)]
pub struct Packet {
    kind: Kind,
    bytes: Arc<Vec<u8>>,
}

impl Packet {
    /// None: larger than the other side would accept.
    pub fn new(kind: Kind, content: &impl Wire) -> Option<Packet> {
        let mut bytes = Vec::new();
        let length = frame(FIRST_KIND + kind as u8, content, &mut bytes);
        (length <= kind.largest()).then(|| Packet { kind, bytes: Arc::new(bytes) })
    }
}

/// Gives the length of the content.
fn frame(number: u8, content: &impl Wire, out: &mut Vec<u8>) -> usize {
    let start = out.len();
    out.extend([0, 0, 0, 0, number]);
    content.put(out);
    let length = out.len() - start - HEAD;
    out[start..start + 4].copy_from_slice(&(length as u32).to_le_bytes());
    length
}

/// Who receives.
pub trait Ears: Send + Sync {
    /// Must not wait, but may say something. Two connections of a line never call it at the same time, nor out of order.
    fn hear(&self, kind: Kind, content: Vec<u8>) -> Result<(), Rubbish>;

    /// Awaited before each packet: whoever sends more than can be done is slowed down by it.
    fn ready(&self) -> impl Future<Output = ()> + Send {
        async {}
    }
}

/// Where a connection starts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Attached {
    /// Of this connection, for `Line::keep`.
    pub connection: u64,
    /// What this side has, to be told to the other one.
    pub received: u64,
}

/// For the connection light.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Health {
    /// There and back; None: not measured yet.
    pub delay: Option<Duration>,
    pub silent_for: Duration,
    /// How long the other side has not had the oldest thing that must reach it.
    pub waiting_for: Duration,
}

/// How many Bulk lines have something on its way now. Those of a host go through the same router: they share what may wait there.
pub type Crowd = Arc<AtomicUsize>;

/// `K` tells apart what is latest only: one place for each.
pub struct Line<K> {
    is_bulk: bool,
    crowd: Crowd,
    /// When both are needed, `hearing` is locked first.
    hearing: Mutex<Hearing>,
    speaking: Mutex<Speaking<K>>,
    /// There may be something to do for whoever speaks.
    changed: watch::Sender<()>,
}

struct Hearing {
    connection: u64,
    /// Kept packets received since the line exists.
    kept: u64,
}

struct Speaking<K> {
    closing: Option<Reason>,
    /// Those the other side has not said it had, and since when.
    kept: VecDeque<(Instant, Packet)>,
    kept_bytes: usize,
    /// Those it had, since the line exists.
    acknowledged: u64,
    replaceable: VecDeque<(K, Packet)>,
    present: Present<K>,
}

/// Of the present connection.
struct Present<K> {
    connection: u64,
    started: Instant,
    /// How many of `kept` it took.
    taken: usize,
    /// Those it took that are latest only, and where they end on the way: said again by the next connection if they were lost.
    replaceable: VecDeque<(u64, K, Packet)>,
    way: Way,
    /// On Bulk, long answers and pictures take turns.
    is_turn_of_replaceable: bool,
    alive_at: Instant,
    last_heard: Instant,
    heard: u64,
    heard_kept: u64,
    /// What `heard` was when the other side was last told.
    told: u64,
    tell_at: Option<Instant>,
    /// The clock of the other side, and when it was heard.
    clock_heard: Option<(u32, Instant)>,
    delay: Option<Duration>,
}

impl<K> Present<K> {
    fn new(connection: u64, heard_kept: u64, crowd: &Crowd) -> Present<K> {
        let now = Instant::now();
        Present {
            connection,
            started: now,
            taken: 0,
            replaceable: VecDeque::new(),
            way: Way::new(now, crowd.clone()),
            is_turn_of_replaceable: false,
            alive_at: now,
            last_heard: now,
            heard: 0,
            heard_kept,
            told: 0,
            tell_at: None,
            clock_heard: None,
            delay: None,
        }
    }

    fn clock(&self, now: Instant) -> u32 {
        (now - self.started).as_millis() as u32
    }
}

enum Next {
    /// `traffic` is counted, the line's own packets are not.
    Say { of_line: Vec<u8>, traffic: Vec<u8> },
    Goodbye(Vec<u8>, Reason),
    Wait(Instant),
    Replaced,
}

impl<K: PartialEq + Send> Line<K> {
    pub fn live() -> Line<K> {
        Line::new(false, Crowd::default())
    }

    pub fn bulk() -> Line<K> {
        Line::new(true, Crowd::default())
    }

    /// `crowd`: that of all the Bulk lines of a host.
    pub fn bulk_among(crowd: &Crowd) -> Line<K> {
        Line::new(true, crowd.clone())
    }

    fn new(is_bulk: bool, crowd: Crowd) -> Line<K> {
        let present = Present::new(0, 0, &crowd);
        let speaking = Speaking { closing: None, kept: VecDeque::new(), kept_bytes: 0, acknowledged: 0, replaceable: VecDeque::new(), present };
        Line { is_bulk, crowd, hearing: Mutex::new(Hearing { connection: 0, kept: 0 }), speaking: Mutex::new(speaking), changed: watch::Sender::new(()) }
    }

    // ---------------- for whoever has something to say; none of it waits ----------------

    /// Kept. `ends`: what waits under this key is out of date.
    pub fn say(&self, packet: Packet, ends: Option<&K>) {
        debug_assert!(packet.kind.is_kept());
        let mut speaking = lock(&self.speaking);
        if speaking.closing.is_some() {
            return;
        }
        if let Some(key) = ends {
            speaking.replaceable.retain(|(waiting, _)| waiting != key);
            speaking.present.replaceable.retain(|(_, sent, _)| sent != key);
        }
        speaking.kept_bytes += packet.bytes.len();
        speaking.kept.push_back((Instant::now(), packet));
        if speaking.kept_bytes > MOST_KEPT {
            speaking.close(Reason::TooFarBehind);
        }
        drop(speaking);
        self.changed.send_replace(());
    }

    /// Latest only: takes the place of what waits under the same key.
    pub fn say_latest(&self, key: K, packet: Packet) {
        debug_assert!(!packet.kind.is_kept());
        let mut speaking = lock(&self.speaking);
        if speaking.closing.is_some() {
            return;
        }
        match speaking.replaceable.iter_mut().find(|(waiting, _)| *waiting == key) {
            Some((_, waiting)) => *waiting = packet,
            None => speaking.replaceable.push_back((key, packet)),
        }
        drop(speaking);
        self.changed.send_replace(());
    }

    /// Takes back what waits and is latest only, unless it is still wanted.
    pub fn retain_latest(&self, is_wanted: impl Fn(&K) -> bool) {
        lock(&self.speaking).replaceable.retain(|(key, _)| is_wanted(key));
    }

    /// Whether one more packet that is latest only would leave soon.
    pub fn has_place(&self) -> bool {
        let speaking = lock(&self.speaking);
        speaking.closing.is_none() && speaking.replaceable.len() < AHEAD
    }

    /// Waits until then.
    pub async fn place(&self) {
        let mut changed = self.changed.subscribe();
        loop {
            // before looking: what changes from here on is not missed
            changed.mark_unchanged();
            if self.has_place() {
                return;
            }
            let _ = changed.changed().await;
        }
    }

    /// For good. Without a connection, the next one will not be let in.
    pub fn close(&self, reason: Reason) {
        let mut speaking = lock(&self.speaking);
        speaking.close(reason);
        if self.is_bulk {
            // nobody will look at these pictures
            speaking.replaceable.clear();
        }
        drop(speaking);
        self.changed.send_replace(());
    }

    pub fn health(&self) -> Health {
        let speaking = lock(&self.speaking);
        let now = Instant::now();
        Health {
            delay: speaking.present.delay,
            silent_for: now - speaking.present.last_heard,
            waiting_for: speaking.kept.front().map_or(Duration::ZERO, |&(since, _)| now - since),
        }
    }

    // ---------------- connections ----------------

    /// Kept packets this side has, for the other one to know where to start again.
    pub fn received(&self) -> u64 {
        lock(&self.hearing).kept
    }

    /// A new connection starts, the one before is over. `received`: what the other side has. None: this line cannot go on with it.
    pub fn attach(&self, received: u64) -> Option<Attached> {
        let mut hearing = lock(&self.hearing);
        let mut speaking = lock(&self.speaking);
        if speaking.closing.is_some() {
            return None;
        }
        speaking.acknowledge(received).ok()?;
        hearing.connection += 1;
        let before = std::mem::replace(&mut speaking.present, Present::new(hearing.connection, hearing.kept, &self.crowd));
        // the last ones first: under each key, only the latest is said again
        for (_, key, packet) in before.replaceable.into_iter().rev() {
            if speaking.replaceable.iter().all(|(waiting, _)| *waiting != key) {
                speaking.replaceable.push_front((key, packet));
            }
        }
        self.changed.send_replace(());
        Some(Attached { connection: hearing.connection, received: hearing.kept })
    }

    /// Speaks and listens until the connection ends.
    pub async fn keep(&self, stream: impl AsyncRead + AsyncWrite + Unpin + Send, connection: u64, ears: &impl Ears) -> Ended {
        let (reading, mut writing) = tokio::io::split(stream);
        let mut reading = BufReader::with_capacity(READ_AT_ONCE, reading);
        let listening = async {
            let Err(ended) = self.listen(&mut reading, connection, ears).await;
            if let Ended::Closed(reason) = ended {
                // whoever speaks says why, and ends
                self.close(reason);
                std::future::pending::<()>().await;
            }
            ended
        };
        let ended = tokio::select! {
            ended = self.speak(&mut writing, connection) => ended,
            ended = listening => ended,
            ended = self.stop_waiting_to_close() => ended,
        };
        {
            let mut speaking = lock(&self.speaking);
            if speaking.present.connection == connection {
                // what was on its way no longer is
                speaking.present.way.leave_crowd();
            }
        }
        if matches!(ended, Ended::Told(_) | Ended::Closed(_)) {
            // closing on top of what was not read resets the connection, and the other side may lose the reason
            let _ = timeout(PARTING, async {
                let _ = writing.shutdown().await;
                let _ = tokio::io::copy(&mut reading, &mut tokio::io::sink()).await;
            })
            .await;
        }
        ended
    }

    /// The other side may no longer read.
    async fn stop_waiting_to_close(&self) -> Ended {
        let mut changed = self.changed.subscribe();
        loop {
            let closing = lock(&self.speaking).closing;
            if let Some(reason) = closing {
                sleep(PARTING).await;
                return Ended::Closed(reason);
            }
            let _ = changed.changed().await;
        }
    }

    // ---------------- speaking ----------------

    async fn speak(&self, writing: &mut (impl AsyncWrite + Unpin), connection: u64) -> Ended {
        let mut changed = self.changed.subscribe();
        loop {
            // before looking: what changes from here on is not missed
            changed.mark_unchanged();
            match self.next(connection) {
                Next::Say { of_line, traffic } => {
                    if self.is_bulk && !traffic.is_empty() {
                        // it left a place, see `place`
                        self.changed.send_replace(());
                    }
                    if let Err(ended) = self.send(writing, connection, &of_line, &traffic, &mut changed).await {
                        return ended;
                    }
                }
                Next::Goodbye(bytes, reason) => {
                    return match send_all(writing, &bytes).await {
                        Ok(()) => Ended::Closed(reason),
                        Err(e) => Ended::Cut(e),
                    };
                }
                Next::Wait(until) => {
                    tokio::select! {
                        _ = changed.changed() => {}
                        () = sleep_until(until) => {}
                    }
                }
                Next::Replaced => return Ended::Replaced,
            }
        }
    }

    fn next(&self, connection: u64) -> Next {
        let now = Instant::now();
        let mut speaking = lock(&self.speaking);
        let speaking = &mut *speaking;
        let present = &mut speaking.present;
        if present.connection != connection {
            return Next::Replaced;
        }
        let mut of_line = Vec::new();
        if present.tell_at.is_some_and(|at| at <= now) {
            frame(RECEIVED, &(present.heard_kept, present.heard), &mut of_line);
            present.told = present.heard;
            present.tell_at = None;
        }
        if present.alive_at <= now {
            let heard = present.clock_heard.map(|(clock, at)| (clock, (now - at).as_millis() as u32));
            frame(ALIVE, &(present.clock(now), heard), &mut of_line);
            present.alive_at = now + BEAT;
        }
        if let Some(reason) = speaking.closing.filter(|reason| !reason.lets_finish() || speaking.has_said_all()) {
            frame(GOODBYE, &reason, &mut of_line);
            return Next::Goodbye(of_line, reason);
        }
        let traffic = if self.is_bulk { speaking.next_of_bulk() } else { speaking.next_of_live(now) };
        if of_line.is_empty() && traffic.is_empty() {
            let present = &speaking.present;
            return Next::Wait(present.tell_at.map_or(present.alive_at, |at| at.min(present.alive_at)));
        }
        Next::Say { of_line, traffic }
    }

    async fn send(&self, writing: &mut (impl AsyncWrite + Unpin), connection: u64, of_line: &[u8], traffic: &[u8], changed: &mut watch::Receiver<()>) -> Result<(), Ended> {
        if !of_line.is_empty() {
            send_all(writing, of_line).await.map_err(Ended::Cut)?;
        }
        for piece in traffic.chunks(PIECE) {
            self.take_room(connection, piece.len(), changed).await?;
            send_all(writing, piece).await.map_err(Ended::Cut)?;
        }
        Ok(())
    }

    /// Counts what is about to be sent; on Bulk, once there is room for it.
    async fn take_room(&self, connection: u64, bytes: usize, changed: &mut watch::Receiver<()>) -> Result<(), Ended> {
        loop {
            changed.mark_unchanged();
            {
                let mut speaking = lock(&self.speaking);
                let present = &mut speaking.present;
                if present.connection != connection {
                    return Err(Ended::Replaced);
                }
                if !self.is_bulk || present.way.has_room() {
                    present.way.send(bytes, Instant::now());
                    return Ok(());
                }
            }
            let _ = changed.changed().await;
        }
    }

    // ---------------- listening ----------------

    /// `Closed`: what came makes no sense.
    async fn listen(&self, reading: &mut (impl AsyncRead + Unpin), connection: u64, ears: &impl Ears) -> Result<Infallible, Ended> {
        loop {
            ears.ready().await;
            let mut head = Vec::with_capacity(HEAD);
            self.read(reading, &mut head, HEAD, connection, false).await?;
            let mut head = Reader::new(&head);
            let (length, number) = (u32::get(&mut head)? as usize, u8::get(&mut head)?);
            let kind = Kind::from_number(number);
            if (number >= FIRST_KIND && kind.is_none()) || length > kind.map_or(LARGEST_OF_LINE, Kind::largest) {
                return Err(Rubbish.into());
            }
            if kind.is_some() {
                self.count(connection, HEAD)?;
            }
            let mut content = Vec::new();
            self.read(reading, &mut content, length, connection, kind.is_some()).await?;
            match kind {
                Some(kind) => self.hear(connection, kind, content, ears)?,
                None => self.hear_of_line(connection, number, &content)?,
            }
        }
    }

    async fn read(&self, reading: &mut (impl AsyncRead + Unpin), content: &mut Vec<u8>, length: usize, connection: u64, is_traffic: bool) -> Result<(), Ended> {
        while content.len() < length {
            let left = length - content.len();
            // as it comes: a length alone takes no memory
            content.reserve(left.min(READ_AT_ONCE));
            let read = match timeout(SILENCE, (&mut *reading).take(left as u64).read_buf(content)).await {
                Err(_) => return Err(Ended::Silent),
                Ok(Err(e)) => return Err(Ended::Cut(e)),
                Ok(Ok(0)) => return Err(Ended::Cut(io::ErrorKind::UnexpectedEof.into())),
                Ok(Ok(read)) => read,
            };
            self.count(connection, if is_traffic { read } else { 0 })?;
        }
        Ok(())
    }

    /// Any byte is a sign of life: a large packet takes its time on a slow line.
    fn count(&self, connection: u64, bytes: usize) -> Result<(), Ended> {
        let now = Instant::now();
        let mut speaking = lock(&self.speaking);
        let present = &mut speaking.present;
        if present.connection != connection {
            return Err(Ended::Replaced);
        }
        present.last_heard = now;
        present.heard += bytes as u64;
        if bytes > 0 {
            present.tell_at = Some(if present.heard - present.told >= TELL_EACH { now } else { present.tell_at.unwrap_or(now + TELL_AFTER) });
            self.changed.send_replace(());
        }
        Ok(())
    }

    fn hear(&self, connection: u64, kind: Kind, content: Vec<u8>, ears: &impl Ears) -> Result<(), Ended> {
        let mut hearing = lock(&self.hearing);
        if hearing.connection != connection {
            return Err(Ended::Replaced);
        }
        ears.hear(kind, content)?;
        if kind.is_kept() {
            hearing.kept += 1;
            let mut speaking = lock(&self.speaking);
            speaking.present.heard_kept = hearing.kept;
            speaking.present.tell_at.get_or_insert(Instant::now() + TELL_AFTER);
            self.changed.send_replace(());
        }
        Ok(())
    }

    fn hear_of_line(&self, connection: u64, number: u8, content: &[u8]) -> Result<(), Ended> {
        let now = Instant::now();
        let mut speaking = lock(&self.speaking);
        if speaking.present.connection != connection {
            return Err(Ended::Replaced);
        }
        match number {
            ALIVE => {
                let (clock, echo) = decode::<(u32, Option<(u32, u32)>)>(content)?;
                let present = &mut speaking.present;
                present.clock_heard = Some((clock, now));
                if let Some((mine, held)) = echo {
                    present.delay = Some(Duration::from_millis(present.clock(now).saturating_sub(mine).saturating_sub(held).into()));
                }
            }
            RECEIVED => {
                let (kept, bytes) = decode::<(u64, u64)>(content)?;
                speaking.acknowledge(kept)?;
                let present = &mut speaking.present;
                present.way.acknowledge(bytes, now)?;
                while present.replaceable.pop_front_if(|(end, ..)| *end <= bytes).is_some() {}
                self.changed.send_replace(());
            }
            _ => return Err(Ended::Told(decode(content)?)),
        }
        Ok(())
    }
}

async fn send_all(writing: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    writing.write_all(bytes).await?;
    // HTTPS keeps what the system could not take
    writing.flush().await
}

impl<K> Speaking<K> {
    fn close(&mut self, reason: Reason) {
        if self.closing.is_some() {
            return;
        }
        self.closing = Some(reason);
        if !reason.lets_finish() {
            self.kept.clear();
            self.replaceable.clear();
        }
    }

    fn has_said_all(&self) -> bool {
        self.present.taken == self.kept.len() && self.replaceable.is_empty()
    }

    /// `kept`: how many the other side has, since the line exists.
    fn acknowledge(&mut self, kept: u64) -> Result<(), Rubbish> {
        if self.closing.is_some_and(|reason| !reason.lets_finish()) {
            return Ok(());
        }
        let new = kept.checked_sub(self.acknowledged).filter(|&new| new <= self.present.taken as u64).ok_or(Rubbish)?;
        for (_, packet) in self.kept.drain(..new as usize) {
            self.kept_bytes -= packet.bytes.len();
        }
        self.present.taken -= new as usize;
        self.acknowledged = kept;
        Ok(())
    }

    fn take_kept(&mut self, out: &mut Vec<u8>) -> bool {
        let Some((_, packet)) = self.kept.get(self.present.taken) else { return false };
        out.extend_from_slice(&packet.bytes);
        self.present.taken += 1;
        true
    }

    fn take_replaceable(&mut self, out: &mut Vec<u8>) -> bool {
        let Some((key, packet)) = self.replaceable.pop_front() else { return false };
        out.extend_from_slice(&packet.bytes);
        self.present.replaceable.push_back((self.present.way.sent + out.len() as u64, key, packet));
        true
    }

    fn next_of_live(&mut self, now: Instant) -> Vec<u8> {
        let mut traffic = Vec::new();
        while traffic.len() < TOGETHER && self.take_kept(&mut traffic) {}
        if !self.present.way.is_stuck(now) {
            while traffic.len() < TOGETHER && self.take_replaceable(&mut traffic) {}
        }
        traffic
    }

    /// One at a time: the others can still be taken back.
    fn next_of_bulk(&mut self) -> Vec<u8> {
        let mut traffic = Vec::new();
        if self.present.way.has_room() {
            let is_turn_of_replaceable = self.present.is_turn_of_replaceable;
            self.present.is_turn_of_replaceable = !is_turn_of_replaceable;
            if is_turn_of_replaceable {
                let _ = self.take_replaceable(&mut traffic) || self.take_kept(&mut traffic);
            } else {
                let _ = self.take_kept(&mut traffic) || self.take_replaceable(&mut traffic);
            }
        }
        traffic
    }
}

// ---------------- what is on its way ----------------

/// What Bulk may have on its way at the start, at least and at most. The first two are for all the lines of a `Crowd` together.
const FIRST_BUDGET: u64 = 32 << 10;
const SMALLEST_BUDGET: u64 = 16 << 10;
const LARGEST_BUDGET: u64 = 4 << 20;
/// What a budget gains with each trip, once it no longer grows fast.
const BUDGET_STEP: u64 = 8 << 10;
/// How long bytes wait for each other in the routers: what a letter then waits too. Beyond the first, Bulk no longer grows fast;
/// beyond the second, it sends less.
const SHORT_QUEUE: Duration = Duration::from_millis(30);
const LONG_QUEUE: Duration = Duration::from_millis(100);
/// Later than usual by this much, or that much while nothing is usual yet: the line is stuck.
const STUCK: Duration = Duration::from_millis(200);
const FIRST_TRIP: Duration = Duration::from_millis(500);

struct Way {
    crowd: Crowd,
    is_in_crowd: bool,
    sent: u64,
    received: u64,
    /// Where each piece ends, and when it left.
    pieces: VecDeque<(u64, Instant)>,
    /// From leaving to being known as received. What is above it is waiting.
    shortest_trip: Option<Duration>,
    budget: u64,
    is_growing_fast: bool,
    /// The last correction shows from here on.
    steady_from: Instant,
}

impl Way {
    fn new(now: Instant, crowd: Crowd) -> Way {
        let budget = FIRST_BUDGET / (crowd.load(Ordering::Relaxed) as u64 + 1);
        Way { crowd, is_in_crowd: false, sent: 0, received: 0, pieces: VecDeque::new(), shortest_trip: None, budget, is_growing_fast: true, steady_from: now }
    }

    fn leave_crowd(&mut self) {
        if std::mem::take(&mut self.is_in_crowd) {
            self.crowd.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn has_room(&self) -> bool {
        self.sent - self.received < self.budget
    }

    fn is_stuck(&self, now: Instant) -> bool {
        self.pieces.front().is_some_and(|&(_, left)| now - left > self.shortest_trip.map_or(FIRST_TRIP, |trip| trip + STUCK))
    }

    fn send(&mut self, bytes: usize, now: Instant) {
        if !std::mem::replace(&mut self.is_in_crowd, true) {
            self.crowd.fetch_add(1, Ordering::Relaxed);
        }
        self.sent += bytes as u64;
        self.pieces.push_back((self.sent, now));
    }

    /// `received`: bytes the other side has, of this connection.
    fn acknowledge(&mut self, received: u64, now: Instant) -> Result<(), Rubbish> {
        if received < self.received || received > self.sent {
            return Err(Rubbish);
        }
        let (was_full, new) = (!self.has_room(), received - self.received);
        let crowd = self.crowd.load(Ordering::Relaxed).max(1) as u64;
        self.received = received;
        if received == self.sent {
            self.leave_crowd();
        }
        let mut trip = None;
        while let Some((_, left)) = self.pieces.pop_front_if(|(end, _)| *end <= received) {
            trip = Some(now - left);
        }
        let Some(trip) = trip else { return Ok(()) };
        let shortest = self.shortest_trip.map_or(trip, |shortest| shortest.min(trip));
        self.shortest_trip = Some(shortest);
        let waited = trip - shortest;
        self.is_growing_fast &= waited <= SHORT_QUEUE;
        if waited > LONG_QUEUE {
            if now >= self.steady_from {
                self.budget = (self.budget * 3 / 4).max(SMALLEST_BUDGET / crowd).max(1);
                self.steady_from = now + trip;
            }
        } else if was_full {
            // twice as much after each trip, then a step more
            let more = if self.is_growing_fast { new } else { (BUDGET_STEP * new / self.budget / crowd).max(1) };
            self.budget = (self.budget + more).min(LARGEST_BUDGET);
        }
        Ok(())
    }
}

impl Drop for Way {
    fn drop(&mut self) {
        self.leave_crowd();
    }
}

#[cfg(test)]
mod tests;
