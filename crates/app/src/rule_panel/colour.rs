//! A colour of a rule: one of the palette, or an exact one, picked, typed or taken from the map.

use super::{typed, Editor};
use egui::color_picker::{color_picker_color32, Alpha};
use egui::{pos2, vec2, Color32, FontId, Id, Popup, PopupCloseBehavior, Rect, Sense, Stroke, StrokeKind, Ui};
use i18n::tr;
use map::format::{is_word, read_rgb, write_rgb};
use map::style::{Colour, Paint, Swatch};
use ui::icons::{self, icon};
use ui::theme;

/// Below, a text is hard to read on its background: what WCAG asks for large texts.
const LEAST_CONTRAST: f64 = 3.0;

fn to_screen([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// From 1, the same colour, to 21, black on white.
fn contrast(one: [u8; 3], other: [u8; 3]) -> f64 {
    let light = |rgb: [u8; 3]| {
        let [r, g, b] = rgb.map(|channel| {
            let channel = channel as f64 / 255.0;
            if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (one, other) = (light(one), light(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// A colour that lets what is under it show.
fn over([r, g, b, opacity]: [u8; 4], under: [u8; 3]) -> [u8; 3] {
    let mix = |over: u8, under: u8| ((over as u32 * opacity as u32 + under as u32 * (255 - opacity as u32)) / 255) as u8;
    [mix(r, under[0]), mix(g, under[1]), mix(b, under[2])]
}

impl Editor<'_> {
    fn rgb(&self, colour: &Colour) -> [u8; 3] {
        let [r, g, b, _] = self.style.rgba(colour);
        [r, g, b]
    }

    /// `salt`: its name in the rule.
    pub fn colour(&mut self, ui: &mut Ui, salt: &'static str, colour: &mut Colour) {
        let id = Id::new(("colour", &self.rule_id, salt));
        if let Some((_, rgb)) = self.state.picked.take_if(|picked| picked.0 == id) {
            colour.paint = Paint::Exact(rgb);
        }
        let rgb = self.rgb(colour);
        let (name, mut value) = match &colour.paint {
            Paint::Named(name) => (name.as_str(), write_rgb(rgb)),
            Paint::Exact(_) => ("", write_rgb(rgb)),
        };
        if colour.opacity < 100 {
            value += &format!(" {} %", colour.opacity);
        }
        let painter = ui.painter();
        let name_galley = painter.layout_no_wrap(name.into(), FontId::proportional(12.0), theme::TEXT);
        let value_galley = painter.layout_no_wrap(value.clone(), FontId::monospace(11.0), if name.is_empty() { theme::TEXT } else { theme::WEAK });
        let name_width = if name.is_empty() { 0.0 } else { name_galley.size().x + 6.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(40.0 + name_width + value_galley.size().x, 22.0), Sense::click());
        let painter = ui.painter();
        painter.rect(rect, 2.0, theme::FIELD, Stroke::new(1.0_f32, if response.hovered() { theme::FOCUS } else { theme::HOVER_BORDER }), StrokeKind::Inside);
        let sample = Rect::from_min_size(rect.min + vec2(6.0, 5.0), vec2(22.0, 12.0));
        painter.rect(sample, 0.0, to_screen(rgb), Stroke::new(1.0_f32, theme::HOVER_BORDER), StrokeKind::Outside);
        let middle = |galley: &egui::Galley| rect.center().y - galley.size().y / 2.0;
        painter.galley(pos2(rect.left() + 34.0, middle(&name_galley)), name_galley, theme::TEXT);
        painter.galley(pos2(rect.left() + 34.0 + name_width, middle(&value_galley)), value_galley, theme::TEXT);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{name} {value}")));
        Popup::from_toggle_button_response(&response).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(224.0);
            self.colour_popup(ui, id, colour);
        });
    }

    fn colour_popup(&mut self, ui: &mut Ui, id: Id, colour: &mut Colour) {
        egui::ScrollArea::vertical().max_height(144.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for swatch in &self.style.palette {
                let is_chosen = colour.paint == Paint::Named(swatch.name.clone());
                let row = ui::panels::list_row(ui, is_chosen, None, &swatch.name, &write_rgb(swatch.rgb));
                let sample = Rect::from_center_size(row.rect.left_center() + vec2(15.0, 0.0), vec2(18.0, 12.0));
                ui.painter().rect_filled(sample, 0.0, to_screen(swatch.rgb));
                if row.clicked() {
                    colour.paint = Paint::Named(swatch.name.clone());
                }
            }
        });
        ui.separator();
        let rgb = self.rgb(colour);
        let mut picked = to_screen(rgb);
        ui.spacing_mut().slider_width = 200.0;
        if color_picker_color32(ui, &mut picked, Alpha::Opaque) && picked != to_screen(rgb) {
            colour.paint = Paint::Exact([picked.r(), picked.g(), picked.b()]);
        }
        ui.horizontal(|ui| {
            let read = |text: &str| read_rgb(text.trim()).or_else(|| read_rgb(&format!("#{}", text.trim()))).ok_or_else(|| tr!("A colour is written #a9cfe0").to_string());
            if let Some(typed) = typed(ui, id.with("hex"), &write_rgb(rgb), 74.0, read) {
                colour.paint = Paint::Exact(typed);
            }
            ui.add(egui::DragValue::new(&mut colour.opacity).range(0..=100).suffix(" %").speed(0.5).update_while_editing(false)).on_hover_text(tr!("Opacity"));
            if icons::button(ui, 22.0, icon!("locate"), tr!("Take a colour on the map"), true, false).clicked() {
                self.state.picking = Some(id);
                ui.close();
            }
        });
        if let Paint::Exact(rgb) = colour.paint {
            ui.horizontal(|ui| {
                let name = &mut self.state.new_colour;
                ui.add(egui::TextEdit::singleline(name).hint_text(tr!("Name")).desired_width(120.0));
                let is_free = is_word(name) && !self.style.palette.iter().any(|swatch| swatch.name == *name);
                let button = ui.add_enabled(is_free, egui::Button::new(tr!("Name It"))).on_hover_text(tr!("Adds it to the palette")).on_disabled_hover_text(tr!("One word that no colour has yet"));
                if button.clicked() {
                    let name = std::mem::take(name);
                    colour.paint = Paint::Named(name.clone());
                    self.new_swatch = Some(Swatch { name, rgb, comments: vec![] });
                }
            });
        }
    }

    /// One that can be absent.
    pub fn optional_colour(&mut self, ui: &mut Ui, salt: &'static str, colour: &mut Option<Colour>, first: Colour) {
        let mut is_there = colour.is_some();
        ui.checkbox(&mut is_there, "");
        if is_there {
            self.colour(ui, salt, colour.get_or_insert(first));
        } else {
            *colour = None;
        }
    }

    /// Says so when a text and what is under it are too close to be read. `under`: the first of these that is there, over the
    /// ground.
    pub fn check_contrast(&self, ui: &mut Ui, text: &Colour, under: [Option<&Colour>; 3]) {
        let ground = self.rgb(&self.style.land);
        let under = under.into_iter().flatten().next().map_or(ground, |colour| over(self.style.rgba(colour), ground));
        if contrast(over(self.style.rgba(text), under), under) < LEAST_CONTRAST {
            ui.horizontal(|ui| {
                let (place, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), Sense::hover());
                icons::paint(ui, icon!("warning"), place.center(), 14.0, theme::WARN);
                ui.colored_label(theme::WARN, tr!("Text and background are too close to be read."));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_colours_are_told() {
        assert!((contrast([0; 3], [255; 3]) - 21.0).abs() < 1e-9 && contrast([9, 80, 200], [9, 80, 200]) == 1.0);
        // white on the yellow of a road, and ink on it
        assert!(contrast([255; 3], [0xf6, 0xd9, 0xa8]) < LEAST_CONTRAST && contrast([0x37, 0x42, 0x4d], [0xf6, 0xd9, 0xa8]) > LEAST_CONTRAST);
        assert_eq!(over([0, 0, 0, 128], [255; 3]), [127; 3]);
    }
}
