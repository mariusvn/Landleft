//! Which part of the world a picture shows.

use crate::style::{Style, LAST_ZOOM};
use kurbo::Point;
use store::{units_per_pixel, Frame, Place};

/// Side of a tile, in pixels.
pub const TILE: u32 = 256;
/// Tiles are drawn together by blocks of this side: a name is whole in its block.
pub const BLOCK_TILES: u32 = 8;

/// A rectangle of the world at a zoom. Its place and size are in pixels of the whole map at this zoom, whose side is
/// 256 × 2^zoom. A picture has at most 65,535 pixels on a side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct View {
    pub zoom: u8,
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    /// Pixels of the picture for one of the map: 2 for `@2x` tiles, whose lines and names are as large on a finer screen.
    pub scale: u32,
}

/// A square of 8 × 8 tiles; the whole map below zoom 3.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Block {
    pub zoom: u8,
    /// Column and row, counted in blocks.
    pub x: u32,
    pub y: u32,
}

impl Block {
    /// The block a tile is in, and its rank there: the one of its file in `Image::tiles_png`.
    pub fn of_tile(zoom: u8, x: u32, y: u32) -> (Block, usize) {
        let block = Block { zoom, x: x / BLOCK_TILES, y: y / BLOCK_TILES };
        (block, ((y % BLOCK_TILES) * block.tiles() + x % BLOCK_TILES) as usize)
    }

    /// Tiles on a side.
    pub fn tiles(self) -> u32 {
        BLOCK_TILES.min(1 << self.zoom)
    }

    pub fn view(self, scale: u32) -> View {
        let side = self.tiles() * TILE;
        View { zoom: self.zoom, left: self.x * side, top: self.y * side, width: side, height: side, scale }
    }
}

/// The Earth's circumference, over the square's 2^32 units.
pub(crate) const METRES_PER_UNIT: f64 = 40_075_016.686 / 4_294_967_296.0;

/// Pixels per metre on the ground at the height of a place.
pub fn pixels_per_metre(zoom: u8, row: u32) -> f64 {
    let latitude = (std::f64::consts::PI * (1.0 - 2.0 * row as f64 / 4_294_967_296.0)).sinh().atan();
    1.0 / (units_per_pixel(zoom) * METRES_PER_UNIT * latitude.cos())
}

/// The blocks of a zoom, from the first to the last included, that a change in this frame may touch: at least those whose
/// `View::frame` meets it.
pub(crate) fn blocks_touched(frame: Frame, zoom: u8, style: &Style) -> (Block, Block) {
    let units = units_per_pixel(zoom);
    let side = Block { zoom, x: 0, y: 0 }.view(1).width;
    let pixels = |place: Place| place.map(|axis| (axis as f64 / units) as u32);
    let (min, max) = (pixels(frame.min), pixels(frame.max));
    // widths in metres grow towards the poles: the margin is that of the furthest block that can be touched, not of the frame
    let reach = side + MAX_MARGIN as u32 + 1;
    let top = min[1].saturating_sub(reach);
    let margin = View { zoom, left: 0, top, width: side, height: max[1] + reach - top, scale: 1 }.margin(style).ceil() as u32 + 1;
    let last = (1u32 << zoom).div_ceil(BLOCK_TILES) - 1;
    let block = |place: [u32; 2]| Block { zoom, x: (place[0] / side).min(last), y: (place[1] / side).min(last) };
    (block(min.map(|axis| axis.saturating_sub(margin))), block(max.map(|axis| axis + margin)))
}

/// A style that wants more is cut at the edges of blocks.
pub(crate) const MAX_MARGIN: f64 = 1024.0 + 6.0;

impl View {
    /// What to read from the world to draw this: the view, and around it what can show inside, such as half the width of a road.
    pub fn frame(&self, style: &Style) -> Frame {
        let (units, margin) = (units_per_pixel(self.zoom), self.margin(style));
        let place = |x: f64, y: f64| [(x * units) as u32, (y * units) as u32];
        Frame {
            min: place(self.left as f64 - margin, self.top as f64 - margin),
            max: place((self.left + self.width) as f64 + margin, (self.top + self.height) as f64 + margin),
        }
    }

