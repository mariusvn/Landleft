//! The pictures of a world on the graphics card, cut in small parts: only those that show are sent, a few per frame, and the
//! maximum size of a texture does not matter.

use crate::view::{MapView, Spot};
use egui::{Color32, ColorImage, TextureHandle, TextureId, TextureOptions};
use map::{Block, Image, Picture, BLOCK_TILES, TILE};
use std::collections::HashMap;

/// Side of a part, in pixels: 1 MB each.
const SIDE: u32 = 512;
/// 256 MB. More only when a screen shows more.
const KEPT: usize = 256;
/// Sent to the card in one frame: about 8 MB.
pub const SENT_PER_FRAME: usize = 8;
/// What is this near the window, in points, is prepared too: moving the map shows it at once.
const MARGIN: f32 = 400.0;
/// This many levels above the one that shows, the surroundings are always ready: what the map shows when it moves fast.
const LEVELS_UNDER: u8 = 2;

/// One square of the world, at a level, for a density of the screen.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Part {
    level: u8,
    scale: u32,
    x: u32,
    y: u32,
}

impl Part {
    /// How many cut the side of the world.
    fn per_side(level: u8, scale: u32) -> u32 {
        ((TILE * scale / 256) << level).div_ceil(SIDE / 256)
    }

    /// How many cut the side of a block.
    fn per_block(self) -> u32 {
        BLOCK_TILES * TILE * self.scale / SIDE
    }

    pub fn block(self) -> Block {
        Block { zoom: self.level, x: self.x / self.per_block(), y: self.y / self.per_block() }
    }

    pub fn corners(self) -> [Spot; 2] {
        let edge = |i: u32| i as f64 / Part::per_side(self.level, self.scale) as f64;
        [[edge(self.x), edge(self.y)], [edge(self.x + 1), edge(self.y + 1)]]
    }

    fn cut_from(self, image: &Image) -> ColorImage {
        // the world is smaller than a part at zoom 0
        let side = SIDE.min(image.width) as usize;
        let (left, top) = ((self.x % self.per_block()) as usize * side, (self.y % self.per_block()) as usize * side);
        let mut pixels = Vec::with_capacity(side * side);
        for y in top..top + side {
            let start = (y * image.width as usize + left) * 4;
            // opaque
            pixels.extend(image.rgba[start..start + side * 4].as_chunks::<4>().0.iter().map(|&[r, g, b, _]| Color32::from_rgb(r, g, b)));
        }
        ColorImage::new([side, side], pixels)
    }
}

fn parts(view: &MapView, level: u8, scale: u32, margin: f32) -> impl Iterator<Item = Part> {
    view.squares(Part::per_side(level, scale), margin).into_iter().map(move |[x, y]| Part { level, scale, x, y })
}

fn blocks(view: &MapView, level: u8, margin: f32) -> Vec<Block> {
    view.squares((1u32 << level).div_ceil(BLOCK_TILES), margin).into_iter().map(|[x, y]| Block { zoom: level, x, y }).collect()
}

/// Those the window shows.
pub fn visible_blocks(view: &MapView) -> Vec<Block> {
    blocks(view, view.level(), 0.0)
}

/// Those to draw, the most urgent first.
pub fn wanted_blocks(view: &MapView) -> Vec<Block> {
    let mut wanted = visible_blocks(view);
    for block in blocks(view, view.level().saturating_sub(LEVELS_UNDER), MARGIN).into_iter().chain(blocks(view, view.level(), MARGIN)) {
        if !wanted.contains(&block) {
            wanted.push(block);
        }
    }
    wanted
}

struct Held {
    texture: TextureHandle,
    /// Of the picture it was cut from.
    number: u64,
    last_shown: u64,
}

#[derive(Default)]
pub struct Textures {
    held: HashMap<Part, Held>,
    frame: u64,
}

