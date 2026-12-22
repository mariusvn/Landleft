//! The pictures of an open world, for its server and its window: drawn when someone asks, kept until what they show changes.
//!
//! shortcut: one thread, nothing leaves the memory, and any upload makes all pictures stale; block D3 replaces the inside.

use crate::{Block, Compression, Fonts, Icons, Image, Painter, Style, TILE};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use store::{Revision, World};

/// A block as it was last drawn.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    /// Another one each time the block is drawn: tells that a texture must be sent again.
    pub number: u64,
    /// False once the world or the style changed: better than nothing until the next one comes.
    pub is_current: bool,
}

type Key = (Block, u32);

struct Drawn {
    picture: Picture,
    revision: Revision,
}

struct State {
    style: Arc<Style>,
    pictures: HashMap<Key, Drawn>,
    /// The most urgent first.
    wanted: Vec<Key>,
    /// Of the server, before those of the window.
    awaited: Vec<Key>,
    revision: Revision,
    last_number: u64,
    failure: Option<Arc<store::Error>>,
    is_closing: bool,
}

struct Shared {
    world: Arc<World>,
    state: Mutex<State>,
    /// Something was asked for, or drawn.
    news: Condvar,
    on_picture: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Tiles {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Tiles {
    pub fn new(world: Arc<World>, style: Style, fonts: Fonts, icons: Icons) -> store::Result<Tiles> {
        let revision = world.read()?.revision;
        let state = State { style: Arc::new(style), pictures: HashMap::new(), wanted: vec![], awaited: vec![], revision, last_number: 0, failure: None, is_closing: false };
        let shared = Arc::new(Shared { world, state: Mutex::new(state), news: Condvar::new(), on_picture: Mutex::new(None) });
        let worker = std::thread::spawn({
            let shared = shared.clone();
            move || draw_what_is_asked(&shared, Painter::new(&fonts, &icons))
        });
        Ok(Tiles { shared, worker: Some(worker) })
    }

    /// The file of a tile, up to date. Waits for it: for the server. `scale`: 2 for `@2x`.
    pub fn png(&self, zoom: u8, x: u32, y: u32, scale: u32) -> Result<Arc<Vec<u8>>, Arc<store::Error>> {
        let (block, rank) = Block::of_tile(zoom, x, y);
        let key = (block, scale);
        let mut state = self.shared.state();
        loop {
            if let Some(drawn) = state.pictures.get(&key).filter(|drawn| drawn.picture.is_current) {
                let image = drawn.picture.image.clone();
                drop(state);
                return Ok(Arc::new(image.tiles_png(TILE * scale, Compression::Fast).swap_remove(rank)));
            }
            if let Some(failure) = state.failure.take() {
                return Err(failure);
            }
            if !state.awaited.contains(&key) {
                state.awaited.push(key);
                self.shared.news.notify_all();
            }
            state = self.shared.news.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The last picture of a block, if it was ever drawn. Never waits: for the window, at each frame.
    pub fn picture(&self, block: Block, scale: u32) -> Option<Picture> {
        self.shared.state().pictures.get(&(block, scale)).map(|drawn| drawn.picture.clone())
    }

    /// What the window shows now, the most urgent first. Replaces what it wanted before: a block that left the screen is not
    /// drawn for nothing. Those that are current cost nothing.
    pub fn want(&self, blocks: &[Block], scale: u32) {
        self.shared.state().wanted = blocks.iter().map(|&block| (block, scale)).collect();
        self.shared.news.notify_all();
    }

    /// Called from another thread each time a picture is ready or becomes stale: the window then draws itself again.
    pub fn on_picture(&self, call: impl Fn() + Send + 'static) {
        *self.shared.on_picture.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(call));
    }

    /// To be called after each upload.
    pub fn world_changed(&self) -> store::Result<()> {
        let revision = self.shared.world.read()?.revision;
        let mut state = self.shared.state();
        state.revision = revision;
        for drawn in state.pictures.values_mut() {
            drawn.picture.is_current &= drawn.revision >= revision;
        }
        drop(state);
        tell(&self.shared);
        Ok(())
    }

    pub fn set_style(&self, style: Style) {
        let mut state = self.shared.state();
        state.style = Arc::new(style);
        state.pictures.values_mut().for_each(|drawn| drawn.picture.is_current = false);
        drop(state);
        tell(&self.shared);
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        self.shared.state().is_closing = true;
        self.shared.news.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn tell(shared: &Shared) {
    shared.news.notify_all();
    if let Some(call) = &*shared.on_picture.lock().unwrap_or_else(PoisonError::into_inner) {
        call();
    }
}

fn draw_what_is_asked(shared: &Shared, mut painter: Painter) {
    let mut state = shared.state();
    while !state.is_closing {
        let next = state.awaited.iter().chain(&state.wanted).find(|key| state.pictures.get(key).is_none_or(|drawn| !drawn.picture.is_current)).copied();
        let Some(key) = next else {
            state.awaited.clear();
            state = shared.news.wait(state).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let style = state.style.clone();
        drop(state);
        let drawn = draw(&shared.world, &mut painter, &style, key);
        state = shared.state();
        match drawn {
            Ok((image, revision)) => {
                state.last_number += 1;
                let is_current = revision >= state.revision && Arc::ptr_eq(&style, &state.style);
                let picture = Picture { image: Arc::new(image), number: state.last_number, is_current };
                state.pictures.insert(key, Drawn { picture, revision });
            }
            Err(e) => {
                log::error!("drawing {key:?}: {e}");
                state.failure = Some(Arc::new(e));
                state.awaited.clear();
                state.wanted.clear();
            }
        }
        drop(state);
        tell(shared);
        state = shared.state();
    }
}

fn draw(world: &World, painter: &mut Painter, style: &Style, (block, scale): Key) -> store::Result<(Image, Revision)> {
    let snapshot = world.read()?;
    let view = block.view(scale);
    let mut shapes = Vec::new();
    snapshot.shapes(view.frame(style), block.zoom, None, &mut |shape| {
        shapes.push(shape);
        Ok(())
    })?;
    let image = painter.draw(style, snapshot.settings()?.base, view, &shapes, 1);
    Ok((image, snapshot.revision))
}
