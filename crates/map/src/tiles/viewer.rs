//! The map for somebody who looks at it from another computer: the tiles of their screen, drawn while they are on it, and given one by one
//! as fast as they are taken.

use super::{lock, touches, Drawn, Key, Past, Picture, Shared, State, Tiles, FAILURE_PAUSE};
use crate::image::Compression;
use crate::{Block, Image, Style, TILE};
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use store::{Revision, LAST_ZOOM};

/// In one list. A large screen shows two hundred.
const MOST_TILES: usize = 1024;
/// Blocks drawn before anything of them is taken, 16 MB each: the pictures of somebody on a slow line wait to be drawn, not to be sent.
const MOST_AHEAD: usize = 4;

/// What a map shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MapLook {
    /// Its word in addresses.
    pub style: String,
    /// Otherwise what was published of it.
    pub is_draft: bool,
    /// The upload after which the world is shown; None: as it is now.
    pub at: Option<Revision>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TileId {
    pub zoom: u8,
    pub x: u32,
    pub y: u32,
}

/// What is told of a tile.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TileNews {
    /// The one given with the list it was taken for.
    pub list: u64,
    pub tile: TileId,
    /// Of its picture: two that are the same have the same number, whatever was drawn meanwhile, also after a restart.
    pub version: u64,
    /// The file. None: they have this version already.
    pub png: Option<Vec<u8>>,
    /// False: the world or the style has changed since, and another one is being drawn.
    pub is_current: bool,
}

struct ViewedTile {
    id: TileId,
    /// Its place in `Viewed::blocks`, and its rank in this block.
    block: usize,
    rank: usize,
    /// The version they have.
    known: Option<u64>,
    /// What they were told last. None: nothing yet.
    told_current: Option<bool>,
    /// `Picture::number` of the last one that was looked at for them.
    seen: u64,
}

pub(super) struct ViewedBlock {
    block: Block,
    /// None: there is no such style.
    pub key: Option<Key>,
    /// They may not have it as it is now.
    pub is_due: bool,
}

/// What one viewer has on screen.
pub(super) struct Viewed {
    number: u64,
    list: u64,
    look: Option<MapLook>,
    /// Another one each time `look` or `scale` changes.
    look_number: u64,
    scale: u32,
    pub blocks: Vec<ViewedBlock>,
    /// The most urgent first.
    tiles: Vec<ViewedTile>,
    pub past: Option<Past>,
    /// The number of the last picture when the list came: older ones only count if they are current.
    since: u64,
    wake: Wake,
}

pub(super) type Wake = Arc<dyn Fn() + Send + Sync>;

impl ViewedTile {
    fn is_news(&self, picture: &Picture, since: u64) -> bool {
        picture.number != self.seen && (picture.is_current || picture.number > since)
    }
}

impl Viewed {
    pub fn shows_draft(&self, word: &str) -> bool {
        self.look.as_ref().is_some_and(|look| look.is_draft && look.style == word)
    }

    /// The blocks they still wait for.
    pub fn due(&self) -> impl Iterator<Item = Key> {
        self.blocks.iter().filter(|place| place.is_due).filter_map(|place| place.key)
    }

    /// Of each block, whether there is something in it to be taken.
    fn ready(&self, pictures: &HashMap<Key, Drawn>) -> Vec<bool> {
        let mut ready = vec![false; self.blocks.len()];
        for tile in &self.tiles {
            let place = &self.blocks[tile.block];
            if place.is_due && !ready[tile.block] && let Some(drawn) = place.key.and_then(|key| pictures.get(&key)) {
                ready[tile.block] = tile.is_news(&drawn.picture, self.since);
            }
        }
        ready
    }

    fn replace(&mut self, list: u64, look: &MapLook, scale: u32, wanted: &[(TileId, Option<u64>)], number: u64) {
        let (mut old_tiles, mut old_blocks) = (HashMap::new(), HashMap::new());
        let (tiles, blocks) = (std::mem::take(&mut self.tiles), std::mem::take(&mut self.blocks));
        if self.look.as_ref() == Some(look) && self.scale == scale {
            old_tiles.extend(tiles.into_iter().map(|tile| (tile.id, tile)));
            old_blocks.extend(blocks.into_iter().map(|place| (place.block, place)));
        } else {
            (self.look, self.scale, self.look_number) = (Some(look.clone()), scale, number);
        }
        (self.list, self.since) = (list, number);
        let mut places: HashMap<Block, usize> = HashMap::new();
        let is_in_world = |id: &TileId| id.zoom <= LAST_ZOOM && id.x < 1 << id.zoom && id.y < 1 << id.zoom;
        for &(id, known) in wanted.iter().filter(|(id, _)| is_in_world(id)).take(MOST_TILES) {
            let (block, rank) = Block::of_tile(id.zoom, id.x, id.y);
            let at = *places.entry(block).or_insert(self.blocks.len());
            if at == self.blocks.len() {
                self.blocks.push(old_blocks.remove(&block).unwrap_or(ViewedBlock { block, key: None, is_due: true }));
            }
            // one that stays was told already, or will be: what they say they have may be older than what is on its way
            let tile = old_tiles.remove(&id).unwrap_or_else(|| {
                self.blocks[at].is_due = true;
                ViewedTile { id, block: at, rank, known, told_current: None, seen: 0 }
            });
            self.tiles.push(ViewedTile { block: at, ..tile });
        }
    }
}

