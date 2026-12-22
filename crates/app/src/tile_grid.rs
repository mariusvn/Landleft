//! An overlay: the edges of the tiles that others receive, with their addresses.

use crate::tool::Tool;
use crate::view::MapView;
use egui::{pos2, vec2, Align2, Color32, FontId, Stroke, Ui};

pub const TOOL: Tool = Tool {
    on_map: |app, ui, _, view| {
        if app.tools.tile_grid.is_shown {
            draw(ui, view);
        }
    },
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    pub is_shown: bool,
}

fn draw(ui: &Ui, view: &MapView) {
    let painter = ui.painter_at(view.rect);
    let zoom = view.level();
    let per_side = 1u32 << zoom;
    for [x, y] in view.squares(per_side, 0.0) {
        let edge = |i: u32| i as f64 / per_side as f64;
        let tile = view.place([[edge(x), edge(y)], [edge(x + 1), edge(y + 1)]], ui.ctx().pixels_per_point());
        let line = Stroke::new(1.0_f32, Color32::from_black_alpha(150));
        painter.hline(tile.x_range(), tile.top(), line);
        painter.vline(tile.left(), tile.y_range(), line);
        let text = painter.layout_no_wrap(format!("{zoom}/{x}/{y}"), FontId::monospace(11.0), Color32::WHITE);
        let place = Align2::LEFT_TOP.anchor_size(pos2(tile.left(), tile.top()), text.size() + vec2(8.0, 4.0));
        painter.rect_filled(place, 0.0, Color32::from_black_alpha(150));
        painter.galley(place.min + vec2(4.0, 2.0), text, Color32::WHITE);
    }
}