    /// In pixels of the map: how far from its shape a rule can draw.
    pub(crate) fn margin(&self, style: &Style) -> f64 {
        // metres are the largest where the view is the furthest from the equator
        let row = |pixel: u32| ((pixel as f64 * units_per_pixel(self.zoom)) as u32).clamp(1 << 26, u32::MAX - (1 << 26));
        let metre = pixels_per_metre(self.zoom.min(LAST_ZOOM), row(self.top)).max(pixels_per_metre(self.zoom, row(self.top + self.height)));
        let at = |size: Option<&crate::style::Size>| size.map_or(0.0, |size| size.at(self.zoom, metre));
        let reach = |rule: &crate::style::Rule| {
            let outline = at(rule.outline.as_ref().map(|outline| &outline.width));
            let line = at(rule.line.as_ref().map(|line| &line.width)) / 2.0 + outline;
            let across = at(rule.ticks.as_ref().map(|ticks| &ticks.length)).max(at(rule.symbols.as_ref().map(|symbols| &symbols.size))).max(at(rule.arrows.as_ref().map(|arrows| &arrows.size)));
            line.max(across).max(at(rule.pattern.as_ref().map(|pattern| &pattern.size))) + at(rule.shadow.as_ref().map(|shadow| &shadow.offset))
        };
        // the edges added where an area is cut must stay out of sight, with what is drawn along them
        let shore = |rule: &crate::style::Rule| rule.shore.as_ref().map_or(0.0, |shore| shore.reach(self.zoom, metre));
        let rules = || style.rules().iter().filter(|rule| rule.zooms.contains(self.zoom) && !rule.hidden);
        rules().map(|rule| reach(rule).max(shore(rule))).fold(6.0, f64::max).min(MAX_MARGIN - 6.0) + 6.0
    }

    /// Where a place is in the picture. Exact, so that two views of the same place only differ by whole pixels.
    pub(crate) fn project(&self, place: Place) -> Point {
        let (units, scale) = (units_per_pixel(self.zoom), self.scale as f64);
        Point::new((place[0] as f64 / units - self.left as f64) * scale, (place[1] as f64 / units - self.top as f64) * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_find_their_block() {
        assert_eq!(Block::of_tile(0, 0, 0), (Block { zoom: 0, x: 0, y: 0 }, 0));
        assert_eq!(Block::of_tile(2, 3, 1), (Block { zoom: 2, x: 0, y: 0 }, 7));
        assert_eq!(Block::of_tile(16, 33473, 23928), (Block { zoom: 16, x: 4184, y: 2991 }, 1));
        assert_eq!(Block { zoom: 1, x: 0, y: 0 }.view(2), View { zoom: 1, left: 0, top: 0, width: 512, height: 512, scale: 2 });
    }

    #[test]
    fn what_a_change_touches_is_never_forgotten() {
        let styles = [Style::parse("rule r R\n  for line a=b\n  line #000, width 60m").0, Style::chart()];
        let mut seed = 1u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed
        };
        for round in 0..4000 {
            let zoom = (round % 21) as u8;
            // near the poles too, on any side of a block
            let (min, size) = ([random(), random()], [random(), random()].map(|size| size >> (random() % 32)));
            let frame = Frame { min, max: [min[0].saturating_add(size[0]), min[1].saturating_add(size[1])] };
            let style = &styles[round % 2];
            let (first, last) = blocks_touched(frame, zoom, style);
            assert!(first.x <= last.x && first.y <= last.y && last.x.max(last.y) < (1 << zoom.saturating_sub(3)));
            let touches = |x: u32, y: u32| {
                let read = Block { zoom, x, y }.view(1).frame(style);
                (0..2).all(|axis| read.min[axis] <= frame.max[axis] && read.max[axis] >= frame.min[axis])
            };
            // just outside of what it gives, nothing is touched
            assert!(first.x == 0 || !touches(first.x - 1, first.y) && !touches(first.x - 1, last.y));
            assert!(first.y == 0 || !touches(first.x, first.y - 1) && !touches(last.x, first.y - 1));
            let end = (1u32 << zoom).div_ceil(8);
            assert!(last.x + 1 == end || !touches(last.x + 1, first.y) && !touches(last.x + 1, last.y));
            assert!(last.y + 1 == end || !touches(first.x, last.y + 1) && !touches(last.x, last.y + 1));
        }
    }

    #[test]
    fn a_frame_holds_what_shows_on_the_edge() {
        let view = Block { zoom: 16, x: 4184, y: 2991 }.view(1);
        let frame = view.frame(&Style::parse("rule r R\n  for line a=b\n  line #000, width 100m").0);
        // 50 m on each side at 43.6° N, where 100 units are about 0.68 m
        let margin = (view.left * 256 - frame.min[0]) as f64;
        assert!((50.0 / 0.0068..50.0 / 0.0067 + 13.0 * 256.0).contains(&margin), "{margin}");
        // the edges of the world
        assert_eq!(Block { zoom: 0, x: 0, y: 0 }.view(1).frame(&Style::default()), Frame { min: [0, 0], max: [u32::MAX; 2] });
    }
}