/// A picture to be cut for a tile.
struct Picked {
    image: Arc<Image>,
    is_current: bool,
    list: u64,
    look_number: u64,
    id: TileId,
    rank: usize,
    side: u32,
}

impl State {
    /// None: there is no such style.
    fn number_of(&self, look: &MapLook) -> Option<u32> {
        if look.is_draft { self.draft_number(&look.style) } else { self.look_of(&look.style).map(|look| look.number) }
    }

    /// Something that these pictures show has changed.
    pub(super) fn make_due(&mut self, is_changed: impl Fn(&Key) -> bool) {
        for place in self.viewers.iter_mut().flat_map(|viewed| &mut viewed.blocks) {
            place.is_due |= place.key.as_ref().is_some_and(|key| is_changed(key));
        }
    }

    /// To be called when a list, a style, a draft or the past changed.
    pub(super) fn settle_viewers(&mut self) {
        let mut viewers = std::mem::take(&mut self.viewers);
        for Viewed { look, scale, blocks, past, .. } in &mut viewers {
            let number = look.as_ref().and_then(|look| self.number_of(look));
            let shown: Option<(u32, Arc<Style>)> = number.and_then(|number| Some((number, self.look(number)?.style.clone())));
            if let Some(past) = past {
                past.touched.clear();
            }
            for place in blocks {
                let block = place.block;
                let key = shown.as_ref().map(|(look, style)| {
                    let at = past.as_mut().and_then(|past| {
                        let areas = &past.areas;
                        past.touched.entry(block).or_insert_with(|| touches(areas, block, style)).then_some(past.revision)
                    });
                    Key { look: *look, block, scale: *scale, at }
                });
                if key != place.key {
                    (place.key, place.is_due) = (key, true);
                }
            }
        }
        self.viewers = viewers;
    }

    /// The next block to draw for a viewer.
    pub(super) fn next_for_viewer(&self, viewed: &Viewed) -> Option<Key> {
        let ready = viewed.ready(&self.pictures);
        if ready.iter().filter(|is_ready| **is_ready).count() >= MOST_AHEAD {
            return None;
        }
        let may_be_drawn = |key: &Key| !self.is_current(key) && !self.drawing.contains_key(key) && self.failed.get(key).is_none_or(|at| at.elapsed() >= FAILURE_PAUSE);
        viewed.blocks.iter().zip(ready).filter(|(place, is_ready)| place.is_due && !is_ready).filter_map(|(place, _)| place.key).find(may_be_drawn)
    }

    /// Those that have something to take: to be called without the lock.
    pub(super) fn viewers_to_wake(&self) -> Vec<Wake> {
        self.viewers.iter().filter(|viewed| viewed.ready(&self.pictures).contains(&true)).map(|viewed| viewed.wake.clone()).collect()
    }

    /// Those that wait for this block: to be called without the lock.
    pub(super) fn viewers_waiting_for(&self, key: Key) -> Vec<Wake> {
        self.viewers.iter().filter(|viewed| viewed.due().any(|due| due == key)).map(|viewed| viewed.wake.clone()).collect()
    }

    /// The most urgent tile whose picture they have not seen.
    fn pick(&mut self, viewer: u64) -> Option<Picked> {
        let used = self.number();
        let State { viewers, pictures, .. } = self;
        let Viewed { list, look_number, scale, blocks, tiles, since, .. } = viewers.iter_mut().find(|viewed| viewed.number == viewer)?;
        let at = tiles.iter().position(|tile| {
            let place = &blocks[tile.block];
            place.is_due && place.key.and_then(|key| pictures.get(&key)).is_some_and(|drawn| tile.is_news(&drawn.picture, *since))
        })?;
        let tile = &mut tiles[at];
        let (id, rank, block) = (tile.id, tile.rank, tile.block);
        let drawn = pictures.get_mut(&blocks[block].key?)?;
        (drawn.used, tile.seen) = (used, drawn.picture.number);
        let Picture { image, number, is_current } = drawn.picture.clone();
        if is_current && tiles.iter().all(|other| other.block != block || other.seen == number) {
            // its picture may leave the memory now
            blocks[block].is_due = false;
        }
        Some(Picked { image, is_current, list: *list, look_number: *look_number, id, rank, side: TILE * *scale })
    }

