//! The Palette panel: the named colours of the style, and those its rules have typed in.

use crate::app::App;
use crate::object_panel::section;
use crate::panels::Panel;
use crate::rule_panel::typed;
use crate::tool::Tool;
use egui::color_picker::{color_picker_color32, Alpha};
use egui::{pos2, vec2, Color32, FontId, Id, Popup, PopupCloseBehavior, Rect, Response, Sense, Stroke, StrokeKind, Ui};
use i18n::tr;
use map::format::{is_word, read_rgb, write_rgb};
use map::style::{Paint, Style, Swatch};
use std::collections::HashMap;
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text};
use ui::theme;

pub const TOOL: Tool = Tool {
    panels: &[Panel::Palette],
    panel: |app, ui, _| panel(app, ui),
    note: |app, _| {
        let count = app.style().map_or(0, |style| style.palette.len());
        if i18n::is_plural(count) { tr!("{count} colours", count = count) } else { tr!("{count} colour", count = count) }
    },
    footers: &[Panel::Palette],
    footer: |app, ui, _| {
        let refusal = app.style_refusal();
        if icons::button(ui, 24.0, icon!("add"), refusal.unwrap_or(tr!("New colour")), refusal.is_none(), false).clicked() {
            app.edit_style("Palette", |style| {
                let name = free_name(style, "colour");
                style.palette.push(Swatch { name, rgb: [0x80; 3], comments: vec![] });
            });
        }
    },
    on_world: |app, _| app.tools.palette_panel = State::default(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// The uses of each colour, and the version of the styles they were counted in.
    uses: Option<(u64, HashMap<Paint, usize>)>,
    /// Being typed for a colour of the rules.
    new_name: String,
    /// The colour that is open, if it was renamed there: its name now, and the one it was opened with.
    renamed: Option<(String, String)>,
}

enum Change {
    Colour(usize, [u8; 3]),
    Name(usize, String),
    Delete(usize),
    /// An exact colour gets a name wherever it is used.
    NameExact([u8; 3], String),
}

impl Change {
    fn apply(self, style: &mut Style) {
        match self {
            Change::Colour(at, rgb) => style.palette[at].rgb = rgb,
            Change::Name(at, name) => {
                let old = std::mem::replace(&mut style.palette[at].name, name.clone());
                style.repaint(&Paint::Named(old), &Paint::Named(name));
            }
            Change::Delete(at) => {
                style.palette.remove(at);
            }
            Change::NameExact(rgb, name) => {
                style.repaint(&Paint::Exact(rgb), &Paint::Named(name.clone()));
                style.palette.push(Swatch { name, rgb, comments: vec![] });
            }
        }
    }
}

fn has_name(style: &Style, name: &str) -> bool {
    style.palette.iter().any(|swatch| swatch.name == name)
}

fn free_name(style: &Style, name: &str) -> String {
    (1..).map(|number| format!("{name}{number}")).find(|name| !has_name(style, name)).unwrap_or_default()
}

fn read_name(style: &Style, name: &str) -> Result<String, String> {
    if !is_word(name) {
        Err(tr!("A name is one word").into())
    } else if has_name(style, name) {
        Err(tr!("there is already a colour named {name}", name = name))
    } else {
        Ok(name.into())
    }
}

fn panel(app: &mut App, ui: &mut Ui) {
    let refusal = app.style_refusal();
    let Some(world) = &app.world else { return };
    let (style, version) = (world.styles.style(), world.styles.version);
    let state = &mut app.tools.palette_panel;
    if state.uses.as_ref().is_none_or(|uses| uses.0 != version) {
        state.uses = Some((version, style.colour_uses()));
    }
    let uses = &state.uses.as_ref().expect("counted above").1;
    let mut change = None;
    for (at, swatch) in style.palette.iter().enumerate() {
        let used = uses.get(&Paint::Named(swatch.name.clone())).copied().unwrap_or(0);
        let is_edited = world.styles.shown().published.as_ref().is_some_and(|published| !published.palette.iter().any(|old| (&old.name, old.rgb) == (&swatch.name, swatch.rgb)));
        let row = colour_row(ui, swatch.rgb, &swatch.name, is_edited, used, refusal, None);
        // by its name: somebody else can take away or add those before it
        let opened_as = state.renamed.as_ref().filter(|renamed| renamed.0 == swatch.name).map_or(&swatch.name, |renamed| &renamed.1);
        let popup = Id::new(("palette", opened_as));
        Popup::from_toggle_button_response(&row).id(popup).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(224.0);
            let id = popup.with("field");
            ui.horizontal(|ui| {
                if let Some(name) = typed(ui, id.with("name"), &swatch.name, 124.0, |name| read_name(style, name.trim())) {
                    change = Some(Change::Name(at, name));
                }
                let read = |text: &str| read_rgb(text.trim()).or_else(|| read_rgb(&format!("#{}", text.trim()))).ok_or_else(|| tr!("A colour is written #a9cfe0").to_string());
                if let Some(rgb) = typed(ui, id.with("hex"), &write_rgb(swatch.rgb), 74.0, read) {
                    change = Some(Change::Colour(at, rgb));
                }
            });
            let before = to_screen(swatch.rgb);
            let mut picked = before;
            ui.spacing_mut().slider_width = 200.0;
            if color_picker_color32(ui, &mut picked, Alpha::Opaque) && picked != before {
                change = Some(Change::Colour(at, [picked.r(), picked.g(), picked.b()]));
            }
            let delete = dialog::button(ui, tr!("Delete"), ButtonKind::Danger, used == 0).on_disabled_hover_text(tr!("It is still used"));
            if delete.clicked() {
                change = Some(Change::Delete(at));
                ui.close();
            }
        });
    }
    let mut exact: Vec<([u8; 3], usize)> = uses.iter().filter_map(|(paint, &used)| if let Paint::Exact(rgb) = paint { Some((*rgb, used)) } else { None }).collect();
    exact.sort_by_key(|&(rgb, used)| (std::cmp::Reverse(used), rgb));
    if !exact.is_empty() {
        let new_name = &mut state.new_name;
        section(ui, tr!("Typed in rules"), &exact.len().to_string(), |ui| {
            for (rgb, used) in exact {
                let row = colour_row(ui, rgb, "", false, used, refusal, Some(tr!("Give it a name")));
                Popup::from_toggle_button_response(&row).id(Id::new(("typed_colour", rgb))).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(new_name).hint_text(tr!("Name")).desired_width(120.0));
                        let name = read_name(style, new_name.trim());
                        let button = dialog::button(ui, tr!("Name It"), ButtonKind::Plain, name.is_ok()).on_disabled_hover_text(tr!("One word that no colour has yet"));
                        if button.clicked() && let Ok(name) = name {
                            new_name.clear();
                            change = Some(Change::NameExact(rgb, name));
                            ui.close();
                        }
                    });
                });
            }
        });
    }
    if state.renamed.as_ref().is_some_and(|renamed| !Popup::is_id_open(ui.ctx(), Id::new(("palette", &renamed.1)))) {
        state.renamed = None;
    }
    if let Some(Change::Name(at, name)) = &change {
        let before = &style.palette[*at].name;
        let opened_as = state.renamed.take().filter(|renamed| renamed.0 == *before).map_or_else(|| before.clone(), |renamed| renamed.1);
        state.renamed = Some((name.clone(), opened_as));
    }
    if let Some(change) = change {
        app.edit_style("Palette", |style| change.apply(style));
    }
}

