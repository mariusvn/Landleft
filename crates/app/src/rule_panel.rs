//! The Rule panel: how one rule draws.

mod colour;
mod effects;
mod own_icons;
mod size;

pub use own_icons::is_svg;

use crate::app::App;
use crate::french::rule_name;
use crate::panels::Panel;
use crate::styling::allowed;
use crate::tool::Tool;
use crate::view::MapView;
use egui::{pos2, vec2, Id, Rect, Response, Sense, Stroke, Ui};
use i18n::tr;
use map::format::{read_conditions, write_conditions};
use map::style::{Swatch, LAST_ZOOM};
use map::{Icons, Rule, Style};
use own_icons::Wish;
use session::{Asked, Session};
use store::Geometry;
use ui::dialog;
use ui::icons::{self, icon};
use ui::theme;

/// Of the names of settings, in points.
const LABEL_WIDTH: f32 = 84.0;
/// The zoom strip and its two lines of text.
const STRIP_HEIGHT: f32 = 82.0;
const STRIP_ZOOMS: std::ops::RangeInclusive<u8> = 6..=18;

pub const TOOL: Tool = Tool {
    panels: &[Panel::Rule],
    panel: |app, ui, _| app.rule_panel(ui),
    on_map: |app, ui, _, view| app.pick_colour(ui, view),
    on_world: |app, _| {
        app.tools.rule_panel = State::default();
        app.tools.samples = Default::default();
    },
    frame: |app, _| app.follow_own_icons(),
    is_busy: |app| app.tools.samples.is_busy() || app.tools.rule_panel.own_icons.is_busy(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// The identity of the rule on screen. It may not be in the style any more.
    selected: Option<String>,
    /// The colour that waits for a click on the map.
    picking: Option<Id>,
    picked: Option<(Id, [u8; 3])>,
    /// Typed to name a colour.
    new_colour: String,
    /// Typed to find an icon.
    icon_filter: String,
    own_icons: own_icons::State,
    /// Those of the computer that draws the map, asked for the first time they are needed.
    fonts: Option<Vec<String>>,
    asked_fonts: Asked<Vec<String>>,
}

/// Where the map is: what sizes in metres depend on.
#[derive(Clone, Copy)]
struct Around {
    zoom: u8,
    /// As in `store::Place`.
    row: u32,
}

impl Around {
    fn pixels_per_metre(&self, zoom: u8) -> f64 {
        map::pixels_per_metre(zoom, self.row)
    }
}

struct Editor<'a> {
    style: &'a Style,
    icons: &'a Icons,
    /// Those of the world, by name.
    offered_icons: &'a [String],
    wish: Option<Wish>,
    /// The rule as others receive it.
    published: Option<&'a Rule>,
    rule_id: String,
    around: Around,
    session: &'a Session,
    /// Why nothing can be changed.
    refusal: Option<&'static str>,
    state: &'a mut State,
    /// To be added to the palette.
    new_swatch: Option<Swatch>,
}

// ---------------- pieces ----------------

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, response) = ui.allocate_exact_size(vec2(LABEL_WIDTH, 22.0), Sense::hover());
        let text = ui::panels::fit_text(ui, rect.left_center(), label, ui::panels::body_font(), dialog::LABEL, rect.width());
        // cut
        if text.width() > LABEL_WIDTH - 6.0 {
            response.on_hover_text(label);
        }
        add(ui);
    });
}

fn number(ui: &mut Ui, value: &mut f64, range: std::ops::RangeInclusive<f64>, speed: f64) -> Response {
    ui.add(number_field(value, range, speed))
}

fn number_field(value: &mut f64, range: std::ops::RangeInclusive<f64>, speed: f64) -> egui::DragValue<'_> {
    let read = |text: &str| text.trim().replace(',', ".").parse().ok();
    let write = |value: f64, _| i18n::format_decimal(value, (0..3).find(|&decimals| (value * 10f64.powi(decimals as i32)).fract().abs() < 1e-6).unwrap_or(3));
    // finer for small sizes
    let speed = speed * value.abs().clamp(0.5, 20.0);
    egui::DragValue::new(value).range(range).speed(speed).max_decimals(2).custom_formatter(write).custom_parser(read).update_while_editing(false)
}

/// A field that gives what was typed once it is left, if it can be read. What cannot stays there, outlined in red.
pub fn typed<T>(ui: &mut Ui, id: Id, shown: &str, width: f32, read: impl FnOnce(&str) -> Result<T, String>) -> Option<T> {
    let being_typed = ui.data(|data| data.get_temp::<String>(id));
    let is_typing = being_typed.is_some();
    let mut text = being_typed.unwrap_or_else(|| shown.to_string());
    let response = ui.add(egui::TextEdit::singleline(&mut text).id(id).font(egui::TextStyle::Monospace).desired_width(width));
    if response.changed() {
        ui.data_mut(|data| data.insert_temp(id, text.clone()));
    } else if !is_typing {
        return None;
    }
    if text == shown {
        ui.data_mut(|data| data.remove_temp::<String>(id));
        return None;
    }
    match read(&text) {
        Ok(value) => response.lost_focus().then(|| {
            ui.data_mut(|data| data.remove_temp::<String>(id));
            value
        }),
        Err(problem) => {
            dialog::mark_invalid(ui, &response);
            response.on_hover_text(problem);
            None
        }
    }
}

