//! The pictures of an open world, for its server and its window: drawn when someone asks, kept until what they show changes.
//!
//! - Several threads draw, each with its `Painter`. A block is drawn once however many ask for it, and what the server is
//!   waited for alternates with what the window shows.
//! - A picture is current as long as nothing changed in the frame it was drawn from (`View::frame`): `World::redrawn_since`
//!   tells what each upload changed. The last pictures stay in memory; their tiles also go to the disk (`disk`).
//! - Several programs may write the same world: every answer to the server is checked against its last revision, and the
//!   window has it checked once a second.

use crate::disk::{self, Disk, Moment};
use crate::view::{blocks_touched, MAX_MARGIN};
use crate::{Block, Compression, Fonts, Icons, Image, Painter, Style, TILE};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::{Base, Redrawn, Revision, World};

/// A block as it was last drawn.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    /// Another one each time the block is drawn: tells that a texture must be sent again.
    pub number: u64,
    /// False once the world or the style changed: better than nothing until the next one comes.
    pub is_current: bool,
}

/// The file of a tile.
pub type Png = Result<Arc<Vec<u8>>, Arc<store::Error>>;

#[derive(Clone, Debug)]
pub struct TileLimits {
    /// Processor cores used at most.
    pub cores: usize,
    /// Bytes of pictures kept in memory, but for those on screen, which always are.
    pub memory: u64,
    /// The file where tiles are kept from one run to the next. None: they are not.
    pub file: Option<PathBuf>,
    /// Bytes of tiles in it, all worlds together.
    pub disk: u64,
}

impl Default for TileLimits {
    /// Half of the cores, so that the computer can still be used.
    fn default() -> TileLimits {
        let cores = std::thread::available_parallelism().map_or(2, |cores| cores.get() / 2).max(2);
        TileLimits { cores, memory: 512 << 20, file: None, disk: 2 << 30 }
    }
}

/// What a listener is told once the pictures it touches are known to be stale.
#[derive(Clone, PartialEq, Debug)]
pub struct WorldChange {
    pub revision: Revision,
    /// Where the drawing changed. None: everywhere, since the style or the settings of the world did.
    pub areas: Option<Vec<Redrawn>>,
}

/// What the service did and holds, for tests, measures and the curious.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Usage {
    /// Bytes of pictures.
    pub memory: u64,
    /// Blocks drawn since the start.
    pub drawn: u64,
    pub threads: usize,
}

/// More cores than this do not make one block come sooner.
const MOST_CORES_FOR_ONE: usize = 8;
/// How often a world that is looked at is asked whether another program changed it.
const LOOK_PERIOD: Duration = Duration::from_secs(1);
/// Before drawing again for the window what could not be drawn.
const FAILURE_PAUSE: Duration = Duration::from_secs(5);

/// A style as it is served.
#[derive(Clone)]
struct Look {
    /// Its word in the address of a tile.
    address: String,
    style: Arc<Style>,
    /// How the disk knows it.
    kept: Arc<disk::Look>,
}

impl Look {
    fn new(address: &str, style: Style, signature: u64, base: Base) -> Look {
        let kept = kept(style.to_string(), signature, base);
        Look { address: address.to_string(), style: Arc::new(style), kept }
    }
}

fn kept(text: String, signature: u64, base: Base) -> Arc<disk::Look> {
    let mut hasher = DefaultHasher::new();
    (signature, &text, base == Base::Land).hash(&mut hasher);
    Arc::new(disk::Look { name: format!("{:016x}", hasher.finish()), text })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    /// Rank of the look; 0 for the usual one.
    look: usize,
    block: Block,
    scale: u32,
    /// The world as it was at this revision; None: as it is now. Only for the window.
    at: Option<Revision>,
}

/// The date the window shows, if it is not today.
struct Past {
    revision: Revision,
    /// What changed since. Everywhere else the present pictures are right.
    areas: Vec<Redrawn>,
    /// Whether these areas touch a block: asked at each frame, and slow to find.
    touched: HashMap<Block, bool>,
}

struct Drawn {
    picture: Picture,
    revision: Revision,
    used: u64,
}

