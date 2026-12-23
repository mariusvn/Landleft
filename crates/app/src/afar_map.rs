//! The map of a guest: the host draws it, this window says what shows and keeps what came. Files stay in memory as they came, and are
//! only unpacked, on a thread, on their way to the graphics card.

use crate::map_ui::Source;
use crate::textures::{visible_tiles, wanted_tiles, Part};
use crate::view::{MapView, Spot};
use egui::{Color32, ColorImage, Context};
use map::{MapLook, TileId, TILE};
use session::{Remote, WantedTiles};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Bytes of files. More only when a screen shows more.
const KEPT: usize = 128 << 20;
/// Between two lists while the map moves: a list is some 2 KB, on the same line as what is typed.
const PERIOD: Duration = Duration::from_millis(100);

/// Something that can be shown: a look, and the pixels of its pictures for one of the map.
type Look = (MapLook, u32);

struct Kept {
    version: u64,
    file: Arc<Vec<u8>>,
    /// The last list it was in.
    used: u64,
    /// Of the present list: whether the host said that this is the last picture. False: another one comes, or nothing was said yet.
    is_current: bool,
}

/// To be unpacked: the files of the tiles of a part, row after row.
struct ToUnpack {
    part: Part,
    number: u64,
    files: Vec<Arc<Vec<u8>>>,
}

pub struct AfarMap {
    /// Which one of `session::MAPS`.
    map: u8,
    /// All that were shown. A list is one of them, by its rank.
    looks: Vec<Look>,
    look: usize,
    /// The number of the last list, and the look of each.
    list: u64,
    look_of_list: Vec<usize>,
    listed: Vec<TileId>,
    listed_at: Option<Instant>,
    /// The host may no longer know of the last list.
    is_forgotten: bool,
    kept: HashMap<(usize, TileId), Kept>,
    kept_bytes: usize,
    to_unpack: Sender<ToUnpack>,
    unpacked: Receiver<(Part, u64, Option<ColorImage>)>,
    /// Being unpacked, or that cannot be.
    unpacking: HashSet<(Part, u64)>,
    ready: HashMap<Part, (u64, ColorImage)>,
}