impl Textures {
    /// What the card lacks, or has from an older picture, the most urgent first. `number_of`: of the last picture of a block.
    pub fn to_send(&self, view: &MapView, scale: u32, mut number_of: impl FnMut(Block) -> Option<u64>) -> Vec<Part> {
        let level = view.level();
        let visible: Vec<Part> = parts(view, level, scale, 0.0).collect();
        let mut wanted: Vec<Part> = parts(view, level.saturating_sub(LEVELS_UNDER), scale, MARGIN).chain(visible.iter().copied()).collect();
        let mut is_known = |part: &Part| self.held.contains_key(part) || number_of(part.block()).is_some();
        // the nearest level above that has something for what is not drawn yet
        if !visible.iter().all(&mut is_known) {
            for above in (0..level).rev() {
                let above: Vec<Part> = parts(view, above, scale, 0.0).collect();
                wanted.extend(&above);
                if above.iter().all(&mut is_known) {
                    break;
                }
            }
        }
        wanted.extend(parts(view, level, scale, MARGIN));
        let mut lacking = Vec::new();
        for part in wanted {
            let number = number_of(part.block());
            if number.is_some() && number != self.held.get(&part).map(|held| held.number) && !lacking.contains(&part) {
                lacking.push(part);
            }
        }
        lacking
    }

    pub fn send(&mut self, ctx: &egui::Context, part: Part, picture: &Picture) {
        let texture = ctx.load_texture("map", part.cut_from(&picture.image), TextureOptions::LINEAR);
        self.held.insert(part, Held { texture, number: picture.number, last_shown: self.frame });
    }

    /// What to draw, in this order. While something is missing, what other levels know of the same places is under it.
    pub fn to_show(&self, view: &MapView, scale: u32) -> Vec<Part> {
        let level = view.level();
        let mut right: Vec<Part> = parts(view, level, scale, 0.0).collect();
        let needed = right.len();
        right.retain(|part| self.held.contains_key(part));
        if right.len() == needed {
            return right;
        }
        let window = [view.to_spot(view.rect.min), view.to_spot(view.rect.max)];
        let is_visible = |part: &Part| {
            let [min, max] = part.corners();
            (0..2).all(|axis| min[axis] < window[1][axis] && max[axis] > window[0][axis])
        };
        let mut shown: Vec<Part> = self.held.keys().copied().filter(|part| (part.level, part.scale) != (level, scale) && is_visible(part)).collect();
        // the nearest level on top; of two as near, the finer one
        shown.sort_by_key(|part| (std::cmp::Reverse(part.level.abs_diff(level)), part.level, part.scale, part.y, part.x));
        shown.extend(right);
        shown
    }

    pub fn show(&mut self, part: Part) -> Option<TextureId> {
        let held = self.held.get_mut(&part)?;
        held.last_shown = self.frame;
        Some(held.texture.id())
    }

    /// Gives back the memory of what was not shown for the longest time.
    pub fn end_frame(&mut self) {
        if self.held.len() > KEPT {
            let mut unused: Vec<(u64, Part)> = self.held.iter().filter(|held| held.1.last_shown < self.frame).map(|(&part, held)| (held.last_shown, part)).collect();
            unused.sort_by_key(|part| part.0);
            for (_, part) in unused.into_iter().take(self.held.len() - KEPT) {
                self.held.remove(&part);
            }
        }
        self.frame += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};
    use std::sync::Arc;

