//! Scale Helper: the real map beside the world, at the same scale. Each side is moved on its own.

use crate::action::Action;
use crate::app::App;
use crate::command::cache_folder;
use crate::compare::xyz::Layer;
use crate::map_ui;
use crate::navigation::Navigation;
use crate::tool::Tool;
use crate::view::{spot_of, zoom_after_steps, MapView, LAST_ZOOM};
use egui::{vec2, CursorIcon, FontId, Id, Key, PointerButton, Pos2, Rect, Sense, Stroke, Ui};
use i18n::tr;
use ui::theme;

const ADDRESS: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
const LAST_ZOOM_OF_ADDRESS: u8 = 19;
/// Where the real map is at first: Paris.
const START: (f64, f64) = (48.8566, 2.3522);

pub const TOOL: Tool = Tool {
    on_map: |app, ui, _, view| {
        if app.mode == Action::ModeScale {
            app.real_map(ui, view);
        }
    },
    frame: |app, _| {
        if app.mode != Action::ModeScale || app.world.is_none() {
            app.tools.scale_helper.layer = None;
        }
    },
    is_busy: |app| app.tools.scale_helper.layer.as_ref().is_some_and(Layer::is_busy),
    ..Tool::NONE
};

pub struct State {
    /// What the real map shows.
    real: MapView,
    layer: Option<Layer>,
}

impl Default for State {
    fn default() -> State {
        State { real: MapView { center: spot_of(START.0, START.1), ..MapView::whole_world(Rect::ZERO) }, layer: None }
    }
}

/// Gives the real map the scale of the world, or the reverse where the real map can zoom no further. The spot of the real map under
/// `anchor` stays there, and the world keeps its centre.
fn share_scale(world: &mut MapView, real: &mut MapView, anchor: Pos2) {
    // zooming around another spot than the centre moves it north or south, where the scale is another one
    for _ in 0..4 {
        real.zoom_to(real.zoom_at_scale_of(world), anchor);
    }
    if real.zoom == 0.0 || real.zoom == LAST_ZOOM {
        world.zoom_to(world.zoom_at_scale_of(real), world.rect.center());
    }
}

impl App {
    /// The part of the centre of the window where the world goes; the real map takes the rest.
    pub fn leave_room_for_real_map(&mut self, centre: Rect) -> Rect {
        if self.mode != Action::ModeScale || self.world.is_none() {
            return centre;
        }
        let middle = centre.center().x.round();
        self.tools.scale_helper.real.rect = centre.with_min_x(middle);
        centre.with_max_x(middle)
    }