/// Someone who waits for a tile.
struct Waiter {
    number: u64,
    key: Key,
    rank: usize,
    /// The world must be shown as it was at this revision, or later.
    since: Revision,
    call: Box<dyn FnOnce(Png) + Send>,
}

struct State {
    looks: Vec<Look>,
    moment: Moment,
    base: Base,
    pictures: HashMap<Key, Drawn>,
    bytes: u64,
    /// Being drawn, with the last revision that changed what it shows.
    drawing: HashMap<Key, Revision>,
    waiters: VecDeque<Waiter>,
    /// Of the window, the most urgent first.
    wanted: Vec<Key>,
    past: Option<Past>,
    failed: HashMap<Key, Instant>,
    /// Why the last block that was tried could not be drawn.
    failure: Option<Arc<store::Error>>,
    was_for_window: bool,
    last_look: Instant,
    must_look: bool,
    /// Counts pictures, waiters and uses.
    last_number: u64,
    /// Blocks drawn since the start.
    drawn: u64,
    /// Some may have left; `threads` is how many are there.
    workers: Vec<JoinHandle<()>>,
    threads: usize,
    idle: usize,
    is_closing: bool,
}

impl State {
    fn number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    fn is_current(&self, key: &Key) -> bool {
        self.pictures.get(key).is_some_and(|drawn| drawn.picture.is_current)
    }

    /// What the window shows of a block, at the date it shows.
    fn window_key(&mut self, block: Block, scale: u32) -> Key {
        let style = &self.looks[0].style;
        let at = self.past.as_mut().and_then(|past| {
            let areas = &past.areas;
            past.touched.entry(block).or_insert_with(|| touches(areas, block, style)).then_some(past.revision)
        });
        Key { look: 0, block, scale, at }
    }

    /// Goes to another date, or stays at the same one after a change of the world or of the style.
    fn set_past(&mut self, past: Option<(Revision, Vec<Redrawn>)>) {
        self.past = past.map(|(revision, areas)| Past { revision, areas, touched: HashMap::new() });
        self.wanted = std::mem::take(&mut self.wanted).into_iter().map(|key| self.window_key(key.block, key.scale)).collect();
    }

    fn next_for_server(&self) -> Option<Key> {
        self.waiters.iter().map(|waiter| waiter.key).find(|key| !self.drawing.contains_key(key))
    }

    fn next_for_window(&self) -> Option<Key> {
        let may_be_drawn = |key: &&Key| !self.is_current(key) && !self.drawing.contains_key(key) && self.failed.get(key).is_none_or(|at| at.elapsed() >= FAILURE_PAUSE);
        self.wanted.iter().find(may_be_drawn).copied()
    }

    /// Each in turn when both the server and the window want something.
    fn next(&mut self) -> Option<Key> {
        let (server, window) = (self.next_for_server(), self.next_for_window());
        let is_for_window = window.is_some() && (server.is_none() || !self.was_for_window);
        self.was_for_window = is_for_window;
        if is_for_window { window } else { server }
    }

    fn look_of(&self, address: &str) -> Option<usize> {
        self.looks.iter().position(|look| look.address == address)
    }

    /// Takes out the pictures that were not used for the longest time. They are given back: letting so much memory go takes
    /// time, and the window must not wait for the lock.
    #[must_use]
    fn make_room(&mut self, limit: u64) -> Vec<Drawn> {
        let mut gone = Vec::new();
        if self.bytes <= limit {
            return gone;
        }
        let on_screen: HashSet<Key> = self.wanted.iter().copied().collect();
        let mut leaving: Vec<(u64, Key)> = self.pictures.iter().filter(|(key, _)| !on_screen.contains(key)).map(|(key, drawn)| (drawn.used, *key)).collect();
        leaving.sort_unstable_by_key(|entry| entry.0);
        for (_, key) in leaving {
            if self.bytes <= limit {
                break;
            }
            if let Some(drawn) = self.pictures.remove(&key) {
                self.bytes -= drawn.picture.image.rgba.len() as u64;
                gone.push(drawn);
            }
        }
        gone
    }
}

