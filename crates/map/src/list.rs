//! What to draw, whatever draws it: a flat list of fills, lines and clips. The processor's backend is in `cpu`; one for the
//! graphics card would read the same list.

use crate::style::Caps;
use kurbo::BezPath;
use std::sync::Arc;

/// Red, green, blue, opacity.
pub type Rgba = [u8; 4];

#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub width: f64,
    /// Drawn, not drawn, drawn…; empty: solid.
    pub dash: Vec<f64>,
    /// Where the path starts in the dashes.
    pub phase: f64,
    pub caps: Caps,
}

impl Stroke {
    pub fn solid(width: f64) -> Stroke {
        Stroke { width, dash: Vec::new(), phase: 0.0, caps: Caps::Round }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Op {
    /// `even_odd`: what an even number of rings covers is a hole; if not, overlapping rings add up.
    Fill { path: Arc<BezPath>, colour: Rgba, even_odd: bool },
    /// Its corners are round.
    Line { path: Arc<BezPath>, colour: Rgba, stroke: Stroke },
    /// What follows, until `Unclip`, only shows inside this area (even-odd). Clips can be nested.
    Clip(Arc<BezPath>),
    Unclip,
}

#[derive(Clone, PartialEq, Debug)]
pub struct DrawingList {
    /// In pixels of the image.
    pub width: u32,
    pub height: u32,
    /// Opaque.
    pub background: [u8; 3],
    pub ops: Vec<Op>,
}