    fn real_map(&mut self, ui: &mut Ui, view: &MapView) {
        let ctx = ui.ctx().clone();
        let State { real, layer } = &mut self.tools.scale_helper;
        // the mode has just started: the centre is only shared from the next frame
        if real.rect.left() != view.rect.right() {
            return ctx.request_repaint();
        }
        let response = ui.interact(real.rect, Id::new("real_map"), Sense::click_and_drag());
        if [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle].into_iter().any(|button| response.dragged_by(button)) {
            // egui waits a few points to tell a drag from a click: they count too
            real.pan(if response.drag_started() { response.total_drag_delta().unwrap_or_default() } else { response.drag_delta() });
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        }
        let mut world = *view;
        let pointer = response.hover_pos();
        if pointer.is_some() {
            let navigation = Navigation::read(ui);
            real.pan(navigation.scroll);
            let zoom = navigation.zoom_after(world.zoom);
            let zoom = if response.double_clicked_by(PointerButton::Primary) { zoom_after_steps(zoom, 2) } else { zoom };
            world.zoom_to(zoom, world.rect.center());
        }
        share_scale(&mut world, real, pointer.unwrap_or(real.rect.center()));

        let layer = layer.get_or_insert_with(|| {
            self.status = Some((tr!("Drag each side on its own. Esc to leave.").into(), false));
            let folder = cache_folder().map(|folder| folder.join("openstreetmap"));
            let mut layer = Layer::new(ADDRESS.into(), folder, &ctx);
            layer.last_zoom = LAST_ZOOM_OF_ADDRESS;
            layer
        });
        let painter = ui.painter_at(real.rect);
        painter.rect_filled(real.rect, 0.0, theme::MAP_BG);
        layer.draw(&ctx, &painter, real);
        map_ui::scale_bar(&painter, real);
        map_ui::credit(&painter, real.rect, tr!("© OpenStreetMap contributors"));
        if let Some(failure) = &layer.failure {
            let text = painter.layout(failure.clone(), FontId::proportional(12.0), theme::ERROR, real.rect.width() - 40.0);
            let place = Rect::from_min_size(real.rect.min + vec2(12.0, 12.0), text.size() + vec2(16.0, 10.0));
            map_ui::overlay_box(&painter, place);
            painter.galley(place.min + vec2(8.0, 5.0), text, theme::ERROR);
        }
        painter.vline(real.rect.left() + 1.0, real.rect.y_range(), Stroke::new(2.0_f32, theme::STATUS));

        if let Some(shown) = self.world.as_mut().and_then(|world| world.view.as_mut()) {
            *shown = world;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) && ctx.memory(|memory| memory.focused().is_none()) && !egui::Popup::is_any_open(&ctx) {
            self.mode = Action::ModeInspect;
            self.status = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(lat: f64, zoom: f64) -> MapView {
        MapView { center: spot_of(lat, 3.0), zoom, rect: Rect::from_min_size(Pos2::ZERO, vec2(600.0, 800.0)) }
    }

    #[test]
    fn both_sides_have_the_same_scale() {
        // also where one of them can zoom no further
        for (world_lat, real_lat, zoom) in [(0.0, 43.61, 14.0), (0.0, 65.0, 6.5), (-51.0, 60.0, 17.0), (0.0, 65.0, 0.0), (65.0, 0.0, 22.0)] {
            let (mut world, mut real) = (view(world_lat, zoom), view(real_lat, 3.0));
            let center = real.rect.center();
            share_scale(&mut world, &mut real, center);
            let ratio = world.metres_per_point() / real.metres_per_point();
            assert!((ratio - 1.0).abs() < 1e-6, "{world_lat} {real_lat} {zoom}: {ratio}");
        }
        let (mut world, mut real) = (view(0.0, 14.0), view(43.61, 3.0));
        let center = real.rect.center();
        share_scale(&mut world, &mut real, center);
        assert!(world.zoom == 14.0 && (real.zoom - 13.534).abs() < 0.001, "{} {}", world.zoom, real.zoom);
    }

    #[test]
    fn moving_a_side_leaves_the_other_where_it_is() {
        let (mut world, mut real) = (view(0.0, 5.0), view(43.61, 5.0));
        let center = real.rect.center();
        share_scale(&mut world, &mut real, center);
        let (world_before, real_before) = (world, real);
        real.pan(vec2(120.0, 300.0));
        share_scale(&mut world, &mut real, center);
        assert_eq!(world, world_before);
        assert_ne!(real.center, real_before.center);

        let real_before = real;
        world.pan(vec2(-80.0, 250.0));
        share_scale(&mut world, &mut real, center);
        let moved = (0..2).map(|axis| (real.center[axis] - real_before.center[axis]).abs()).fold(0.0, f64::max);
        assert!(moved < 1e-12, "{moved}");
    }

    #[test]
    fn zooming_keeps_the_spot_under_the_pointer() {
        let (mut world, mut real) = (view(0.0, 5.0), view(43.61, 5.0));
        let (center, pointer) = (real.rect.center(), Pos2::new(90.0, 60.0));
        share_scale(&mut world, &mut real, center);
        let spot = real.to_spot(pointer);
        world.zoom_to(6.0, world.rect.center());
        share_scale(&mut world, &mut real, pointer);
        let after = real.to_spot(pointer);
        assert!((0..2).all(|axis| (spot[axis] - after[axis]).abs() < 1e-9));
        assert!(world.zoom == 6.0 && (world.metres_per_point() / real.metres_per_point() - 1.0).abs() < 1e-3);
    }
}