/// Said false: the listener is forgotten.
type Listener = Box<dyn Fn(&WorldChange) -> bool + Send>;

struct Shared {
    world: Arc<World>,
    fonts: Fonts,
    icons: Icons,
    limits: TileLimits,
    /// Of the fonts, the icons and this version of the drawing.
    signature: u64,
    disk: Option<Disk>,
    state: Mutex<State>,
    /// Something was asked for, or changed.
    news: Condvar,
    on_picture: Mutex<Option<Box<dyn Fn() + Send>>>,
    listeners: Mutex<Vec<Listener>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared by the server and the window of a world. Dropping it waits for the blocks being drawn.
pub struct Tiles {
    shared: Arc<Shared>,
}

/// A tile that was asked for. Dropped: it is not wanted any more, and not drawn if that did not start.
pub struct Asked {
    shared: Weak<Shared>,
    /// None: it was there already.
    number: Option<u64>,
}

impl Drop for Asked {
    fn drop(&mut self) {
        if let (Some(number), Some(shared)) = (self.number, self.shared.upgrade()) {
            let left = {
                let mut state = lock(&shared.state);
                let at = state.waiters.iter().position(|waiter| waiter.number == number);
                at.and_then(|at| state.waiters.remove(at))
            };
            // what the call holds is not ours to drop under the lock
            drop(left);
        }
    }
}

/// The styles that come with the program, by their word in addresses.
fn built_in() -> [(&'static str, Style); 3] {
    [("atlas", Style::atlas()), ("chart", Style::chart()), ("night", Style::night())]
}

/// The usual style first, then those of the program. A usual style named like one of them takes its place: it is the
/// world's own version of it.
fn looks(style: Style, signature: u64, base: Base) -> Vec<Look> {
    let built_in = built_in();
    let word = || {
        let word: String = style.name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        let word = word.trim_matches('-').to_string();
        if word.is_empty() { "style".to_string() } else { word }
    };
    let address = built_in.iter().find(|(_, known)| *known == style || known.name == style.name).map_or_else(word, |known| known.0.to_string());
    let mut looks = vec![Look::new(&address, style, signature, base)];
    for (address, style) in built_in {
        if looks[0].address != address {
            looks.push(Look::new(address, style, signature, base));
        }
    }
    looks
}

impl Tiles {
    /// With the default limits, and nothing on the disk.
    pub fn new(world: Arc<World>, style: Style, fonts: Fonts, icons: Icons) -> store::Result<Tiles> {
        Tiles::with(world, style, fonts, icons, TileLimits::default())
    }

    pub fn with(world: Arc<World>, style: Style, fonts: Fonts, icons: Icons, limits: TileLimits) -> store::Result<Tiles> {
        let mut hasher = DefaultHasher::new();
        (env!("DRAWING"), fonts.families()).hash(&mut hasher);
        for name in icons.names() {
            (name, icons.svg(name)).hash(&mut hasher);
        }
        // tiles without a file are only slower
        let mut disk = limits.file.as_ref().and_then(|path| Disk::open(path, limits.disk, world.id()).inspect_err(|e| log::warn!("{}: {e}", path.display())).ok());
        let now = disk.as_ref().map(|disk| disk.catch_up(&world)).transpose().unwrap_or_else(|e| {
            log::warn!("tiles kept on the disk: {e}");
            disk = None;
            None
        });
        let (moment, base) = {
            let snapshot = world.read()?;
            (now.map_or_else(|| Moment::now(&snapshot), Ok)?, snapshot.settings()?.base)
        };
        let signature = hasher.finish();
        let state = State {
            looks: looks(style, signature, base),
            moment,
            base,
            pictures: HashMap::new(),
            bytes: 0,
            drawing: HashMap::new(),
            waiters: VecDeque::new(),
            wanted: Vec::new(),
            past: None,
            failed: HashMap::new(),
            failure: None,
            was_for_window: false,
            last_look: Instant::now(),
            must_look: false,
            last_number: 0,
            drawn: 0,
            workers: Vec::new(),
            threads: 0,
            idle: 0,
            is_closing: false,
        };
        let shared = Shared { world, fonts, icons, limits, signature, disk, state: Mutex::new(state), news: Condvar::new(), on_picture: Mutex::new(None), listeners: Mutex::default() };
        Ok(Tiles { shared: Arc::new(shared) })
    }

    /// The word in addresses and the name of each style that can be asked for, the usual one first.
    pub fn styles(&self) -> Vec<(String, String)> {
        lock(&self.shared.state).looks.iter().map(|look| (look.address.clone(), look.style.name.clone())).collect()
    }

    /// One of them, by its word in addresses.
    pub fn style(&self, address: &str) -> Option<Arc<Style>> {
        let state = lock(&self.shared.state);
        state.look_of(address).map(|look| state.looks[look].style.clone())
    }

    /// The last revision whose changes were taken into account.
    pub fn revision(&self) -> Revision {
        lock(&self.shared.state).moment.revision
    }

    pub fn usage(&self) -> Usage {
        let state = lock(&self.shared.state);
        Usage { memory: state.bytes, drawn: state.drawn, threads: state.threads }
    }

    /// The file of a tile in the usual style, up to date. Waits for it. `scale`: 2 for `@2x`.
    pub fn png(&self, zoom: u8, x: u32, y: u32, scale: u32) -> Png {
        let (tell, told) = mpsc::channel();
        let _asked = self.ask(0, zoom, x, y, scale, move |png| tell.send(png).unwrap_or_default());
        told.recv().unwrap_or_else(|_| Err(Arc::new(store::Error::Cancelled)))
    }

    /// The same without waiting, in any style: `call` gets the file, at once if it is there, or else from another thread, unless
    /// what is returned is dropped before. None: there is no such style.
    pub fn ask_png(&self, style: &str, zoom: u8, x: u32, y: u32, scale: u32, call: impl FnOnce(Png) + Send + 'static) -> Option<Asked> {
        let look = lock(&self.shared.state).look_of(style)?;
        Some(self.ask(look, zoom, x, y, scale, call))
    }

    fn ask(&self, look: usize, zoom: u8, x: u32, y: u32, scale: u32, call: impl FnOnce(Png) + Send + 'static) -> Asked {
        let shared = &self.shared;
        let (block, rank) = Block::of_tile(zoom, x, y);
        let key = Key { look, block, scale, at: None };
        let there = |number| Asked { shared: Weak::new(), number };
        let (moment, seen) = {
            let mut state = lock(&shared.state);
            if let Some(image) = current_image(&mut state, &key) {
                drop(state);
                call(Ok(Arc::new(image.tile_png(TILE * scale, rank, Compression::Fast))));
                return there(None);
            }
            (state.moment.clone(), state.looks[look].kept.clone())
        };
        if let Some(disk) = &shared.disk {
            match disk.find(disk::Place { look: &seen, block, scale }, &moment, Some(rank)) {
                Ok(Some(mut files)) => {
                    call(Ok(Arc::new(files.swap_remove(0))));
                    return there(None);
                }
                Ok(None) => {}
                Err(e) => log::warn!("tiles kept on the disk: {e}"),
            }
        }
        let mut state = lock(&shared.state);
        // drawn since we looked
        if let Some(image) = current_image(&mut state, &key) {
            drop(state);
            call(Ok(Arc::new(image.tile_png(TILE * scale, rank, Compression::Fast))));
            return there(None);
        }
        let (number, since) = (state.number(), state.moment.revision);
        state.waiters.push_back(Waiter { number, key, rank, since, call: Box::new(call) });
        shared.wake(&mut state);
        Asked { shared: Arc::downgrade(shared), number: Some(number) }
    }

    /// The last picture of a block, if it was ever drawn. Never waits: for the window, at each frame.
    pub fn picture(&self, block: Block, scale: u32) -> Option<Picture> {
        let mut state = lock(&self.shared.state);
        self.shared.look_soon(&mut state);
        let used = state.number();
        let key = state.window_key(block, scale);
        let drawn = state.pictures.get_mut(&key)?;
        drawn.used = used;
        Some(drawn.picture.clone())
    }

    /// What the window shows now, the most urgent first. Replaces what it wanted before: a block that left the screen is not
    /// drawn for nothing. Those that are current cost nothing.
    ///
    /// It holds until the next call: a block that becomes stale is drawn again without being asked for, and one that could not
    /// be drawn is tried again after a pause, or as soon as the world changes.
    pub fn want(&self, blocks: &[Block], scale: u32) {
        let mut state = lock(&self.shared.state);
        state.wanted = blocks.iter().map(|&block| state.window_key(block, scale)).collect();
        self.shared.look_soon(&mut state);
        self.shared.wake(&mut state);
    }

    /// The window now shows the world as it was at a revision; None: as it is. The server goes on giving the present.
    pub fn show_at(&self, revision: Option<Revision>) -> store::Result<()> {
        loop {
            let (now, past) = {
                let snapshot = self.shared.world.read()?;
                let past = revision.map(|revision| Ok::<_, store::Error>((revision, snapshot.redrawn_since(revision)?))).transpose()?;
                (snapshot.revision, past)
            };
            let mut state = lock(&self.shared.state);
            // an upload arrived meanwhile: what it changed is missing here
            if state.moment.revision > now {
                continue;
            }
            state.set_past(past);
            self.shared.wake(&mut state);
            break;
        }
        self.shared.tell_window();
        Ok(())
    }

    /// Why a block could not be drawn (the file of the world is damaged, the disk is gone…), until one is again.
    pub fn failure(&self) -> Option<Arc<store::Error>> {
        lock(&self.shared.state).failure.clone()
    }

    /// Someone is looking at the map: has the world checked for changes by another program, at most once a second. `picture`
    /// and `want` do it too. Never waits.
    pub fn look(&self) {
        self.shared.look_soon(&mut lock(&self.shared.state));
    }

    /// Called from another thread each time a picture is ready or becomes stale: the window then draws itself again.
    pub fn on_picture(&self, call: impl Fn() + Send + 'static) {
        *lock(&self.shared.on_picture) = Some(Box::new(call));
    }

    /// Called after each change of the world or of the usual style, once the tiles it touches are no longer given. Another
    /// one than those called before; forgotten when it answers false.
    pub fn on_change(&self, call: impl Fn(&WorldChange) -> bool + Send + 'static) {
        lock(&self.shared.listeners).push(Box::new(call));
    }

    /// To be called after each upload.
    pub fn world_changed(&self) -> store::Result<()> {
        self.shared.world_changed()
    }

    pub fn set_style(&self, style: Style) {
        let base = {
            let state = lock(&self.shared.state);
            if *state.looks[0].style == style {
                return;
            }
            state.base
        };
        let new = looks(style, self.shared.signature, base);
        let mut state = lock(&self.shared.state);
        if state.base != base {
            // changed at this very moment
            drop(state);
            let style = Style::clone(&new[0].style);
            return self.set_style(style);
        }
        let before = std::mem::replace(&mut state.looks, new);
        // the others keep their pictures, wherever they are in the list now
        let rank_now = |rank: usize| if rank == 0 { Some(0) } else { state.looks.iter().skip(1).position(|look| look.address == before[rank].address).map(|rank| rank + 1) };
        let ranks: Vec<Option<usize>> = (0..before.len()).map(rank_now).collect();
        let rank_of = |rank: usize| ranks[rank];
        let (pictures, moved): (Vec<_>, Vec<_>) = std::mem::take(&mut state.pictures).into_iter().partition(|(key, _)| rank_of(key.look).is_some());
        let freed: u64 = moved.iter().map(|(_, drawn)| drawn.picture.image.rgba.len() as u64).sum();
        let pictures = pictures.into_iter().map(|(key, mut drawn)| {
            drawn.picture.is_current &= key.look != 0;
            (Key { look: rank_of(key.look).unwrap_or(0), ..key }, drawn)
        });
        let pictures: HashMap<Key, Drawn> = pictures.collect();
        // whoever waits for a style that is no longer there gets the one that took its word
        let waiting: Vec<usize> = state.waiters.iter().map(|waiter| rank_of(waiter.key.look).unwrap_or(0)).collect();
        state.pictures = pictures;
        state.bytes -= freed;
        for (waiter, look) in state.waiters.iter_mut().zip(waiting) {
            waiter.key.look = look;
        }
        state.failed.clear();
        // another style may reach further
        let past = state.past.take().map(|past| (past.revision, past.areas));
        state.set_past(past);
        let revision = state.moment.revision;
        self.shared.wake(&mut state);
        drop(state);
        self.shared.tell(&WorldChange { revision, areas: None });
    }
}

fn current_image(state: &mut State, key: &Key) -> Option<Arc<Image>> {
    let used = state.number();
    let drawn = state.pictures.get_mut(key).filter(|drawn| drawn.picture.is_current)?;
    drawn.used = used;
    Some(drawn.picture.image.clone())
}

impl Drop for Tiles {
    fn drop(&mut self) {
        let workers = {
            let mut state = lock(&self.shared.state);
            state.is_closing = true;
            std::mem::take(&mut state.workers)
        };
        self.shared.news.notify_all();
        for worker in workers {
            let _ = worker.join();
        }
        // their calls are dropped, which tells them
        let waiters = std::mem::take(&mut lock(&self.shared.state).waiters);
        drop(waiters);
    }
}

impl Shared {
    fn look_soon(self: &Arc<Self>, state: &mut State) {
        if state.last_look.elapsed() >= LOOK_PERIOD {
            state.last_look = Instant::now();
            state.must_look = true;
            self.wake(state);
        }
    }

    /// Threads come as they are needed and leave when they are not: each one keeps a canvas and the letters it has drawn, a
    /// hundred megabytes in a dense town.
    fn wake(self: &Arc<Self>, state: &mut State) {
        let has_work = state.must_look || state.next_for_server().is_some() || state.next_for_window().is_some();
        if has_work && state.idle == 0 && state.threads < self.limits.cores.max(1) && !state.is_closing {
            let shared = self.clone();
            match std::thread::Builder::new().name("drawing".into()).spawn(move || shared.work()) {
                Ok(worker) => {
                    state.workers.retain(|worker| !worker.is_finished());
                    state.workers.push(worker);
                    state.threads += 1;
                }
                Err(e) => log::error!("no thread to draw: {e}"),
            }
        }
        self.news.notify_all();
    }

    /// Tells the window that it has something new to show.
    fn tell_window(&self) {
        if let Some(call) = &*lock(&self.on_picture) {
            call();
        }
    }

    fn tell(&self, change: &WorldChange) {
        self.tell_window();
        lock(&self.listeners).retain(|listener| listener(change));
    }

    fn world_changed(self: &Arc<Self>) -> store::Result<()> {
        let before = lock(&self.state).moment.clone();
        let (now, base, areas) = {
            let snapshot = self.world.read()?;
            (Moment::now(&snapshot)?, snapshot.settings()?.base, snapshot.redrawn_since(before.revision)?)
        };
        let mut state = lock(&self.state);
        let is_other_base = base != state.base;
        if now.revision <= before.revision && !is_other_base {
            return Ok(());
        }
        state.base = base;
        if is_other_base {
            for look in &mut state.looks {
                look.kept = kept(look.kept.text.clone(), self.signature, base);
            }
        }
        let State { looks, pictures, drawing, .. } = &mut *state;
        // the past does not change, but for the base, which was always what it is now
        let is_touched = |key: &Key| is_other_base || key.at.is_none() && touches(&areas, key.block, &looks[key.look].style);
        for (key, drawn) in pictures.iter_mut() {
            drawn.picture.is_current &= drawn.revision >= now.revision && !is_other_base || !is_touched(key);
        }
        for (key, changed) in drawing.iter_mut() {
            if is_touched(key) {
                *changed = (*changed).max(if is_other_base { Revision::MAX } else { now.revision });
            }
        }
        // another thread may have seen a later upload meanwhile
        if now.revision > state.moment.revision {
            state.moment = now;
        }
        let revision = state.moment.revision;
        // shortcut: the list grows with each upload received while a past date is shown; ask `redrawn_since` again if that is long
        if let Some(past) = state.past.take() {
            state.set_past(Some((past.revision, [past.areas, areas.clone()].concat())));
        }
        state.failed.clear();
        self.wake(&mut state);
        drop(state);
        // after the pictures: a block being kept is not, or is taken out here
        if let Some(disk) = &self.disk {
            disk.catch_up(&self.world)?;
        }
        self.tell(&WorldChange { revision, areas: (!is_other_base).then_some(areas) });
        Ok(())
    }

    fn work(self: Arc<Self>) {
        let mut painter = Painter::new(&self.fonts, &self.icons);
        let mut has_waited = false;
        let mut state = lock(&self.state);
        while !state.is_closing {
            if std::mem::take(&mut state.must_look) {
                drop(state);
                self.look_at_world();
                state = lock(&self.state);
                continue;
            }
            let Some(key) = state.next() else {
                // one stays, for what failed and must be tried again without being asked
                if has_waited && state.threads > 1 {
                    break;
                }
                state.idle += 1;
                let (after, wait) = self.news.wait_timeout(state, FAILURE_PAUSE).unwrap_or_else(PoisonError::into_inner);
                state = after;
                state.idle -= 1;
                has_waited = wait.timed_out();
                continue;
            };
            has_waited = false;
            // alone: the other cores would do nothing
            let is_alone = state.drawing.is_empty() && !state.waiters.iter().map(|waiter| &waiter.key).chain(&state.wanted).any(|other| *other != key && !state.is_current(other));
            let cores = if is_alone { self.limits.cores.clamp(1, MOST_CORES_FOR_ONE) } else { 1 };
            state.drawing.insert(key, 0);
            let (look, moment, base) = (state.looks[key.look].clone(), state.moment.clone(), state.base);
            let is_for_window = state.wanted.contains(&key);
            // someone else can start on what remains
            self.wake(&mut state);
            drop(state);
            let made = catch_unwind(AssertUnwindSafe(|| self.make(&mut painter, &look, key, moment, base, cores, is_for_window))).unwrap_or_else(|_| {
                // whatever it was doing is unfinished
                painter = Painter::new(&self.fonts, &self.icons);
                Err(store::Error::Damaged(format!("{key:?} cannot be drawn")))
            });
            self.deliver(key, &look, made);
            state = lock(&self.state);
        }
        state.threads -= 1;
    }

    fn look_at_world(self: &Arc<Self>) {
        let has_changed = || -> store::Result<bool> {
            let snapshot = self.world.read()?;
            let base = snapshot.settings()?.base;
            let state = lock(&self.state);
            Ok(snapshot.revision > state.moment.revision || base != state.base)
        };
        if let Err(e) = has_changed().and_then(|has_changed| if has_changed { self.world_changed() } else { Ok(()) }) {
            log::error!("changes of the world: {e}");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make(&self, painter: &mut Painter, look: &Look, key: Key, moment: Moment, base: Base, cores: usize, is_for_window: bool) -> store::Result<Made> {
        // the server has looked there already
        if let (Some(disk), true, None) = (&self.disk, is_for_window, key.at) {
            let place = disk::Place { look: &look.kept, block: key.block, scale: key.scale };
            let found = disk.find(place, &moment, None).unwrap_or_else(|e| {
                log::warn!("tiles kept on the disk: {e}");
                None
            });
            let image = found.and_then(|files| Image::from_tiles_png(&files.iter().map(Vec::as_slice).collect::<Vec<_>>()));
            if let Some(image) = image {
                return Ok(Made { image, moment, is_kept: true, is_drawn: false });
            }
        }
        let snapshot = self.world.read()?;
        let (moment, base_now) = (Moment::now(&snapshot)?, snapshot.settings()?.base);
        let view = key.block.view(key.scale);
        let mut shapes = Vec::new();
        snapshot.shapes(view.frame(&look.style), key.block.zoom, key.at, &mut |shape| {
            shapes.push(shape);
            Ok(())
        })?;
        drop(snapshot);
        let image = painter.draw(&look.style, base_now, view, &shapes, cores);
        // `look` is known to the disk with the other base
        Ok(Made { image, moment, is_kept: self.disk.is_none() || base_now != base || key.at.is_some(), is_drawn: true })
    }

    fn deliver(self: &Arc<Self>, key: Key, look: &Look, made: store::Result<Made>) {
        let mut state = lock(&self.state);
        let changed = state.drawing.remove(&key).unwrap_or(0);
        let is_same_look = |state: &State| state.looks.get(key.look).is_some_and(|now| Arc::ptr_eq(&now.style, &look.style));
        let made = match made {
            Ok(made) => made,
            Err(e) => {
                log::error!("drawing {key:?}: {e}");
                let failure = Arc::new(e);
                state.failed.insert(key, Instant::now());
                state.failure = Some(failure.clone());
                let refused = take_waiters(&mut state, |waiter| waiter.key == key);
                drop(state);
                self.tell_window();
                refused.into_iter().for_each(|waiter| (waiter.call)(Err(failure.clone())));
                return;
            }
        };
        state.drawn += made.is_drawn as u64;
        // the style was replaced meanwhile: those who wait have it drawn again, but the window shows how it goes on changing
        let is_same_look = is_same_look(&state);
        if !is_same_look && key.look != 0 {
            self.wake(&mut state);
            return;
        }
        let revision = made.moment.revision;
        let number = state.number();
        let image = Arc::new(made.image);
        let picture = Picture { image: image.clone(), number, is_current: is_same_look && revision >= changed };
        state.failed.remove(&key);
        state.failure = None;
        state.bytes += image.rgba.len() as u64;
        let before = state.pictures.insert(key, Drawn { picture, revision, used: number });
        if let Some(before) = &before {
            state.bytes -= before.picture.image.rgba.len() as u64;
        }
        let gone = state.make_room(self.limits.memory);
        let served = take_waiters(&mut state, |waiter| is_same_look && waiter.key == key && waiter.since <= revision);
        self.wake(&mut state);
        drop(state);
        drop((before, gone));
        self.tell_window();
        for waiter in served {
            (waiter.call)(Ok(Arc::new(image.tile_png(TILE * key.scale, waiter.rank, Compression::Fast))));
        }
        if let (Some(disk), false, true) = (&self.disk, made.is_kept, is_same_look) {
            let files = image.tiles_png(TILE * key.scale, Compression::Fast);
            let is_still_right = || lock(&self.state).pictures.get(&key).is_some_and(|drawn| drawn.picture.number == number && drawn.picture.is_current);
            let place = disk::Place { look: &look.kept, block: key.block, scale: key.scale };
            if let Err(e) = disk.keep(place, &made.moment, &files, is_still_right) {
                log::warn!("tiles kept on the disk: {e}");
            }
        }
    }
}

struct Made {
    image: Image,
    moment: Moment,
    /// On the disk already, or not to be put there.
    is_kept: bool,
    /// Otherwise it was read from the disk.
    is_drawn: bool,
}

fn take_waiters(state: &mut State, is_taken: impl Fn(&Waiter) -> bool) -> Vec<Waiter> {
    let (taken, left): (Vec<Waiter>, Vec<Waiter>) = std::mem::take(&mut state.waiters).into_iter().partition(is_taken);
    state.waiters = left.into();
    taken
}

/// Whether a change can be seen in a block.
fn touches(areas: &[Redrawn], block: Block, style: &Style) -> bool {
    // most changes are far away, and the margin of a style takes time to find
    let units = store::units_per_pixel(block.zoom);
    let side = block.view(1).width as f64;
    let is_near = |area: &Redrawn| {
        let near = |at: u32, axis: usize| {
            let (start, reach) = (at as f64 * side * units, (side + MAX_MARGIN) * units);
            area.frame.max[axis] as f64 >= start - reach && area.frame.min[axis] as f64 <= start + side * units + reach
        };
        near(block.x, 0) && near(block.y, 1)
    };
    areas.iter().filter(|area| (area.first_zoom..=area.last_zoom).contains(&block.zoom) && is_near(area)).any(|area| {
        let (first, last) = blocks_touched(area.frame, block.zoom, style);
        (first.x..=last.x).contains(&block.x) && (first.y..=last.y).contains(&block.y)
    })
}
