//! The pictures of an open world, for its server and its window: drawn when someone asks, kept until what they show changes.
//!
//! - Several threads draw, each with its `Painter`. A block is drawn once however many ask for it, and what the server is
//!   waited for alternates with what the window shows.
//! - A picture is current as long as nothing changed in the frame it was drawn from (`View::frame`): `World::redrawn_since`
//!   tells what each upload changed. The last pictures stay in memory; their tiles also go to the disk (`disk`).
//! - Several programs may write the same world: every answer to the server is checked against its last revision, and the
//!   window has it checked once a second.
//! - What the server gives is read in the world file, where only publications of styles are. The window may show another style,
//!   such as a draft (`show_style`): its pictures are apart, and never on the disk.
//! - Others see a draft at its own address, or from another computer (`drafts`, `viewer`). Those who are far away have pictures too, taken one
//!   by one: a slow line slows nobody else.

mod drafts;
mod viewer;

pub use viewer::{MapLook, TileId, TileNews, Viewer};

use drafts::Draft;
use viewer::Viewed;

use crate::disk::{self, Disk, Moment};
use crate::view::{blocks_touched, MAX_MARGIN};
use crate::{Block, Compression, DrawingList, Fonts, Icons, Image, Painter, Style, TILE};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::{Base, Db, Published, Redrawn, Revision, World};

/// A block as it was last drawn.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    /// Another one each time the block is drawn: tells that a texture must be sent again.
    pub number: u64,
    /// False once the world or the style changed: better than nothing until the next one comes.
    pub is_current: bool,
}

/// Draws a list instead of the processor. None: it cannot, and the processor does.
pub type Engine = dyn Fn(&DrawingList) -> Option<Image> + Send + Sync;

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

/// A style as it is drawn.
#[derive(Clone)]
struct Look {
    /// Stays when the style changes.
    number: u32,
    /// Its word in the address of a tile.
    address: String,
    style: Arc<Style>,
    /// Goes up when a draft changes; 0 for the others.
    version: u64,
    /// How the disk knows it. None: it does not.
    kept: Option<Arc<disk::Look>>,
}

/// The number of the look only the window has.
const OWN: u32 = 0;

fn kept(style: &Style, icons: &Icons, signature: u64, base: Base) -> Option<Arc<disk::Look>> {
    let text = style.to_string();
    let mut hasher = DefaultHasher::new();
    (signature, &text, base == Base::Land).hash(&mut hasher);
    // in a copy of the world, or before it came, a name can draw something else
    icons.drawings_of(style).iter().for_each(|drawing| drawing.hash(&mut hasher));
    Some(Arc::new(disk::Look { name: format!("{:016x}", hasher.finish()), text }))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    /// Number of the look.
    look: u32,
    block: Block,
    scale: u32,
    /// The world as it was at this revision; None: as it is now. Only for the window and for viewers.
    at: Option<Revision>,
}

/// The date the window or a viewer shows, if it is not today.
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
    /// And a draft, as this version of it, or later.
    version: u64,
    call: Box<dyn FnOnce(Png) + Send>,
}

struct State {
    /// Those that are served, the usual one first.
    looks: Vec<Look>,
    last_look: u32,
    /// Those that somebody asks for.
    drafts: Vec<Draft>,
    published: Published,
    /// Icons of the world that came since the pictures were last looked at.
    new_icons: Vec<String>,
    /// The style the window asked for; None: the usual one.
    own: Option<Look>,
    /// Number of the look the window shows: a served one if it is the same style.
    window_look: u32,
    /// Draws what the window shows, and nothing else.
    engine: Option<Arc<Engine>>,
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
    /// Those who look from another computer.
    viewers: Vec<Viewed>,
    failed: HashMap<Key, Instant>,
    /// Why the last block that was tried could not be drawn.
    failure: Option<Arc<store::Error>>,
    /// Blocks drawn for the window since the last one for somebody else.
    window_turns: usize,
    /// Which of the others had the last one: 0 for the server, then the viewers.
    turn: usize,
    looked_at: Instant,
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

    /// None: nobody can see it any more.
    fn look(&self, number: u32) -> Option<&Look> {
        if number == OWN {
            return self.own.as_ref().filter(|_| self.window_look == OWN);
        }
        self.looks.iter().chain(self.drafts.iter().filter_map(|draft| draft.look.as_ref())).find(|look| look.number == number)
    }