fn to_screen([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// The colour, its name, its value and the rules that use it. `refusal`: why it cannot be changed; the colour itself stays as it is.
fn colour_row(ui: &mut Ui, rgb: [u8; 3], name: &str, is_edited: bool, used: usize, refusal: Option<&str>, tooltip: Option<&str>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), if refusal.is_none() { Sense::click() } else { Sense::hover() });
    if response.hovered() && refusal.is_none() {
        ui.painter().rect_filled(rect, 0.0, theme::HOVER);
    }
    let sample = Rect::from_min_size(rect.min + vec2(8.0, 5.0), vec2(28.0, 14.0));
    ui.painter().rect(sample, 0.0, to_screen(rgb), Stroke::new(1.0_f32, theme::HOVER_BORDER), StrokeKind::Outside);
    let rules = if i18n::is_plural(used) { tr!("{count} rules", count = used) } else { tr!("{count} rule", count = used) };
    let y = rect.center().y;
    ui.painter().text(pos2(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, &rules, body_font(), theme::WEAK);
    ui.painter().text(pos2(rect.right() - 66.0, y), egui::Align2::RIGHT_CENTER, write_rgb(rgb), FontId::monospace(11.0), theme::WEAK);
    let width = rect.width() - 170.0;
    let shown = fit_text(ui, pos2(rect.left() + 44.0, y), name, body_font(), if refusal.is_none() { theme::TEXT } else { theme::DISABLED }, width);
    if is_edited {
        fit_text(ui, pos2(shown.right() + 7.0, y), tr!("edited"), body_font(), theme::WARN, rect.right() - 122.0 - shown.right());
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, refusal.is_none(), format!("{name} {} {rules}", write_rgb(rgb))));
    match refusal.or(tooltip) {
        Some(tooltip) => response.on_hover_text(tooltip),
        None => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_follow_the_palette() {
        let mut style = Style::parse("colour sea #0000ff\nbackground ocean $sea\ngroup Water\nrule lake Lakes\n  for area natural=water\n  fill $sea 40%\n  outline #123456\n").0;
        assert!(read_name(&style, "two words").is_err() && read_name(&style, "sea").is_err());
        Change::Name(0, "water".into()).apply(&mut style);
        Change::NameExact([0x12, 0x34, 0x56], "edge".into()).apply(&mut style);
        Change::Colour(0, [1, 2, 3]).apply(&mut style);
        let text = style.to_string();
        assert!(["colour water #010203", "background ocean $water", "fill $water 40%", "outline $edge", "colour edge #123456"].iter().all(|line| text.contains(line)), "{text}");
        assert_eq!(style.colour_uses()[&Paint::Named("water".into())], 2);
        assert_eq!(free_name(&style, "colour"), "colour1");
    }
}
