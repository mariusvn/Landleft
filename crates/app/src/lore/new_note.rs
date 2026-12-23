//! What a click on the map asks with New Note: a name and a type.

use super::{kind_rank, note_icon};
use crate::action::Action;
use crate::app::App;
use crate::view::{lat_lon, Spot};
use egui::{pos2, vec2, Context, Key, Sense, Stroke};
use i18n::tr;
use store::LORE_KINDS;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text};
use ui::theme;

pub struct Dialog {
    pub spot: Spot,
    name: String,
    /// In `LORE_KINDS`.
    kind: usize,
}

impl Dialog {
    pub fn at(spot: Spot) -> Dialog {
        Dialog { spot, name: String::new(), kind: kind_rank("town") }
    }

    pub fn kind(&self) -> &'static str {
        LORE_KINDS[self.kind].word
    }
}

impl App {
    pub(super) fn new_note_dialog(&mut self, ctx: &Context) {
        let Some(new) = &mut self.tools.lore.new_note else { return };
        // the arrows choose the type while the name is being typed
        let [down, up] = [Key::ArrowDown, Key::ArrowUp].map(|key| ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key)));
        new.kind = (new.kind + usize::from(down)).min(LORE_KINDS.len() - 1).saturating_sub(usize::from(up));
        let header = DialogHeader::new(tr!("New Note")).icon(icon!("pin"), dialog::ICON_BLUE);
        let ((is_made, is_cancelled), x_clicked) = dialog::modal(ctx, "new_note", 360.0, header, |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("new_note").num_columns(2).min_col_width(60.0).spacing([10.0, 8.0]).show(ui, |ui| {
                    dialog::label(ui, tr!("Name"));
                    let field = ui.add(egui::TextEdit::singleline(&mut new.name).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(7, 4)));
                    if ctx.memory(|memory| memory.focused().is_none()) {
                        field.request_focus();
                    }
                    ui.end_row();
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.add_space(4.0);
                        dialog::label(ui, tr!("Type"));
                    });
                    // a row of a grid goes to the right, and so would the lines of the list
                    ui.vertical(|ui| {
                        dialog::list_box(ui, |ui| {
                            for (at, kind) in LORE_KINDS.iter().enumerate() {
                                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                                let is_chosen = at == new.kind;
                                let (background, text, _) = super::row_colours(is_chosen, response.hovered());
                                ui.painter().rect_filled(rect, 0.0, background);
                                if at > 0 {
                                    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::BORDER));
                                }
                                icons::paint(ui, note_icon(kind.word), pos2(rect.left() + 15.0, rect.center().y), 14.0, if is_chosen { theme::SEL_ICON } else { theme::ICON });
                                fit_text(ui, pos2(rect.left() + 30.0, rect.center().y), i18n::translate(kind.name), body_font(), text, rect.width() - 38.0);
                                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, is_chosen, i18n::translate(kind.name)));
                                if response.clicked() {
                                    new.kind = at;
                                }
                            }
                        });
                    });
                    ui.end_row();
                });
            });
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                let can_be_made = !new.name.trim().is_empty();
                let is_made = dialog::button(ui, tr!("Create"), ButtonKind::Primary, can_be_made).clicked() || can_be_made && ui.input(|input| input.key_pressed(Key::Enter));
                (is_made, is_cancelled)
            })
        });
        if is_made {
            let (lat, lon) = lat_lon(new.spot);
            let (kind, name) = (new.kind(), std::mem::take(&mut new.name));
            self.add_lore_note(kind, name, (lat * store::DEGREE).round() as i32, (lon * store::DEGREE).round() as i32);
        }
        if is_made || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.lore.new_note = None;
            // one note at a time: the next click opens a note again
            self.mode = Action::ModeInspect;
        }
    }
}
