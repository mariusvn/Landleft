//! The entry on the right of the window: what is known of a tag, and what it looks like.

use super::window::{section_title, usual_entry};
use super::{read_tag, tag_text, State};
use crate::styling::allowed;
use egui::{vec2, FontId, Response, Sense, TextEdit, Ui};
use i18n::{tr, translate, Language};
use store::{all_fields, is_known, known_tag, DictionaryEntry, Field, FieldKind, Geometry, Tag, LAST_ZOOM};
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::theme;

pub const LOOK_SIZE: egui::Vec2 = vec2(390.0, 156.0);

/// A line to type in. What is typed stays there while it has the focus, right or wrong.
fn line_edit(ui: &mut Ui, name: impl std::hash::Hash, current: &str, style: impl FnOnce(TextEdit) -> TextEdit) -> (Response, String) {
    let id = ui.id().with(name);
    let mut text = ui.data(|data| data.get_temp::<String>(id)).unwrap_or_else(|| current.to_string());
    let response = ui.add(style(TextEdit::singleline(&mut text).id(id)));
    let has_focus = response.has_focus();
    ui.data_mut(|data| {
        if has_focus {
            data.insert_temp(id, text.clone());
        } else {
            data.remove::<String>(id);
        }
    });
    (response, text)
}

fn mono(edit: TextEdit) -> TextEdit {
    edit.font(FontId::monospace(11.5)).desired_width(f32::INFINITY)
}

fn kind_name(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::Text => tr!("text"),
        FieldKind::Number => tr!("number"),
        FieldKind::Metres => tr!("metres"),
        FieldKind::YesNo => tr!("yes or no"),
        FieldKind::Choice(_) => tr!("one of these"),
    }
}

/// The rule that draws a tag, and what it looks like once that is drawn.
pub struct Look {
    pub rule: String,
    pub picture: Option<egui::TextureId>,
}

