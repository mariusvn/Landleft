//! Draws a list on the processor, with `vello_cpu`.

use crate::list::{DrawingList, Op, Rgba};
use crate::style::Caps;
use crate::Image;
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Cap, Join, Rect, Stroke};
use vello_cpu::peniko::Fill;
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

/// Keeps its memory from one picture to the next.
pub struct Canvas {
    context: RenderContext,
    /// Width, height and helpers it was made for.
    made_for: (u16, u16, u16),
}

impl Canvas {
    fn new(made_for: (u16, u16, u16)) -> Canvas {
        let settings = RenderSettings { num_threads: made_for.2, ..Default::default() };
        Canvas { context: RenderContext::new_with(made_for.0, made_for.1, settings), made_for }
    }
}

/// `cores`: 1 for the calling thread alone. The picture is the same whatever their number.
pub fn draw(list: &DrawingList, cores: usize, canvas: &mut Option<Canvas>) -> Image {
    let side = |pixels: u32| u16::try_from(pixels).expect("a picture of at most 65,535 pixels on a side");
    let (width, height) = (side(list.width), side(list.height));
    let made_for = (width, height, cores.clamp(1, 64) as u16 - 1);
    if canvas.as_ref().is_none_or(|canvas| canvas.made_for != made_for) {
        *canvas = Some(Canvas::new(made_for));
    }
    let context = &mut canvas.as_mut().expect("just made").context;
    context.reset();
    let colour = |[r, g, b, a]: Rgba| AlphaColor::<Srgb>::from_rgba8(r, g, b, a);
    let [r, g, b] = list.background;
    context.set_paint(colour([r, g, b, 255]));
    context.fill_rect(&Rect::new(0.0, 0.0, width as f64, height as f64));
    for op in &list.ops {
        match op {
            Op::Fill { path, colour: paint, even_odd } => {
                context.set_fill_rule(if *even_odd { Fill::EvenOdd } else { Fill::NonZero });
                context.set_paint(colour(*paint));
                context.fill_path(path);
            }
            Op::Line { path, colour: paint, stroke } => {
                let caps = match stroke.caps {
                    Caps::Round => Cap::Round,
                    Caps::Flat => Cap::Butt,
                    Caps::Square => Cap::Square,
                };
                let mut line = Stroke::new(stroke.width).with_caps(caps).with_join(Join::Round);
                if !stroke.dash.is_empty() {
                    line = line.with_dashes(stroke.phase, stroke.dash.iter().copied());
                }
                context.set_paint(colour(*paint));
                context.set_stroke(line);
                context.stroke_path(path);
            }
            Op::Clip(path) => {
                context.set_fill_rule(Fill::EvenOdd);
                context.push_clip_path(path);
            }
            Op::Unclip => context.pop_clip(),
        }
    }
    context.flush();
    let mut pixels = Pixmap::new(width, height);
    context.render(&mut pixels, &mut Resources::new());
    Image { width: list.width, height: list.height, rgba: pixels.data_as_u8_slice().to_vec() }
}