/// A part of the panel that folds, also when what is in it cannot be changed. True: its cross was clicked.
fn section(ui: &mut Ui, title: &str, can_leave: bool, refusal: Option<&str>, add: impl FnOnce(&mut Ui)) -> bool {
    let id = Id::new(("rule_section", title));
    let mut is_open = ui.data_mut(|data| *data.get_temp_mut_or(id, true));
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::BORDER));
    icons::paint(ui, if is_open { icon!("chevron-down") } else { icon!("chevron-right") }, pos2(rect.left() + 10.0, rect.center().y), 12.0, theme::ICON);
    ui::panels::fit_text(ui, pos2(rect.left() + 20.0, rect.center().y), title, theme::semibold(12.0), theme::TEXT, rect.width() - 50.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, title));
    let is_leaving = can_leave && {
        let place = Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), egui::Vec2::splat(20.0));
        icons::button_at(ui, place, id.with("remove"), icon!("close"), refusal.unwrap_or(tr!("Remove")), refusal.is_none(), false).clicked()
    };
    if response.clicked() {
        is_open = !is_open;
        ui.data_mut(|data| data.insert_temp(id, is_open));
    }
    if is_open {
        let frame = egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 2, bottom: 8 });
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            allowed(ui, refusal, |ui| _ = ui.push_id(title, add));
        });
    }
    is_leaving
}

// ---------------- the panel ----------------

impl App {
    /// Opens the Rule panel on a rule of the style, by its identity.
    pub fn select_rule(&mut self, id: &str) {
        self.tools.rule_panel.selected = Some(id.into());
        self.layouts[self.layout as usize].show(Panel::Rule as usize);
    }

    pub fn selected_rule(&self) -> Option<&Rule> {
        let selected = self.tools.rule_panel.selected.as_ref()?;
        self.style()?.rules().iter().find(|rule| rule.id == *selected)
    }

    fn rule_panel(&mut self, ui: &mut Ui) {
        let Some(mut rule) = self.selected_rule().cloned() else {
            return ui::panels::message(ui, tr!("Choose a rule in the Style panel, or click the map with the style picker"));
        };
        let refusal = self.style_refusal();
        let Some(world) = &self.world else { return };
        let view = world.view.unwrap_or(MapView::whole_world(self.map_rect));
        let around = Around { zoom: view.level(), row: (view.center[1] * u32::MAX as f64) as u32 };
        let before = rule.clone();
        let mut editor = Editor {
            style: world.styles.style(),
            icons: &world.styles.icons,
            offered_icons: world.styles.offered_icons(),
            wish: None,
            published: world.styles.shown().published.as_ref().and_then(|style| style.rules().iter().find(|published| published.id == rule.id)),
            rule_id: rule.id.clone(),
            around,
            session: &world.session,
            refusal,
            state: &mut self.tools.rule_panel,
            new_swatch: None,
        };
        let height = (ui.available_height() - STRIP_HEIGHT).max(60.0);
        egui::ScrollArea::vertical().id_salt(&rule.id).auto_shrink(false).max_height(height).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            editor.show(ui, &mut rule);
        });
        let (swatch, wish) = (editor.new_swatch.take(), editor.wish.take());
        if rule != before || swatch.is_some() {
            self.edit_style("Rule", |style| {
                style.palette.extend(swatch);
                if let Some(known) = style.rules_mut().iter_mut().find(|known| known.id == rule.id) {
                    *known = rule;
                }
            });
        }
        self.zoom_strip(ui, &before.id, around.zoom);
        if let Some(wish) = wish {
            self.grant(ui.ctx(), wish);
        }
    }

    /// The same sample at every zoom: a road that becomes too thick at zoom 9 is seen without going there.
    fn zoom_strip(&mut self, ui: &mut Ui, rule: &str, zoom_now: u8) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), STRIP_HEIGHT), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::BORDER));
        let title = tr!("The same at zooms {first} to {last}", first = STRIP_ZOOMS.start(), last = STRIP_ZOOMS.end());
        ui::panels::fit_text(ui, pos2(rect.left() + 8.0, rect.top() + 14.0), &title, ui::panels::body_font(), theme::STATUS_TEXT, rect.width() - 16.0);
        let width = ((rect.width() - 16.0) / STRIP_ZOOMS.count() as f32).floor();
        let size = vec2(width - 1.0, 36.0);
        for (at, zoom) in STRIP_ZOOMS.enumerate() {
            let cell = Rect::from_min_size(pos2(rect.left() + 8.0 + at as f32 * width, rect.top() + 26.0).round(), size);
            match self.sample(ui.ctx(), rule, zoom, size) {
                Some(picture) => ui.painter().image(picture, cell, Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)), egui::Color32::WHITE),
                None => ui.painter().rect_filled(cell, 0.0, theme::FIELD),
            };
            let colour = if zoom == zoom_now { theme::SEL_ICON } else { theme::STATUS_TEXT };
            ui.painter().text(cell.center_bottom() + vec2(0.0, 3.0), egui::Align2::CENTER_TOP, zoom, egui::FontId::proportional(10.5), colour);
        }
    }

    /// The next click takes a colour of the map instead of what it does there usually.
    fn pick_colour(&mut self, ui: &mut Ui, view: &MapView) {
        let Some(id) = self.tools.rule_panel.picking else { return };
        // over the map, which does not see the click
        let response = ui.interact(view.rect, Id::new("pick_colour"), Sense::click()).on_hover_cursor(egui::CursorIcon::Crosshair);
        let colour = response.hover_pos().and_then(|at| self.colour_of_map(ui, view, at));
        if let (Some(at), Some([r, g, b])) = (response.hover_pos(), colour) {
            let rect = Rect::from_min_size(at + vec2(14.0, 14.0), vec2(34.0, 22.0));
            ui.painter().rect(rect, 2.0, egui::Color32::from_rgb(r, g, b), Stroke::new(2.0_f32, theme::BAR), egui::StrokeKind::Outside);
        }
        if response.clicked() {
            self.tools.rule_panel.picked = colour.map(|colour| (id, colour));
            self.tools.rule_panel.picking = None;
            ui.ctx().request_repaint();
        } else if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.tools.rule_panel.picking = None;
        }
    }

    fn colour_of_map(&self, ui: &Ui, view: &MapView, at: egui::Pos2) -> Option<[u8; 3]> {
        self.world.as_ref()?.colour_at(view, crate::map_ui::picture_scale(ui.ctx()), view.to_spot(at))
    }
}