    /// Replaces the styles that are served, by their word in addresses. Gives back the pictures nobody can see any more.
    #[must_use]
    fn serve(&mut self, styles: Vec<(String, Style)>, icons: &Icons, signature: u64) -> Vec<Drawn> {
        let mut before = std::mem::take(&mut self.looks);
        for (address, style) in styles {
            let known = before.iter().position(|look| look.address == address).map(|at| before.swap_remove(at));
            if let Some(known) = known.as_ref().filter(|known| *known.style == style) {
                self.looks.push(known.clone());
                continue;
            }
            let number = known.map_or_else(
                || {
                    self.last_look += 1;
                    self.last_look
                },
                |known| known.number,
            );
            self.pictures.iter_mut().filter(|(key, _)| key.look == number).for_each(|(_, drawn)| drawn.picture.is_current = false);
            self.make_due(|key| key.look == number);
            let kept = kept(&style, icons, signature, self.base);
            self.looks.push(Look { number, address, style: Arc::new(style), version: 0, kept });
        }
        // whoever waits for a style that is no longer there gets the usual one
        let usual = self.looks[0].number;
        let served: HashSet<u32> = self.looks.iter().map(|look| look.number).chain(self.drafts.iter().map(|draft| draft.number)).collect();
        self.waiters.iter_mut().filter(|waiter| !served.contains(&waiter.key.look)).for_each(|waiter| waiter.key.look = usual);
        self.settle_window()
    }

    /// To be called when a style changed.
    #[must_use]
    fn settle_window(&mut self) -> Vec<Drawn> {
        self.window_look = match &self.own {
            // what another engine draws is never served
            Some(_) if self.engine.is_some() => OWN,
            Some(own) => self.looks.iter().find(|look| look.style == own.style).map_or(OWN, |look| look.number),
            None => self.looks[0].number,
        };
        let visible: HashSet<u32> = self.looks.iter().map(|look| look.number).chain(self.drafts.iter().map(|draft| draft.number)).chain([self.window_look]).collect();
        let gone = self.let_go(|key| !visible.contains(&key.look));
        self.failed.clear();
        // another style may reach further
        let past = self.past.take().map(|past| (past.revision, past.areas));
        self.set_past(past);
        self.settle_drafts();
        gone
    }

    /// Takes pictures out. They are given back: letting so much memory go takes time, and the window must not wait for the lock.
    #[must_use]
    fn let_go(&mut self, is_gone: impl Fn(&Key) -> bool) -> Vec<Drawn> {
        let gone: Vec<Drawn> = self.pictures.extract_if(|key, _| is_gone(key)).map(|(_, drawn)| drawn).collect();
        self.bytes -= gone.iter().map(|drawn| drawn.picture.image.rgba.len() as u64).sum::<u64>();
        gone
    }

