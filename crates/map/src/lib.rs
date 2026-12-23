//! Pictures of a world: shapes and a style go in, tiles come out. Only `tiles` reads the world; the rest is given its shapes.
//!
//! ```no_run
//! # fn shapes_of(frame: store::Frame) -> Vec<store::Shape> { vec![] }
//! let (style, errors) = map::Style::parse(&std::fs::read_to_string("my.style").unwrap());
//! let fonts = map::Fonts::usual();
//! let mut painter = map::Painter::new(&fonts, &map::Icons::default()); // one per thread, kept
//! let (block, rank) = map::Block::of_tile(16, 33473, 23928);
//! let view = block.view(1);
//! let shapes = shapes_of(view.frame(&style));
//! let image = painter.draw(&style, store::Base::Land, view, &shapes, 1);
//! let tile = &image.tiles_png(map::TILE * view.scale, map::Compression::Fast)[rank];
//! ```
//!
//! - `Style`: the rules, and their text (`format` describes it). `Style::rules_for` alone says which rules draw a shape: one per group
//!   at most.
//! - `Painter`: from shapes to a `DrawingList`, then to an `Image`. The same input gives the same bytes on the same computer,
//!   whatever the order of the shapes, and what crosses the edge of two blocks is the same in both.
//! - Under everything is the world's base, `Base::Land` or `Ocean`; then the areas `natural=land` and `natural=sea`, one per
//!   closed coast, the largest first.

mod archive;
mod cpu;
mod disk;
mod draw;
mod entries;
mod export;
pub mod format;
mod geometry;
mod icon;
mod image;
mod label;
mod list;
mod maplibre;
mod picture;
pub mod style;
mod text;
mod tiles;
mod vector;
mod view;

pub use archive::Container;
pub use draw::Painter;
pub use export::{TileEstimate, TileExport};
pub use format::{StyleError, StyleFile};
pub use icon::{icon_name, simplified, Icons, LARGEST_SVG, OWN as OWN_ICONS};
pub use image::{Compression, Image};
pub use picture::{length_text, round_length, zooms, MapPicture, MOST_PIXELS};
pub use maplibre::MapLibre;
pub use list::{DrawingList, Op, Rgba, Stroke};
pub use style::{Group, Rule, Style};
pub use text::Fonts;
pub use tiles::{built_in_styles, style_word, Asked, Engine, MapLook, Picture, Png, TileId, TileLimits, TileNews, Tiles, Usage, Viewer, WorldChange};
pub use vector::{packed, vector_layers, vector_tile, TileLayers};
pub use view::{pixels_per_metre, Block, View, BLOCK_TILES, TILE};