impl Editor<'_> {
    fn show(&mut self, ui: &mut Ui, rule: &mut Rule) {
        section(ui, tr!("Applies to"), false, self.refusal, |ui| self.applies_to(ui, rule));
        self.effects(ui, rule);
    }

    fn id(&self, salt: &str) -> Id {
        Id::new(("rule", &self.rule_id, salt))
    }

    fn applies_to(&mut self, ui: &mut Ui, rule: &mut Rule) {
        row(ui, tr!("Name"), |ui| {
            let read = |text: &str| if text.trim().is_empty() { Err(tr!("A rule has a name").to_string()) } else { Ok(text.trim().to_string()) };
            if let Some(name) = typed(ui, self.id("name"), rule_name(&rule.name), ui.available_width(), read) {
                rule.name = name;
            }
        });
        let (mut removed, count) = (None, rule.any_of.len());
        for (at, conditions) in rule.any_of.iter_mut().enumerate() {
            row(ui, if at == 0 { tr!("Tags") } else { tr!("or") }, |ui| {
                let width = ui.available_width() - if count > 1 { 28.0 } else { 0.0 };
                if let Some(typed) = typed(ui, self.id("tags").with(at), &write_conditions(conditions), width, read_conditions) {
                    *conditions = typed;
                }
                if count > 1 && ui.push_id(at, |ui| icons::button(ui, 22.0, icon!("close"), tr!("Remove"), true, false).clicked()).inner {
                    removed = Some(at);
                }
            });
        }
        if let Some(at) = removed {
            rule.any_of.remove(at);
        }
        row(ui, "", |ui| {
            // one that exists already would draw nothing more
            let read = |text: &str| read_conditions(text).map(|conditions| (!rule.any_of.contains(&conditions)).then_some(conditions));
            if let Some(Some(conditions)) = typed(ui, self.id("new tags"), "", ui.available_width(), read) {
                rule.any_of.push(conditions);
            }
        });
        dialog::hint(ui, tr!("Such as highway=secondary,trunk & lanes=*; the last field adds other tags."));
        row(ui, tr!("Drawn on"), |ui| {
            let all = [Geometry::Point, Geometry::Line, Geometry::Area];
            let mut chosen = all.iter().position(|geometry| *geometry == rule.geometry).unwrap_or(0);
            if dialog::segmented(ui, &mut chosen, &[tr!("Point"), tr!("Line"), tr!("Area")]) {
                rule.geometry = all[chosen];
            }
        });
        self.zooms(ui, &mut rule.zooms);
    }

    fn zooms(&mut self, ui: &mut Ui, zooms: &mut map::style::Zooms) {
        row(ui, tr!("Zooms"), |ui| {
            let (first, last) = (zooms.first, zooms.last);
            ui.add(egui::DragValue::new(&mut zooms.first).range(0..=last).speed(0.05).update_while_editing(false));
            ui.label(tr!("to"));
            ui.add(egui::DragValue::new(&mut zooms.last).range(first..=LAST_ZOOM).speed(0.05).update_while_editing(false));
        });
    }
}
