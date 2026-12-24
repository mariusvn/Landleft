//! The map in the window: what the mouse does to it, its pictures, and what is drawn over them.

use crate::action::Action;
use crate::open_world::OpenWorld;
use crate::textures::{visible_blocks, wanted_blocks, Part, Textures, SENT_PER_FRAME};
use crate::view::{zoom_after_steps, MapView, Spot, LAST_ZOOM};
use egui::{pos2, vec2, Color32, ColorImage, Context, Event, FontId, MouseWheelUnit, Painter, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};
use i18n::tr;
use map::{Block, Picture, Tiles};
use std::collections::HashMap;
use ui::theme;

/// Points a touchpad scrolls for one level of zoom: rosm takes 50 for half a level.
const POINTS_PER_LEVEL: f64 = 100.0;
/// From this density, pictures are drawn twice as fine.
const FINE_SCREEN: f32 = 1.2;

/// Shows the world and gives what the mouse does there, and the spot under it. `zoom_box`: where a rectangle to zoom into
/// was started.
pub fn show(world: &mut OpenWorld, ui: &mut Ui, mode: Action, zoom_box: &mut Option<Pos2>) -> (Response, Option<Spot>) {
    let is_zoom_mode = mode == Action::ModeZoom;
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    world.follow_changes();
    // another program may write in this world: `Tiles` looks when the window is drawn
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    let view = world.view.get_or_insert_with(|| crate::open_world::first_view(rect, None, world.content.area));
    view.rect = rect;
    move_with_mouse(view, ui, &response, mode, zoom_box);
    let view = *view;
    let painter = ui.painter_at(rect);
    world.draw(&painter, &view);
    if let (Some(start), Some(end)) = (*zoom_box, response.interact_pointer_pos()) {
        painter.rect(Rect::from_two_pos(start, end), 0.0, theme::ACCENT.gamma_multiply(0.15), Stroke::new(1.0_f32, theme::ACCENT), StrokeKind::Middle);
    }
    corners(&painter, world, &view);
    if response.hovered() {
        let is_panning = [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle].into_iter().any(|button| response.dragged_by(button)) && zoom_box.is_none();
        ui.ctx().set_cursor_icon(if is_panning { egui::CursorIcon::Grabbing } else if is_zoom_mode { egui::CursorIcon::ZoomIn } else { egui::CursorIcon::Default });
    }
    let is_in_world = |spot: &Spot| spot.iter().all(|axis| (0.0..=1.0).contains(axis));
    let pointed = response.hover_pos().map(|at| view.to_spot(at)).filter(is_in_world);
    (response, pointed)
}

fn move_with_mouse(view: &mut MapView, ui: &Ui, response: &Response, mode: Action, zoom_box: &mut Option<Pos2>) {
    let is_zoom_mode = mode == Action::ModeZoom;
    // there the main button draws a rectangle
    let draws = matches!(mode, Action::ModeZoom | Action::ModeArea);
    let pans = |button| response.dragged_by(button) && !(draws && button == PointerButton::Primary);
    if [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle].into_iter().any(pans) {
        // egui waits a few points to tell a drag from a click: they count too
        view.pan(if response.drag_started() { response.total_drag_delta().unwrap_or_default() } else { response.drag_delta() });
    }
    // also over what tools put on the map
    if let Some(at) = ui.input(|input| input.pointer.hover_pos()).filter(|_| ui.rect_contains_pointer(response.rect)) {
        let zoom = zoom_after_wheel(ui, view.zoom);
        if zoom != view.zoom {
            view.zoom_to(zoom, at);
        }
    }
    let Some(at) = response.interact_pointer_pos() else {
        // the mode changed, or the window lost the mouse
        *zoom_box = None;
        return;
    };
    if is_zoom_mode {
        if response.clicked_by(PointerButton::Primary) {
            view.zoom_by_steps(2, at);
        } else if response.clicked_by(PointerButton::Secondary) {
            view.zoom_by_steps(-2, at);
        }
        if response.drag_started_by(PointerButton::Primary) {
            *zoom_box = ui.input(|input| input.pointer.press_origin());
        }
        if response.drag_stopped_by(PointerButton::Primary) && let Some(start) = zoom_box.take() {
            let area = Rect::from_two_pos(start, at);
            if area.width() > 4.0 && area.height() > 4.0 {
                view.fit([view.to_spot(area.min), view.to_spot(area.max)]);
            }
        }
    } else if mode != Action::ModeMeasure && response.double_clicked_by(PointerButton::Primary) {
        view.zoom_by_steps(2, at);
    }
}