    /// Notes what they will have. None: nothing to tell; else whether they have this version already.
    fn tell(&mut self, viewer: u64, picked: &Picked, version: u64) -> Option<bool> {
        let viewed = self.viewers.iter_mut().find(|viewed| viewed.number == viewer && viewed.look_number == picked.look_number)?;
        // it may have left the screen meanwhile
        let tile = viewed.tiles.iter_mut().find(|tile| tile.id == picked.id)?;
        let is_known = tile.known == Some(version);
        if is_known && tile.told_current == Some(picked.is_current) {
            return None;
        }
        (tile.known, tile.told_current) = (Some(version), Some(picked.is_current));
        Some(is_known)
    }
}

/// One map that somebody looks at from another computer. Dropped: nothing is drawn for it any more.
pub struct Viewer {
    shared: Weak<Shared>,
    number: u64,
}

impl Tiles {
    /// `wake`: called from another thread each time `Viewer::next` may have something. It must not wait.
    pub fn viewer(&self, wake: impl Fn() + Send + Sync + 'static) -> Viewer {
        let mut state = lock(&self.shared.state);
        let number = state.number();
        let viewed = Viewed { number, list: 0, look: None, look_number: 0, scale: 1, blocks: Vec::new(), tiles: Vec::new(), past: None, since: 0, wake: Arc::new(wake) };
        state.viewers.push(viewed);
        Viewer { shared: Arc::downgrade(&self.shared), number }
    }
}

impl Viewer {
    /// The tiles on their screen, the most urgent first, each with the version they have. Replaces the list before: what left is not drawn.
    /// It holds until the next one: a tile that changes is given again without being asked for.
    ///
    /// - `list`: any number, repeated in what is told, so that they know which look a tile is of.
    /// - A tile that stays, in the same look, is not told again: they keep what they have of the tiles that are in their list. The version only
    ///   counts for those that come.
    /// - False: there is no such style, and nothing will come. May read the world file: not for a thread that must not wait. From one
    ///   thread at a time.
    pub fn want(&self, list: u64, look: &MapLook, scale: u32, tiles: &[(TileId, Option<u64>)]) -> store::Result<bool> {
        let Some(shared) = self.shared.upgrade() else { return Ok(false) };
        if look.is_draft {
            shared.open_draft(&look.style)?;
        }
        let shown_date = |state: &State| state.viewers.iter().find(|viewed| viewed.number == self.number).and_then(|viewed| viewed.past.as_ref()).map(|past| past.revision);
        let is_same_date = shown_date(&lock(&shared.state)) == look.at;
        loop {
            let (now, areas) = match look.at.filter(|_| !is_same_date) {
                Some(revision) => {
                    let snapshot = shared.world.read()?;
                    (snapshot.revision, snapshot.redrawn_since(revision)?)
                }
                None => (Revision::MAX, Vec::new()),
            };
            let mut state = lock(&shared.state);
            // an upload arrived meanwhile: what it changed is missing here
            if state.moment.revision > now {
                continue;
            }
            let number = state.number();
            let Some(viewed) = state.viewers.iter_mut().find(|viewed| viewed.number == self.number) else { return Ok(false) };
            if !is_same_date {
                viewed.past = look.at.map(|revision| Past { revision, areas, touched: HashMap::new() });
            }
            viewed.replace(list, look, scale.clamp(1, 2), tiles, number);
            state.settle_viewers();
            shared.wake(&mut state);
            return Ok(state.number_of(look).is_some());
        }
    }

    /// The most urgent of what is ready, to be called until there is nothing left: after each `want`, and when woken up. What is taken slowly is
    /// drawn less often, and is always the last picture there is. Cuts and packs a tile, a millisecond or two. From one thread at a time.
    pub fn next(&self) -> Option<TileNews> {
        let shared = self.shared.upgrade()?;
        loop {
            let picked = {
                let mut state = lock(&shared.state);
                let picked = state.pick(self.number)?;
                // there may be room to draw another one
                shared.wake(&mut state);
                picked
            };
            let version = picked.image.tile_version(picked.side, picked.rank);
            let Some(is_known) = lock(&shared.state).tell(self.number, &picked, version) else { continue };
            let png = (!is_known).then(|| picked.image.tile_png(picked.side, picked.rank, Compression::Fast));
            return Some(TileNews { list: picked.list, tile: picked.id, version, png, is_current: picked.is_current });
        }
    }

    /// Whether something they wait for could not be drawn, or there is no such style. It is tried again by itself, and they are also woken up
    /// when it fails.
    pub fn has_failed(&self) -> bool {
        let Some(shared) = self.shared.upgrade() else { return false };
        let state = lock(&shared.state);
        let viewed = state.viewers.iter().find(|viewed| viewed.number == self.number);
        viewed.is_some_and(|viewed| viewed.blocks.iter().any(|place| place.is_due && place.key.is_none_or(|key| state.failed.contains_key(&key))))
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else { return };
        let left = {
            let mut state = lock(&shared.state);
            let at = state.viewers.iter().position(|viewed| viewed.number == self.number);
            at.map(|at| state.viewers.swap_remove(at))
        };
        // what the call holds is not ours to drop under the lock
        drop(left);
    }
}