    fn view(zoom: f64) -> MapView {
        MapView { center: crate::view::spot_of(43.41, 3.7), zoom, rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(1224.0, 846.0)) }
    }

    fn picture(side: u32, number: u64) -> Picture {
        Picture { image: Arc::new(Image { width: side, height: side, rgba: vec![255; (side * side * 4) as usize] }), number, is_current: true }
    }

    fn send_all(textures: &mut Textures, view: &MapView, picture: &Picture, level: u8) {
        for part in textures.to_send(view, 1, |block| (block.zoom == level).then_some(picture.number)) {
            textures.send(&egui::Context::default(), part, picture);
        }
    }

    #[test]
    fn parts_are_cut_from_their_block() {
        for (level, scale, per_side) in [(0, 1, 1), (0, 2, 1), (1, 1, 1), (2, 1, 2), (3, 1, 4), (3, 2, 8), (20, 2, 1 << 20)] {
            assert_eq!(Part::per_side(level, scale), per_side, "{level} {scale}");
        }
        // as many pixels as in the picture, wherever the block is
        let part = Part { level: 14, scale: 2, x: 8 * 1045 + 7, y: 8 * 747 + 1 };
        assert_eq!(part.block(), Block { zoom: 14, x: 1045, y: 747 });
        let mut image = Image { width: 4096, height: 4096, rgba: vec![0; 4096 * 4096 * 4] };
        image.rgba[(512 * 4096 + 7 * 512) * 4 + 1] = 200;
        let cut = part.cut_from(&image);
        assert_eq!((cut.size, cut.pixels[0], cut.pixels[1]), ([512, 512], Color32::from_rgb(0, 200, 0), Color32::BLACK));
        let world = Part { level: 0, scale: 1, x: 0, y: 0 };
        assert_eq!((world.cut_from(&Image { width: 256, height: 256, rgba: vec![9; 256 * 256 * 4] }).size, world.corners()), ([256, 256], [[0.0; 2], [1.0; 2]]));
    }

    #[test]
    fn what_shows_is_wanted_first() {
        for zoom in [0.0, 2.0, 13.4, 22.0] {
            let view = view(zoom);
            let (visible, wanted) = (visible_blocks(&view), wanted_blocks(&view));
            assert_eq!(wanted[..visible.len()], visible);
            assert!(wanted.len() < 20 && wanted.iter().any(|block| block.zoom == view.level().saturating_sub(2)), "{wanted:?}");
        }
    }

    #[test]
    fn something_shows_until_the_right_pictures_come() {
        let mut textures = Textures::default();
        let (near, far) = (view(15.0), view(14.0));
        send_all(&mut textures, &far, &picture(2048, 1), 14);
        assert!(textures.to_show(&far, 1).iter().all(|part| part.level == 14) && textures.to_send(&far, 1, |_| Some(1)).iter().all(|part| part.level != 14));
        // one level closer: what was there is enlarged, then goes under what comes
        let covers = |textures: &Textures, view: &MapView, level: u8| {
            let shown: f32 = textures.to_show(view, 1).iter().filter(|part| part.level == level).map(|part| view.place(part.corners(), 1.0).intersect(view.rect).area()).sum();
            (shown - view.rect.area()).abs() < 10.0
        };
        assert!(covers(&textures, &near, 14));
        let first = textures.to_send(&near, 1, |block| (block.zoom == 15).then_some(2))[0];
        textures.send(&egui::Context::default(), first, &picture(2048, 2));
        assert!(covers(&textures, &near, 14) && textures.to_show(&near, 1).last() == Some(&first));
        send_all(&mut textures, &near, &picture(2048, 2), 15);
        assert!(covers(&textures, &near, 15) && textures.to_show(&near, 1).iter().all(|part| part.level == 15));
        // a new picture of the same block replaces the old one, which stays until then
        assert!(textures.to_send(&near, 1, |block| (block.zoom == 15).then_some(3)).contains(&first) && covers(&textures, &near, 15));
        // nothing on the card, but a picture three levels above
        let sent = Textures::default().to_send(&near, 1, |block| (block.zoom == 12).then_some(1));
        assert!(!sent.is_empty() && sent.iter().all(|part| part.level == 12));
        assert!(Textures::default().to_show(&near, 1).is_empty());
    }

    #[test]
    fn the_card_is_not_filled() {
        let mut textures = Textures::default();
        let (ctx, picture) = (egui::Context::default(), picture(2048, 1));
        let shown = Part { level: 12, scale: 1, x: 0, y: 0 };
        textures.send(&ctx, shown, &picture);
        for x in 1..=KEPT as u32 + 20 {
            textures.send(&ctx, Part { x, ..shown }, &picture);
            assert!(textures.show(shown).is_some());
            textures.end_frame();
        }
        assert_eq!(textures.held.len(), KEPT);
        assert!(textures.show(shown).is_some() && textures.show(Part { x: 1, ..shown }).is_none() && textures.show(Part { x: KEPT as u32 + 20, ..shown }).is_some());
    }
}