/// What the wheel or the touchpad makes of a zoom during this frame.
pub fn zoom_after_wheel(ui: &Ui, zoom: f64) -> f64 {
    let after = |zoom: f64, event: &Event| match event {
        Event::MouseWheel { unit: MouseWheelUnit::Point, delta, .. } => zoom + delta.y as f64 / POINTS_PER_LEVEL,
        // 0 when it only scrolls sideways, whose `signum` is 1
        Event::MouseWheel { delta, .. } if delta.y != 0.0 => zoom_after_steps(zoom, delta.y.signum() as i32),
        Event::Zoom(factor) if *factor > 0.0 => zoom + (*factor as f64).log2(),
        _ => zoom,
    };
    ui.input(|input| input.events.iter().fold(zoom, |zoom, event| after(zoom, event).clamp(0.0, LAST_ZOOM)))
}

/// Pixels of the pictures for one of the map.
pub fn picture_scale(ctx: &egui::Context) -> u32 {
    if ctx.pixels_per_point() < FINE_SCREEN { 1 } else { 2 }
}

/// What must be read over any map.
pub fn corners(painter: &Painter, world: &OpenWorld, view: &MapView) {
    scale_bar(painter, view);
    if !world.content.credit.is_empty() {
        credit(painter, view.rect, &world.content.credit);
    }
    if world.past.is_some() {
        painter.rect_stroke(view.rect, 0.0, Stroke::new(2.0_f32, theme::WARN), StrokeKind::Inside);
    }
}

/// Who gives the pictures of a map, for one frame.
pub trait Source {
    /// Called first: what shows, and from there what comes next.
    fn want(&mut self, ctx: &Context, view: &MapView, scale: u32);
    /// How many of its pictures show, and are missing or old.
    fn missing(&mut self, view: &MapView) -> usize;
    /// Another one each time the picture changes. None: there is none yet.
    fn number(&mut self, part: Part) -> Option<u64>;
    /// What `number` is about. None: it is on its way, and the window is woken up once it is there.
    fn pixels(&mut self, part: Part) -> Option<ColorImage>;
}

/// The last blocks asked of a `Tiles`, and their scale.
pub type Wanted = (Vec<Block>, u32);

/// The pictures drawn on this computer.
pub struct Near<'a> {
    tiles: &'a Tiles,
    wanted: &'a mut Wanted,
    /// Each block is asked about once per frame.
    known: HashMap<Block, Option<Picture>>,
}

impl<'a> Near<'a> {
    pub fn new(tiles: &'a Tiles, wanted: &'a mut Wanted) -> Near<'a> {
        Near { tiles, wanted, known: HashMap::new() }
    }

    fn picture(&mut self, block: Block) -> Option<&Picture> {
        let (tiles, scale) = (self.tiles, self.wanted.1);
        self.known.entry(block).or_insert_with(|| tiles.picture(block, scale)).as_ref()
    }
}

impl Source for Near<'_> {
    fn want(&mut self, _: &Context, view: &MapView, scale: u32) {
        let wanted = (wanted_blocks(view), scale);
        if wanted != *self.wanted {
            self.tiles.want(&wanted.0, scale);
            *self.wanted = wanted;
        }
    }

    fn missing(&mut self, view: &MapView) -> usize {
        visible_blocks(view).into_iter().filter(|&block| !self.picture(block).is_some_and(|picture| picture.is_current)).count()
    }

    fn number(&mut self, part: Part) -> Option<u64> {
        self.picture(part.block()).map(|picture| picture.number)
    }

    fn pixels(&mut self, part: Part) -> Option<ColorImage> {
        self.picture(part.block()).map(|picture| part.cut_from(&picture.image))
    }
}

/// The pictures of a map in the window, on their way from their `Source` to the graphics card.
#[derive(Default)]
pub struct Pictures {
    textures: Textures,
    /// Those that show and are missing or old.
    pub drawing: usize,
    /// Pictures are ready that the card does not have.
    is_sending: bool,
    has_shown: bool,
}

impl Pictures {
    /// False: everything that shows is there and up to date.
    pub fn is_busy(&self) -> bool {
        !self.has_shown || self.drawing > 0 || self.is_sending
    }