impl State {
    /// Returns the rule to open in the Rule panel, if that was asked. `refusal`: why nothing can be changed.
    pub(super) fn entry_form(&mut self, ui: &mut Ui, look: Option<Look>, refusal: Option<&str>) -> Option<String> {
        let Some(tag) = self.selected.clone() else {
            ui::panels::message(ui, tr!("Choose a tag to see its entry"));
            return None;
        };
        let own = self.entry(&tag).cloned();
        let before = own.clone().unwrap_or_else(|| usual_entry(&tag));
        let mut entry = before.clone();
        let mut rule_to_open = None;
        let mut is_removed = false;
        egui::ScrollArea::vertical().id_salt(&tag).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            allowed(ui, refusal, |ui| {
                dialog::body(ui, |ui| {
                    egui::Grid::new(("entry", &tag)).num_columns(2).spacing([24.0, 8.0]).min_col_width(76.0).show(ui, |ui| self.properties(ui, &tag, &before, &mut entry));
                });
                self.fields(ui, &mut entry);
            });
            let (title, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            section_title(ui, title, tr!("Look"), "", true);
            dialog::body(ui, |ui| {
                match look.as_ref().and_then(|look| look.picture) {
                    Some(picture) => ui.add(egui::Image::new((picture, LOOK_SIZE))),
                    // its place is kept while it is drawn: what is under it must not jump
                    None if look.is_some() => ui.allocate_exact_size(LOOK_SIZE, Sense::hover()).1,
                    None => dialog::hint(ui, tr!("The style has no rule for it")),
                };
                ui.horizontal(|ui| {
                    if dialog::button(ui, tr!("Open Its Rule"), ButtonKind::Plain, look.is_some()).clicked() {
                        rule_to_open = look.map(|look| look.rule);
                    }
                    if own.is_some() {
                        let label = if is_known(&tag.0, &tag.1) { tr!("Back to OpenStreetMap's") } else { tr!("Remove from the Dictionary") };
                        is_removed = dialog::button(ui, label, ButtonKind::Danger, refusal.is_none()).on_disabled_hover_text(refusal.unwrap_or_default()).clicked();
                    }
                });
            });
        });
        if is_removed {
            self.change(|entries| entries.retain(|entry| entry.tag != tag));
            self.selected = Some(tag).filter(|tag| known_tag(&tag.0, &tag.1).is_some());
        } else if entry != before {
            self.selected = Some(entry.tag.clone());
            self.change(|entries| {
                entries.retain(|entry| entry.tag != tag);
                entries.push(entry);
            });
        }
        rule_to_open
    }

    /// The lines of the grid. `before`: the entry as it is, and `entry` with what is typed in them.
    fn properties(&self, ui: &mut Ui, tag: &Tag, before: &DictionaryEntry, entry: &mut DictionaryEntry) {
        dialog::label(ui, tr!("Tag"));
        let is_taken = |text: &str| read_tag(text).is_none_or(|new| new != *tag && self.entry(&new).is_some());
        let (field, text) = line_edit(ui, "tag", &tag_text(tag), |edit| mono(edit).interactive(!is_known(&tag.0, &tag.1)));
        if field.has_focus() && is_taken(&text) {
            dialog::mark_invalid(ui, &field);
        } else if field.lost_focus() && !is_taken(&text) && let Some(new) = read_tag(&text) {
            entry.tag = new;
        }
        ui.end_row();
        for language in Language::ALL {
            dialog::label(ui, language.native_name());
            let code = language.code();
            let written = before.names.iter().find(|name| name.0 == code).map_or("", |name| name.1.as_str());
            let hint = known_tag(&tag.0, &tag.1).map_or("", |known| if language == i18n::language() { translate(known.name) } else if language == Language::English { known.name } else { "" });
            let (field, text) = line_edit(ui, code, written, |edit| edit.hint_text(hint).char_limit(store::MAX_TEXT).desired_width(f32::INFINITY));
            if field.changed() {
                entry.names.retain(|name| name.0 != code);
                entry.names.push((code.into(), text));
                entry.names.retain(|name| !name.1.trim().is_empty());
                entry.names.sort();
            }
            ui.end_row();
        }
        dialog::label(ui, tr!("Drawn on"));
        let mut chosen = entry.geometry as usize;
        if dialog::segmented(ui, &mut chosen, &[tr!("Point"), tr!("Line"), tr!("Area")]) {
            entry.geometry = [Geometry::Point, Geometry::Line, Geometry::Area][chosen];
        }
        ui.end_row();
        dialog::label(ui, tr!("Similar to"));
        let (field, text) = line_edit(ui, "similar", &before.similar_to.as_ref().map(tag_text).unwrap_or_default(), |edit| mono(edit).hint_text("highway=residential"));
        let similar_to = read_tag(&text).filter(|similar| similar != tag);
        if similar_to.is_none() && !text.trim().is_empty() {
            dialog::mark_invalid(ui, &field);
        } else if field.lost_focus() && similar_to != before.similar_to {
            if let Some(like) = &similar_to {
                entry.geometry = self.entry(like).map_or_else(|| usual_entry(like).geometry, |like| like.geometry);
            }
            entry.similar_to = similar_to;
        }
        ui.end_row();
        dialog::label(ui, tr!("First zoom"));
        let usual = store::first_zoom(std::slice::from_ref(before.similar_to.as_ref().unwrap_or(tag)), entry.geometry).map(|zoom| zoom.to_string()).unwrap_or_default();
        let (field, text) = line_edit(ui, "zoom", &before.first_zoom.map(|zoom| zoom.to_string()).unwrap_or_default(), |edit| edit.desired_width(40.0).hint_text(usual).horizontal_align(egui::Align::Max));
        let first_zoom: Option<u8> = text.trim().parse().ok().filter(|zoom| *zoom <= LAST_ZOOM);
        if first_zoom.is_none() && !text.trim().is_empty() {
            dialog::mark_invalid(ui, &field);
        } else if field.lost_focus() && first_zoom != before.first_zoom {
            entry.first_zoom = first_zoom;
        }
        ui.end_row();
        dialog::label(ui, tr!("Description"));
        ui.add(TextEdit::multiline(&mut entry.description).desired_rows(2).desired_width(f32::INFINITY));
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut entry.is_hidden, tr!("Hide it from editors"));
        ui.end_row();
    }

    /// What editors ask for: its own fields, then those of the similar tags.
    fn fields(&self, ui: &mut Ui, entry: &mut DictionaryEntry) {
        let (title, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        section_title(ui, title, tr!("Fields to fill in"), "", true);
        let button = egui::Rect::from_center_size(title.right_center() - vec2(14.0, 0.0), vec2(20.0, 20.0));
        if icons::button_at(ui, button, ui.id().with("add_field"), icon!("add"), tr!("Add a field"), true, false).clicked() {
            entry.fields.push(Field::default());
        }
        dialog::body(ui, |ui| {
            let mut removed = None;
            for (i, field) in entry.fields.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let (_, key) = line_edit(ui, ("key", i), &field.key, |edit| edit.font(FontId::monospace(11.5)).desired_width(110.0).hint_text("width"));
                    let kinds = ["", "number", "metres", "yes/no", ";"].map(|kind| Field { key: String::new(), kind: kind.into() });
                    let mut kind = field.kind.clone();
                    egui::ComboBox::from_id_salt(("kind", i)).width(100.0).selected_text(kind_name(field.kind())).show_ui(ui, |ui| {
                        for choice in &kinds {
                            let is_it = std::mem::discriminant(&choice.kind()) == std::mem::discriminant(&field.kind());
                            if ui.selectable_label(is_it, kind_name(choice.kind())).clicked() && !is_it {
                                kind = choice.kind.clone();
                            }
                        }
                    });
                    if let FieldKind::Choice(values) = field.kind() {
                        let (response, values) = line_edit(ui, ("values", i), values.trim_matches(';'), |edit| edit.desired_width(110.0).hint_text("left;right"));
                        if response.changed() {
                            // a lone word must not become the name of a kind
                            kind = format!("{values};");
                        }
                    }
                    if icons::button(ui, 20.0, icon!("remove"), tr!("Remove"), true, false).clicked() {
                        removed = Some(i);
                    }
                    (field.key, field.kind) = (key.trim().into(), kind);
                });
            }
            if let Some(i) = removed {
                entry.fields.remove(i);
            }
            egui::Grid::new("shared_fields").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                for field in all_fields(entry, &self.entries).iter().filter(|field| !entry.fields.contains(field)) {
                    ui.label(egui::RichText::new(&field.key).font(FontId::monospace(11.5)).color(theme::WEAK));
                    dialog::hint(ui, kind_name(field.kind()));
                    ui.end_row();
                }
            });
        });
    }
}