impl AfarMap {
    pub fn new(map: u8, ctx: &Context) -> AfarMap {
        let ((to_unpack, asked), (sender, unpacked), ctx) = (channel::<ToUnpack>(), channel(), ctx.clone());
        // ends with the map
        std::thread::spawn(move || {
            for ToUnpack { part, number, files } in asked {
                if sender.send((part, number, unpack(part, &files))).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        AfarMap {
            map,
            looks: Vec::new(),
            look: 0,
            list: 0,
            look_of_list: Vec::new(),
            listed: Vec::new(),
            listed_at: None,
            is_forgotten: false,
            kept: HashMap::new(),
            kept_bytes: 0,
            to_unpack,
            unpacked,
            unpacking: HashSet::new(),
            ready: HashMap::new(),
        }
    }

    /// After `News::StartAgain`.
    pub fn start_again(&mut self) {
        self.is_forgotten = true;
    }

    /// The host draws nothing more for it.
    pub fn close(&mut self, remote: &Remote) {
        if let Some((look, scale)) = self.looks.get(self.look).cloned() {
            remote.show_map(self.map, WantedTiles { list: 0, look, scale, tiles: Vec::new() });
        }
        (self.is_forgotten, self.listed) = (true, Vec::new());
    }

    fn show(&mut self, remote: &Remote, look: MapLook, scale: u32) {
        self.receive(remote);
        let look = (look, scale);
        if self.looks.get(self.look) == Some(&look) {
            return;
        }
        let known = self.looks.iter().position(|known| *known == look);
        self.look = known.unwrap_or(self.looks.len());
        if known.is_none() {
            self.looks.push(look);
        }
        self.listed.clear();
        self.ready.clear();
    }

    fn receive(&mut self, remote: &Remote) {
        for news in remote.pictures(self.map) {
            // from the present host or the one before, of a list of this window: they are never numbered twice
            let Some(&look) = (news.list as usize).checked_sub(1).and_then(|at| self.look_of_list.get(at)) else { continue };
            let kept = self.kept.get_mut(&(look, news.tile));
            match (news.png, kept) {
                (Some(file), _) => {
                    self.kept_bytes += file.len();
                    let kept = Kept { version: news.version, file: Arc::new(file), used: self.list, is_current: news.is_current };
                    if let Some(old) = self.kept.insert((look, news.tile), kept) {
                        self.kept_bytes -= old.file.len();
                    }
                }
                (None, Some(kept)) if kept.version == news.version => kept.is_current = news.is_current,
                // thrown away since it was asked for
                (None, _) => self.is_forgotten = true,
            }
        }
        for (part, number, image) in self.unpacked.try_iter() {
            // one that cannot be read stays there: it is not tried again
            if let Some(image) = image {
                self.unpacking.remove(&(part, number));
                self.ready.insert(part, (number, image));
            }
        }
    }

    /// Gives when to call it again, if it is too early.
    fn say(&mut self, remote: &Remote, wanted: Vec<TileId>) -> Option<Duration> {
        if wanted == self.listed && !self.is_forgotten {
            return None;
        }
        if let Some(rest) = self.listed_at.and_then(|at| PERIOD.checked_sub(at.elapsed())) {
            return Some(rest);
        }
        // a number that does not follow makes the host tell everything again, see `WantedTiles::list`
        for _ in 0..1 + usize::from(self.is_forgotten) {
            self.list += 1;
            self.look_of_list.push(self.look);
        }
        let before: HashSet<TileId> = if self.is_forgotten { HashSet::new() } else { self.listed.iter().copied().collect() };
        let mut tiles = Vec::with_capacity(wanted.len());
        for &tile in &wanted {
            let kept = self.kept.get_mut(&(self.look, tile));
            tiles.push((tile, kept.as_ref().map(|kept| kept.version)));
            if let Some(kept) = kept {
                kept.used = self.list;
                // the host only speaks again of those that come
                kept.is_current &= before.contains(&tile);
            }
        }
        remote.show_map(self.map, WantedTiles { list: self.list, look: self.looks[self.look].0.clone(), scale: self.looks[self.look].1, tiles });
        (self.listed, self.listed_at, self.is_forgotten) = (wanted, Some(Instant::now()), false);
        self.throw_away();
        None
    }

    fn throw_away(&mut self) {
        if self.kept_bytes <= KEPT {
            return;
        }
        let mut unused: Vec<(u64, (usize, TileId))> = self.kept.iter().filter(|(_, kept)| kept.used < self.list).map(|(&key, kept)| (kept.used, key)).collect();
        unused.sort_by_key(|unused| unused.0);
        for (_, key) in unused {
            // a tenth more than needed: not at each list
            if self.kept_bytes <= KEPT / 10 * 9 {
                return;
            }
            if let Some(kept) = self.kept.remove(&key) {
                self.kept_bytes -= kept.file.len();
            }
        }
    }

    fn files_of(&self, part: Part) -> Option<(u64, Vec<&Kept>)> {
        let files: Vec<&Kept> = part.tiles().map(|tile| self.kept.get(&(self.look, tile))).collect::<Option<_>>()?;
        let mut hasher = DefaultHasher::new();
        files.iter().for_each(|kept| kept.version.hash(&mut hasher));
        Some((hasher.finish(), files))
    }

    /// What it shows there, if it is on this computer.
    pub fn colour_at(&self, view: &MapView, scale: u32, spot: Spot) -> Option<[u8; 3]> {
        let (part, place) = Part::at(view, scale, spot)?;
        let tiles: Vec<TileId> = part.tiles().collect();
        let per_side = tiles.len().isqrt();
        let [column, row] = place.map(|axis| (axis * per_side as f64) as usize);
        let file = &self.kept.get(&(self.look, tiles[row * per_side + column]))?.file;
        let tile = read_tile(file, TILE * scale)?;
        let [x, y] = place.map(|axis| ((axis * per_side as f64).fract() * tile.width() as f64) as u32);
        Some(tile.get_pixel(x, y).0)
    }
}

/// What `Pictures` draws from, for one frame.
pub struct Shown<'a> {
    pub map: &'a mut AfarMap,
    pub remote: &'a Remote,
    pub look: MapLook,
}

impl Source for Shown<'_> {
    fn want(&mut self, ctx: &Context, view: &MapView, scale: u32) {
        self.map.show(self.remote, self.look.clone(), scale);
        if let Some(rest) = self.map.say(self.remote, wanted_tiles(view, scale)) {
            ctx.request_repaint_after(rest);
        }
    }

    fn missing(&mut self, view: &MapView) -> usize {
        let scale = self.map.looks[self.map.look].1;
        let is_there = |tile: &TileId| self.map.kept.get(&(self.map.look, *tile)).is_some_and(|kept| kept.is_current);
        visible_tiles(view, scale).iter().filter(|tile| !is_there(tile)).count()
    }

    fn number(&mut self, part: Part) -> Option<u64> {
        self.map.files_of(part).map(|(number, _)| number)
    }

    fn pixels(&mut self, part: Part) -> Option<ColorImage> {
        let (number, files) = self.map.files_of(part)?;
        let files: Vec<Arc<Vec<u8>>> = files.into_iter().map(|kept| kept.file.clone()).collect();
        if self.map.ready.get(&part).is_some_and(|ready| ready.0 == number) {
            return self.map.ready.remove(&part).map(|ready| ready.1);
        }
        if self.map.unpacking.insert((part, number)) {
            let _ = self.map.to_unpack.send(ToUnpack { part, number, files });
        }
        None
    }
}

/// None: these are not pictures of tiles.
fn unpack(part: Part, files: &[Arc<Vec<u8>>]) -> Option<ColorImage> {
    let (side, per_side) = ((TILE * part.scale()) as usize, files.len().isqrt());
    let mut whole = ColorImage::filled([side * per_side; 2], Color32::BLACK);
    for (rank, file) in files.iter().enumerate() {
        let tile = read_tile(file, side as u32)?;
        let (left, top) = (rank % per_side * side, rank / per_side * side);
        for (y, row) in tile.as_raw().chunks_exact(side * 3).enumerate() {
            let start = (top + y) * side * per_side + left;
            for (pixel, rgb) in whole.pixels[start..start + side].iter_mut().zip(row.as_chunks::<3>().0) {
                *pixel = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            }
        }
    }
    Some(whole)
}

/// None: it is not the picture of a tile of this side. It comes from somebody else's computer.
fn read_tile(file: &[u8], side: u32) -> Option<image::RgbImage> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(file), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(side), Some(side));
    reader.limits(limits);
    let tile = reader.decode().ok()?.into_rgb8();
    (tile.dimensions() == (side, side)).then_some(tile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_tiles_are_shown() {
        let file = |side: u32, level: u8| {
            let mut file = Vec::new();
            image::RgbImage::from_pixel(side, side, image::Rgb([level, 2, 3])).write_to(&mut std::io::Cursor::new(&mut file), image::ImageFormat::Png).unwrap();
            Arc::new(file)
        };
        let view = MapView { center: [0.5; 2], zoom: 14.0, rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)) };
        let (part, _) = Part::at(&view, 1, [0.5; 2]).unwrap();
        let whole = unpack(part, &[file(256, 10), file(256, 20), file(256, 30), file(256, 40)]).unwrap();
        let corners = [0, 511, 511 * 512, 512 * 512 - 1].map(|at| whole.pixels[at]);
        assert_eq!((whole.size, corners), ([512; 2], [10, 20, 30, 40].map(|level| Color32::from_rgb(level, 2, 3))));
        for wrong in [file(512, 1), file(255, 1), Arc::new(b"<html>".to_vec())] {
            assert!(unpack(part, &[file(256, 1), wrong, file(256, 1), file(256, 1)]).is_none());
        }
    }
}