    /// What the window shows of a block, at the date it shows.
    fn window_key(&mut self, block: Block, scale: u32) -> Key {
        let look = self.window_look;
        let style = self.look(look).expect("the window shows one of them").style.clone();
        let at = self.past.as_mut().and_then(|past| {
            let areas = &past.areas;
            past.touched.entry(block).or_insert_with(|| touches(areas, block, &style)).then_some(past.revision)
        });
        Key { look, block, scale, at }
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

    fn next_for_viewers(&self) -> Option<Key> {
        self.viewers.iter().find_map(|viewed| self.next_for_viewer(viewed))
    }

    /// The window and the server in turn. Once somebody looks from another computer, the window has two turns out of three, since what is made
    /// of its style is drawn for them too, and the others have the rest, one after the other.
    fn next(&mut self) -> Option<Key> {
        let most_in_a_row = if self.viewers.is_empty() { 1 } else { 2 };
        let of_window = self.next_for_window();
        if of_window.is_some() && self.window_turns < most_in_a_row {
            self.window_turns += 1;
            return of_window;
        }
        let others = 1 + self.viewers.len();
        let of_turn = |turn: usize| if turn == 0 { self.next_for_server() } else { self.next_for_viewer(&self.viewers[turn - 1]) };
        let next = (1..=others).map(|step| (self.turn + step) % others).find_map(|turn| Some((turn, of_turn(turn)?)));
        if let Some((turn, key)) = next {
            (self.turn, self.window_turns) = (turn, 0);
            return Some(key);
        }
        if of_window.is_none() {
            // the window comes first after a rest
            self.window_turns = 0;
        }
        of_window
    }

    fn look_of(&self, address: &str) -> Option<&Look> {
        self.looks.iter().find(|look| look.address == address)
    }

    /// Takes out the pictures that were not used for the longest time, see `let_go`.
    #[must_use]
    fn make_room(&mut self, limit: u64) -> Vec<Drawn> {
        let mut gone = Vec::new();
        if self.bytes <= limit {
            return gone;
        }
        // a viewer keeps what it was given: only what it still waits for must stay
        let on_screen: HashSet<Key> = self.wanted.iter().copied().chain(self.viewers.iter().flat_map(|viewed| viewed.due())).collect();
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
    /// The styles do not come from the world.
    is_style_given: bool,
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

/// The styles that come with the program, by their word in addresses. Every world has them.
pub fn built_in_styles() -> [(&'static str, Style); 3] {
    [("atlas", Style::atlas()), ("chart", Style::chart()), ("night", Style::night())]
}

/// The word of a style in addresses, after its name.
pub fn style_word(name: &str) -> String {
    let word: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let word = word.trim_matches('-').to_string();
    if word.is_empty() { "style".to_string() } else { word }
}

/// A given style first, then those of the program. One named like one of them takes its place.
fn given_styles(style: Style) -> Vec<(String, Style)> {
    let built_in = built_in_styles();
    let address = built_in.iter().find(|(_, known)| *known == style || known.name == style.name).map_or_else(|| style_word(&style.name), |known| known.0.to_string());
    let others = built_in.into_iter().filter(|known| known.0 != address).map(|(address, style)| (address.to_string(), style)).collect::<Vec<_>>();
    [vec![(address, style)], others].concat()
}

/// The last publication of each style of a world, or the program's own version of those that were never changed; the usual one
/// first. A draft is never among them.
fn published_styles(db: &Db, usual: Option<&str>) -> store::Result<Vec<(String, Style)>> {
    let mut styles: Vec<(String, Style)> = built_in_styles().map(|(word, style)| (word.to_string(), style)).into();
    for (word, text) in db.published_styles()? {
        let (style, errors) = Style::parse(&text);
        if !errors.is_empty() {
            log::warn!("style {word}: {} lines are not understood", errors.len());
        }
        match styles.iter_mut().find(|known| known.0 == word) {
            Some(known) => known.1 = style,
            None => styles.push((word, style)),
        }
    }
    if let Some(usual) = styles.iter().position(|style| Some(style.0.as_str()) == usual) {
        styles[..=usual].rotate_right(1);
    }
    Ok(styles)
}

impl Tiles {
    /// With the default limits, and nothing on the disk.
    pub fn new(world: Arc<World>, style: impl Into<Option<Style>>, fonts: Fonts, icons: Icons) -> store::Result<Tiles> {
        Tiles::with(world, style, fonts, icons, TileLimits::default())
    }

    /// `style`: the usual one; None: the styles are those the world has published, and follow them. `icons`: those of the world join them.
    pub fn with(world: Arc<World>, style: impl Into<Option<Style>>, fonts: Fonts, icons: Icons, limits: TileLimits) -> store::Result<Tiles> {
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
        let given = style.into();
        let is_style_given = given.is_some();
        let (moment, base, published, styles) = {
            let snapshot = world.read()?;
            icons.learn(&snapshot)?;
            let published = snapshot.published()?;
            let styles = given.map_or_else(|| published_styles(&snapshot, published.usual.as_deref()), |style| Ok(given_styles(style)))?;
            (now.map_or_else(|| Moment::now(&snapshot), Ok)?, snapshot.settings()?.base, published, styles)
        };
        let signature = hasher.finish();
        let mut state = State {
            looks: Vec::new(),
            last_look: OWN,
            drafts: Vec::new(),
            published,
            new_icons: Vec::new(),
            own: None,
            window_look: OWN,
            engine: None,
            moment,
            base,
            pictures: HashMap::new(),
            bytes: 0,
            drawing: HashMap::new(),
            waiters: VecDeque::new(),
            wanted: Vec::new(),
            past: None,
            viewers: Vec::new(),
            failed: HashMap::new(),
            failure: None,
            window_turns: 0,
            turn: 0,
            looked_at: Instant::now(),
            must_look: false,
            last_number: 0,
            drawn: 0,
            workers: Vec::new(),
            threads: 0,
            idle: 0,
            is_closing: false,
        };
        drop(state.serve(styles, &icons, signature));
        let shared = Shared { world, fonts, icons, limits, signature, disk, is_style_given, state: Mutex::new(state), news: Condvar::new(), on_picture: Mutex::new(None), listeners: Mutex::default() };
        Ok(Tiles { shared: Arc::new(shared) })
    }

    /// The word in addresses and the name of each style that can be asked for, the usual one first.
    pub fn styles(&self) -> Vec<(String, String)> {
        lock(&self.shared.state).looks.iter().map(|look| (look.address.clone(), look.style.name.clone())).collect()
    }

    /// One of them, by its word in addresses.
    pub fn style(&self, address: &str) -> Option<Arc<Style>> {
        lock(&self.shared.state).look_of(address).map(|look| look.style.clone())
    }

    /// Those of the program and of the world. A copy follows the world too.
    pub fn icons(&self) -> &Icons {
        &self.shared.icons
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
        let usual = lock(&self.shared.state).looks[0].number;
        let _asked = self.ask(usual, zoom, x, y, scale, move |png| tell.send(png).unwrap_or_default());
        told.recv().unwrap_or_else(|_| Err(Arc::new(store::Error::Cancelled)))
    }

    /// The same without waiting, in any style: `call` gets the file, at once if it is there, or else from another thread, unless
    /// what is returned is dropped before. None: there is no such style.
    pub fn ask_png(&self, style: &str, zoom: u8, x: u32, y: u32, scale: u32, call: impl FnOnce(Png) + Send + 'static) -> Option<Asked> {
        let look = lock(&self.shared.state).look_of(style)?.number;
        Some(self.ask(look, zoom, x, y, scale, call))
    }

    fn ask(&self, look: u32, zoom: u8, x: u32, y: u32, scale: u32, call: impl FnOnce(Png) + Send + 'static) -> Asked {
        let shared = &self.shared;
        let (block, rank) = Block::of_tile(zoom, x, y);
        let key = Key { look, block, scale, at: None };
        let there = |number| Asked { shared: Weak::new(), number };
        let (moment, seen) = {
            let mut state = lock(&shared.state);
            // another program may have published a style
            shared.look_soon(&mut state);
            if let Some(image) = current_image(&mut state, &key) {
                drop(state);
                call(Ok(Arc::new(image.tile_png(TILE * scale, rank, Compression::Fast))));
                return there(None);
            }
            (state.moment.clone(), state.look(look).and_then(|look| look.kept.clone()))
        };
        if let (Some(disk), Some(seen)) = (&shared.disk, &seen) {
            match disk.find(disk::Place { look: seen, block, scale }, &moment, Some(rank)) {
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
        let (number, since, version) = (state.number(), state.moment.revision, state.version_of(look));
        // the style may have left since we looked
        let key = Key { look: state.look(look).map_or(state.looks[0].number, |look| look.number), ..key };
        state.waiters.push_back(Waiter { number, key, rank, since, version, call: Box::new(call) });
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

    /// To be called after each upload, once a style was published, and once the world has another icon.
    pub fn world_changed(&self) -> store::Result<()> {
        self.shared.world_changed()
    }

    /// The style of the window, such as a draft, whatever the server gives; None: the usual one. While the new pictures are
    /// drawn, the window keeps the last ones.
    pub fn show_style(&self, style: Option<Style>) {
        let mut state = lock(&self.shared.state);
        if state.own.as_ref().map(|own| &*own.style) == style.as_ref() {
            return;
        }
        state.own = style.map(|style| Look { number: OWN, address: String::new(), style: Arc::new(style), version: 0, kept: None });
        self.shared.show_again(state);
    }

    /// Has the window's pictures drawn by something else than the processor; None: by the processor. What is served never is.
    pub fn draw_window_with(&self, engine: Option<Arc<Engine>>) {
        let mut state = lock(&self.shared.state);
        if state.engine.is_none() && engine.is_none() {
            return;
        }
        if state.own.is_none() {
            state.own = Some(Look { number: OWN, kept: None, ..state.looks[0].clone() });
        }
        state.engine = engine;
        self.shared.show_again(state);
    }
}

impl Shared {
    /// The look of the window changed: its pictures stay until others come.
    fn show_again(self: &Arc<Self>, mut state: MutexGuard<State>) {
        state.pictures.iter_mut().filter(|(key, _)| key.look == OWN).for_each(|(_, drawn)| drawn.picture.is_current = false);
        let gone = state.settle_window();
        self.wake(&mut state);
        drop(state);
        drop(gone);
        self.tell_window();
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
        if state.looked_at.elapsed() >= LOOK_PERIOD {
            state.looked_at = Instant::now();
            state.must_look = true;
            self.wake(state);
        }
    }

    /// Threads come as they are needed and leave when they are not: each one keeps a canvas and the letters it has drawn, a
    /// hundred megabytes in a dense town.
    fn wake(self: &Arc<Self>, state: &mut State) {
        let has_work = state.must_look || state.has_draft_news() || state.next_for_server().is_some() || state.next_for_window().is_some() || state.next_for_viewers().is_some();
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
        let (before, published_before) = {
            let state = lock(&self.state);
            (state.moment.clone(), state.published.clone())
        };
        let (now, base, areas, published, styles) = {
            let snapshot = self.world.read()?;
            let new_icons = self.icons.learn(&snapshot)?;
            if !new_icons.is_empty() {
                lock(&self.state).new_icons.extend(new_icons);
            }
            let published = snapshot.published()?;
            let styles = (published != published_before && !self.is_style_given).then(|| published_styles(&snapshot, published.usual.as_deref())).transpose()?;
            (Moment::now(&snapshot)?, snapshot.settings()?.base, snapshot.redrawn_since(before.revision)?, published, styles)
        };
        let mut state = lock(&self.state);
        if state.published != published_before {
            // another thread has seen a publication meanwhile, maybe a later one
            drop(state);
            return self.world_changed();
        }
        state.published = published;
        // one is only named once it is there, but by hand
        let new_icons = std::mem::take(&mut state.new_icons);
        let is_missing_one = |look: &Look| look.style.own_icons().any(|name| new_icons.iter().any(|new| new == name));
        let has_new_icon = !new_icons.is_empty() && state.looks.iter().chain(&state.own).chain(state.drafts.iter().filter_map(|draft| draft.look.as_ref())).any(is_missing_one);
        let is_all_old = base != state.base || has_new_icon;
        if now.revision <= before.revision && !is_all_old && styles.is_none() {
            return Ok(());
        }
        state.base = base;
        if is_all_old {
            for look in &mut state.looks {
                look.kept = kept(&look.style, &self.icons, self.signature, base);
            }
        }
        let is_everywhere = is_all_old || styles.is_some();
        let gone = styles.map(|styles| state.serve(styles, &self.icons, self.signature));
        let State { looks, own, drafts, viewers, pictures, drawing, .. } = &mut *state;
        let style_of = |number: u32| looks.iter().chain(&*own).chain(drafts.iter().filter_map(|draft| draft.look.as_ref())).find(|look| look.number == number).map(|look| &look.style);
        // the past does not change, but for the base and the icons, which were always what they are now
        let is_touched = |key: &Key| is_all_old || key.at.is_none() && style_of(key.look).is_some_and(|style| touches(&areas, key.block, style));
        for (key, drawn) in pictures.iter_mut() {
            drawn.picture.is_current &= drawn.revision >= now.revision && !is_all_old || !is_touched(key);
        }
        for (key, changed) in drawing.iter_mut() {
            if is_touched(key) {
                *changed = (*changed).max(if is_all_old { Revision::MAX } else { now.revision });
            }
        }
        for place in viewers.iter_mut().flat_map(|viewed| &mut viewed.blocks) {
            place.is_due |= place.key.as_ref().is_some_and(|key| is_touched(key));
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
        for past in state.viewers.iter_mut().filter_map(|viewed| viewed.past.as_mut()) {
            past.areas.extend(&areas);
        }
        state.settle_viewers();
        state.failed.clear();
        self.wake(&mut state);
        let woken = state.viewers_to_wake();
        drop(state);
        drop(gone);
        woken.into_iter().for_each(|wake| wake());
        // after the pictures: a block being kept is not, or is taken out here
        if let Some(disk) = &self.disk {
            disk.catch_up(&self.world)?;
        }
        self.tell(&WorldChange { revision, areas: (!is_everywhere).then_some(areas) });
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
            if let Some((number, version, entries)) = state.take_draft_news() {
                drop(state);
                let style = Style::from_entries(&entries);
                state = lock(&self.state);
                state.set_draft(number, version, style);
                // it may be what is published again, whose pictures are there
                let woken = state.viewers_to_wake();
                drop(state);
                woken.into_iter().for_each(|wake| wake());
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
            let is_alone = state.drawing.is_empty()
                && !state.waiters.iter().map(|waiter| &waiter.key).chain(&state.wanted).any(|other| *other != key && !state.is_current(other))
                && state.viewers.iter().all(|viewed| state.next_for_viewer(viewed).is_none_or(|other| other == key));
            let cores = if is_alone { self.limits.cores.clamp(1, MOST_CORES_FOR_ONE) } else { 1 };
            let look = state.look(key.look).cloned().expect("what is asked for follows the looks that are there");
            state.drawing.insert(key, 0);
            let (moment, base) = (state.moment.clone(), state.base);
            let is_on_screen = state.wanted.contains(&key) || state.viewers.iter().any(|viewed| viewed.due().any(|due| due == key));
            let engine = state.engine.clone().filter(|_| key.look == OWN);
            // someone else can start on what remains
            self.wake(&mut state);
            drop(state);
            let made = catch_unwind(AssertUnwindSafe(|| self.make(&mut painter, &look, key, moment, base, cores, is_on_screen, engine.as_deref()))).unwrap_or_else(|_| {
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
            Ok(snapshot.revision > state.moment.revision || base != state.base || snapshot.published()? != state.published)
        };
        if let Err(e) = has_changed().and_then(|has_changed| if has_changed { self.world_changed() } else { Ok(()) }) {
            log::error!("changes of the world: {e}");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make(&self, painter: &mut Painter, look: &Look, key: Key, moment: Moment, base: Base, cores: usize, is_on_screen: bool, engine: Option<&Engine>) -> store::Result<Made> {
        // the server has looked there already
        if let (Some(disk), Some(kept), true, None) = (&self.disk, &look.kept, is_on_screen, key.at) {
            let place = disk::Place { look: kept, block: key.block, scale: key.scale };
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
        let list = painter.list(&look.style, base_now, view, &shapes);
        let image = engine.and_then(|engine| engine(&list)).unwrap_or_else(|| painter.draw_list(&list, cores));
        // `look` is known to the disk with the other base
        Ok(Made { image, moment, is_kept: self.disk.is_none() || look.kept.is_none() || base_now != base || key.at.is_some(), is_drawn: true })
    }

    fn deliver(self: &Arc<Self>, key: Key, look: &Look, made: store::Result<Made>) {
        let mut state = lock(&self.state);
        let changed = state.drawing.remove(&key).unwrap_or(0);
        let look_now = state.look(key.look).map(|now| now.style.clone());
        let made = match made {
            Ok(made) => made,
            Err(e) => {
                log::error!("drawing {key:?}: {e}");
                let failure = Arc::new(e);
                state.failed.insert(key, Instant::now());
                state.failure = Some(failure.clone());
                let refused = take_waiters(&mut state, |waiter| waiter.key == key);
                let waiting = state.viewers_waiting_for(key);
                drop(state);
                self.tell_window();
                waiting.into_iter().for_each(|wake| wake());
                refused.into_iter().for_each(|waiter| (waiter.call)(Err(failure.clone())));
                return;
            }
        };
        state.drawn += made.is_drawn as u64;
        // the style was replaced meanwhile: those who wait have it drawn again, but a draft shows how it goes on changing
        let is_same_look = look_now.as_ref().is_some_and(|now| Arc::ptr_eq(now, &look.style));
        if !is_same_look && (key.look != OWN && !state.is_draft(key.look) || look_now.is_none()) {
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
        let served = take_waiters(&mut state, |waiter| (is_same_look || look.version >= waiter.version) && waiter.key == key && waiter.since <= revision);
        let woken = state.viewers_to_wake();
        self.wake(&mut state);
        drop(state);
        drop((before, gone));
        self.tell_window();
        woken.into_iter().for_each(|wake| wake());
        for waiter in served {
            (waiter.call)(Ok(Arc::new(image.tile_png(TILE * key.scale, waiter.rank, Compression::Fast))));
        }
        if let (Some(disk), Some(kept), false, true) = (&self.disk, &look.kept, made.is_kept, is_same_look) {
            let files = image.tiles_png(TILE * key.scale, Compression::Fast);
            let is_still_right = || lock(&self.state).pictures.get(&key).is_some_and(|drawn| drawn.picture.number == number && drawn.picture.is_current);
            let place = disk::Place { look: kept, block: key.block, scale: key.scale };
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