    /// Asks for what the view lacks, and draws what is there within the clip of the painter.
    pub fn draw(&mut self, source: &mut impl Source, painter: &Painter, view: &MapView, background: Color32) {
        let ctx = painter.ctx();
        let pixels_per_point = ctx.pixels_per_point();
        let scale = picture_scale(ctx);
        source.want(ctx, view, scale);
        self.drawing = source.missing(view);
        let to_send = self.textures.to_send(view, scale, |part| source.number(part));
        let mut sent = 0;
        for &part in &to_send {
            if sent == SENT_PER_FRAME {
                break;
            }
            if let (Some(number), Some(pixels)) = (source.number(part), source.pixels(part)) {
                self.textures.send(ctx, part, pixels, number);
                sent += 1;
            }
        }
        // the others may still be on their way
        self.is_sending = to_send.len() > sent;
        self.has_shown = true;
        if sent == SENT_PER_FRAME {
            ctx.request_repaint();
        }

        painter.rect_filled(view.rect, 0.0, theme::MAP_BG);
        painter.rect_filled(view.place([[0.0; 2], [1.0; 2]], pixels_per_point), 0.0, background);
        for part in self.textures.to_show(view, scale) {
            if let Some(texture) = self.textures.show(part) {
                painter.image(texture, view.place(part.corners(), pixels_per_point), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
        self.textures.end_frame();
        log::debug!("zoom {:.2}: {sent} parts sent, {} wait, {} pictures missing or old", view.zoom, to_send.len() - sent, self.drawing);
    }
}

/// The longest round length (1, 2 or 5 times a power of ten) that fits in 100 points: in metres, and in points.
fn round_length(metres_per_point: f64) -> (f64, f32) {
    let metres = map::round_length(metres_per_point * 100.0);
    (metres, (metres / metres_per_point) as f32)
}

/// A small box in a corner of the map.
pub fn overlay_box(painter: &Painter, rect: Rect) {
    painter.rect(rect, 3.0, theme::BAR, Stroke::new(1.0_f32, theme::GROUP_SEP), StrokeKind::Inside);
}

pub fn scale_bar(painter: &Painter, view: &MapView) {
    let (metres, width) = round_length(view.metres_per_point());
    let label = map::length_text(metres);
    let area = Rect::from_min_size(view.rect.left_bottom() + vec2(10.0, -41.0), vec2(width + 16.0, 31.0));
    overlay_box(painter, area);
    painter.text(area.left_top() + vec2(8.0, 4.0), egui::Align2::LEFT_TOP, label, FontId::proportional(11.0), theme::MENU_TEXT);
    let (left, right, top, bottom) = (area.left() + 8.5, area.left() + 8.5 + width, area.bottom() - 11.5, area.bottom() - 6.5);
    painter.add(Shape::line(vec![pos2(left, top), pos2(left, bottom), pos2(right, bottom), pos2(right, top)], Stroke::new(1.0_f32, theme::ICON)));
}

pub fn credit(painter: &Painter, map: Rect, text: &str) {
    let text = painter.layout(text.into(), FontId::proportional(11.0), theme::MENU_TEXT, map.width() / 2.0);
    let size = text.size() + vec2(18.0, 8.0);
    let area = Rect::from_min_size(map.right_bottom() - vec2(10.0, 10.0) - size, size);
    overlay_box(painter, area);
    painter.galley(area.min + vec2(9.0, 4.0), text, theme::MENU_TEXT);
}

/// "zoom 14", "zoom 14.5".
pub fn zoom_text(view: Option<&MapView>) -> String {
    let Some(view) = view else { return tr!("zoom —").into() };
    let zoom = (view.zoom.min(LAST_ZOOM) * 10.0).round() / 10.0;
    tr!("zoom {zoom}", zoom = i18n::format_decimal(zoom, usize::from(zoom.fract() != 0.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_bars_are_round() {
        for (metres_per_point, metres) in [(6.94, 500.0), (156_543.0, 10_000_000.0), (0.027, 2.0), (1.0, 100.0), (0.0099, 0.5)] {
            let (length, width) = round_length(metres_per_point);
            assert!((length - metres).abs() < 1e-9 && (30.0..=100.0).contains(&width), "{length} {width}");
        }
    }
}
