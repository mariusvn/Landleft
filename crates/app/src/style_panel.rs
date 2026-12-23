//! The Style panel: the list of rules. And the style picker, which finds a rule from the map.

mod on_screen;
mod order;

use crate::action::Action;
use crate::app::App;
use crate::french::rule_name;
use crate::outline;
use crate::panels::Panel;
use crate::styling::allowed;
use crate::tool::Tool;
use crate::view::MapView;
use egui::{pos2, vec2, Color32, Id, PointerButton, Rect, Response, Sense, Stroke, Ui};
use i18n::tr;
use map::format::write_conditions;
use map::style::{Colour, Zooms, LAST_ZOOM};
use map::{Group, Rule, Style};
use on_screen::{Moment, Picked, Selectors};
use session::{Asked, FindRuleOutline, FindRulesUsed, FindUnder, Under};
use std::collections::HashSet;
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, message};
use ui::theme;

const ROW_HEIGHT: f32 = 24.0;
const SAMPLE: egui::Vec2 = vec2(44.0, 18.0);
const OUTLINE: Color32 = Color32::from_rgb(0x1f, 0x66, 0xc1);

pub const TOOL: Tool = Tool {
    panels: &[Panel::Style],
    panel: |app, ui, _| app.style_panel(ui),
    note: |app, _| app.styles().map(|styles| styles.shown().label().to_string()).unwrap_or_default(),
    footers: &[Panel::Style],
    footer: |app, ui, _| app.style_panel_footer(ui),
    on_map: |app, ui, response, view| {
        if app.mode == Action::ModeStylePicker {
            app.pick_rule(ui, response, view);
        }
        app.outline_rule(ui, view);
    },
    on_world: |app, _| {
        let closed_groups = std::mem::take(&mut app.tools.style_panel.closed_groups);
        app.tools.style_panel = State { closed_groups, ..Default::default() };
    },
    is_busy: |app| {
        let state = &app.tools.style_panel;
        state.asked_used.is_running() || state.asked_outline.is_running() || state.picking.as_ref().is_some_and(|picking| picking.under.is_running())
    },
    ..Tool::NONE
};

pub struct State {
    filter: String,
    is_only_on_screen: bool,
    closed_groups: HashSet<Group>,
    /// The rules edited together; the Rule panel shows one of them.
    selected: Vec<String>,
    selectors: Option<Selectors>,
    /// Those that draw something in the window.
    used: Option<HashSet<String>>,
    asked_used: Asked<Vec<String>>,
    /// When it was last asked.
    used_at: Option<Moment>,
    /// The row under the pointer, for this frame only.
    hovered: Option<String>,
    /// What a rule draws in the window.
    outline: Option<(String, outline::Outline)>,
    asked_outline: Asked<session::Outline>,
    /// Of which rule and when it was last asked.
    outline_of: Option<(String, Moment)>,
    picking: Option<Picking>,
    /// The row being moved.
    dragged: Option<String>,
    /// The rules the program came with, of the style with this word.
    original: Option<(String, Option<Style>)>,
}

/// What a click with the style picker waits for.
struct Picking {
    view: MapView,
    under: Asked<Under>,
}

impl Default for State {
    fn default() -> State {
        State {
            filter: String::new(),
            is_only_on_screen: true,
            closed_groups: HashSet::new(),
            selected: vec![],
            selectors: None,
            used: None,
            asked_used: Asked::default(),
            used_at: None,
            hovered: None,
            outline: None,
            asked_outline: Asked::default(),
            outline_of: None,
            picking: None,
            dragged: None,
            original: None,
        }
    }
}

/// What the list shows of a rule.
struct Row {
    id: String,
    name: String,
    group: Group,
    zooms: Zooms,
    is_hidden: bool,
    is_edited: bool,
}

/// By its name, its identity or its tags.
fn matches(rule: &Rule, filter: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(filter);
    has(rule_name(&rule.name)) || has(&rule.name) || has(&rule.id) || rule.any_of.iter().any(|conditions| has(&write_conditions(conditions)))
}

/// The colour one thinks of: that of the line, else of the inside.
fn main_colour(rule: &mut Rule) -> Option<&mut Colour> {
    rule.line.as_mut().map(|line| &mut line.colour).or(rule.fill.as_mut().map(|fill| &mut fill.colour))
}

/// Widths of a rule, or sizes of its names and icon, times a factor.
fn resize(rule: &mut Rule, is_names: bool, by: f64) {
    let sizes = if is_names {
        [rule.label.as_mut().map(|label| &mut label.size), rule.shield.as_mut().map(|shield| &mut shield.size), rule.icon.as_mut().map(|icon| &mut icon.size)]
    } else {
        [rule.line.as_mut().map(|line| &mut line.width), rule.outline.as_mut().map(|outline| &mut outline.width), rule.centre.as_mut().map(|centre| &mut centre.width)]
    };
    for stop in sizes.into_iter().flatten().flat_map(|size| &mut size.0) {
        stop.value = (stop.value * by * 100.0).round() / 100.0;
    }
}

impl App {
    fn style_panel(&mut self, ui: &mut Ui) {
        self.follow_selected_rule();
        self.follow_rules_on_screen(ui.ctx());
        let Some(world) = &self.world else { return };
        let (style, published) = (world.styles.style(), world.styles.shown().published.as_ref());
        let state = &mut self.tools.style_panel;
        let filter = state.filter.trim().to_lowercase();
        let used = state.used.as_ref().filter(|_| state.is_only_on_screen);
        let is_listed = |rule: &Rule| if filter.is_empty() { used.is_none_or(|used| used.contains(&rule.id)) || state.selected.contains(&rule.id) } else { matches(rule, &filter) };
        // the topmost first, as layers are
        let rows: Vec<Row> = style
            .rules()
            .iter()
            .rev()
            .filter(|rule| is_listed(rule))
            .map(|rule| Row {
                id: rule.id.clone(),
                name: rule_name(&rule.name).into(),
                group: rule.group,
                zooms: rule.zooms,
                is_hidden: rule.hidden,
                is_edited: published.is_some_and(|published| published.rules().iter().find(|old| old.id == rule.id) != Some(rule)),
            })
            .collect();
        let count = tr!("{shown} of {all}", shown = rows.len(), all = style.rules().len());

        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 4 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add(egui::TextEdit::singleline(&mut state.filter).hint_text(tr!("Filter rules")).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.is_only_on_screen, tr!("Only what is on screen"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| dialog::hint(ui, count));
            });
        });
        if self.tools.style_panel.selected.len() > 1 {
            self.several_rules(ui);
        }
        if rows.is_empty() {
            return message(ui, tr!("No rule"));
        }
        egui::ScrollArea::vertical().id_salt("rules").auto_shrink(false).max_height(ui.available_height().max(60.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for group in Group::ALL {
                let in_group: Vec<&Row> = rows.iter().filter(|row| row.group == group).collect();
                if !in_group.is_empty() && self.group_line(ui, group, in_group.len()) {
                    self.group_rows(ui, &in_group);
                }
            }
        });
    }

    /// The Rule panel can be opened on a rule from elsewhere: it is then the one that is selected here.
    fn follow_selected_rule(&mut self) {
        let shown = self.selected_rule().map(|rule| (rule.id.clone(), rule.group));
        let state = &mut self.tools.style_panel;
        if let Some((id, group)) = shown && !state.selected.contains(&id) {
            state.selected = vec![id];
            state.closed_groups.remove(&group);
        }
    }

    /// Whether the group is unfolded.
    fn group_line(&mut self, ui: &mut Ui, group: Group, count: usize) -> bool {
        let closed = &mut self.tools.style_panel.closed_groups;
        let is_open = !closed.contains(&group);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, theme::HOVER);
        }
        icons::paint(ui, if is_open { icon!("chevron-down") } else { icon!("chevron-right") }, pos2(rect.left() + 13.0, rect.center().y), 12.0, theme::ICON);
        fit_text(ui, pos2(rect.left() + 23.0, rect.center().y), group.label(), body_font(), theme::MENU_TEXT, rect.width() - 70.0);
        ui.painter().text(pos2(rect.right() - 9.0, rect.center().y), egui::Align2::RIGHT_CENTER, count, body_font(), theme::WEAK);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, group.label()));
        if response.clicked() && !closed.remove(&group) {
            closed.insert(group);
        }
        is_open
    }

    fn group_rows(&mut self, ui: &mut Ui, rows: &[&Row]) {
        let refusal = self.style_refusal();
        let mut places = Vec::with_capacity(rows.len());
        for row in rows {
            places.push(self.rule_row(ui, row, rows, refusal));
        }
        let Some(dragged) = self.tools.style_panel.dragged.clone().filter(|dragged| rows.iter().any(|row| row.id == *dragged)) else { return };
        // between which two rows of its own group it would land
        let Some(pointer) = ui.input(|input| input.pointer.interact_pos().or(input.pointer.latest_pos())) else { return };
        let (at, place) = places.iter().enumerate().min_by(|a, b| (a.1.center().y - pointer.y).abs().total_cmp(&(b.1.center().y - pointer.y).abs())).expect("the dragged one is there");
        let is_above = pointer.y < place.center().y;
        ui.painter().hline(place.x_range(), if is_above { place.top() } else { place.bottom() }, Stroke::new(2.0_f32, theme::ACCENT));
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if ui.input(|input| !input.pointer.primary_down()) {
            self.tools.style_panel.dragged = None;
            let anchor = rows[at].id.clone();
            self.edit_style("Order of the rules", |style| order::move_beside(style.rules_mut(), &dragged, &anchor, is_above));
        }
    }

    /// `refusal`: why it cannot be changed.
    fn rule_row(&mut self, ui: &mut Ui, row: &Row, rows: &[&Row], refusal: Option<&'static str>) -> Rect {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), if refusal.is_none() { Sense::click_and_drag() } else { Sense::click() });
        let is_selected = self.tools.style_panel.selected.contains(&row.id);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_selected, &row.name));
        if response.drag_started_by(PointerButton::Primary) {
            self.tools.style_panel.dragged = Some(row.id.clone());
        }
        if response.clicked() {
            self.click_rule(ui, row, rows);
        }
        if response.contains_pointer() {
            self.tools.style_panel.hovered = Some(row.id.clone());
        }
        // samples are only drawn for the rows that show
        if !ui.is_rect_visible(rect) {
            return rect;
        }
        let background = if is_selected { theme::SEL_BG } else if response.hovered() { theme::HOVER } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(rect, 0.0, background);
        let zoom = self.world.as_ref().and_then(|world| world.view).map_or(14, |view| view.level()).clamp(row.zooms.first, row.zooms.last);
        let sample = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - SAMPLE.y / 2.0).round(), SAMPLE);
        let tint = if row.is_hidden { Color32::from_white_alpha(70) } else { Color32::WHITE };
        match self.sample(ui.ctx(), &row.id, zoom, SAMPLE) {
            Some(picture) => ui.painter().image(picture, sample, Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)), tint),
            None => ui.painter().rect_filled(sample, 0.0, theme::FIELD),
        };
        let eye = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), egui::Vec2::splat(20.0));
        let (eye_icon, tooltip) = if row.is_hidden { (icon!("eye-off"), tr!("Show")) } else { (icon!("eye"), tr!("Hide")) };
        if icons::button_at(ui, eye, Id::new(("eye", &row.id)), eye_icon, refusal.unwrap_or(tooltip), refusal.is_none(), false).clicked() {
            let is_hidden = !row.is_hidden;
            let ids = if is_selected { self.tools.style_panel.selected.clone() } else { vec![row.id.clone()] };
            self.edit_rules("Eye", &ids, |rule| rule.hidden = is_hidden);
        }
        let zooms = tr!("{first} to {last}", first = row.zooms.first, last = row.zooms.last);
        let right = eye.left() - 6.0;
        let zooms = ui.painter().text(pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, zooms, body_font(), if is_selected { theme::SEL_NOTE } else { theme::WEAK });
        let color = if row.is_hidden { theme::DISABLED } else if is_selected { theme::SEL_TEXT } else { theme::TEXT };
        let left = sample.right() + 8.0;
        let edited = if row.is_edited { ui.painter().layout_no_wrap(tr!("edited").into(), body_font(), theme::WARN) } else { ui.painter().layout_no_wrap(String::new(), body_font(), theme::WARN) };
        let name = fit_text(ui, pos2(left, rect.center().y), &row.name, body_font(), color, zooms.left() - left - edited.size().x - 14.0);
        ui.painter().galley(pos2(name.right() + 6.0, rect.center().y - edited.size().y / 2.0), edited, theme::WARN);
        rect
    }

    /// Alone, with Ctrl one more or one less, with Shift all those up to there in its group.
    fn click_rule(&mut self, ui: &Ui, row: &Row, rows: &[&Row]) {
        let modifiers = ui.input(|input| input.modifiers);
        let last = self.selected_rule().map(|rule| rule.id.clone());
        let selected = &mut self.tools.style_panel.selected;
        let place = |id: &str| rows.iter().position(|row| row.id == id);
        if modifiers.command && selected.len() > 1 && selected.contains(&row.id) {
            selected.retain(|id| *id != row.id);
            let left = selected[0].clone();
            return self.select_rule(&left);
        } else if let (true, Some(from), Some(to)) = (modifiers.shift, last.as_deref().and_then(place), place(&row.id)) {
            *selected = rows[from.min(to)..=from.max(to)].iter().map(|row| row.id.clone()).collect();
        } else if modifiers.command {
            if !selected.contains(&row.id) {
                selected.push(row.id.clone());
            }
        } else {
            *selected = vec![row.id.clone()];
        }
        self.select_rule(&row.id);
    }

    fn edit_rules(&mut self, step: &'static str, ids: &[String], change: impl Fn(&mut Rule)) {
        self.edit_style(step, |style| style.rules_mut().iter_mut().filter(|rule| ids.contains(&rule.id)).for_each(change));
    }

    /// What several rules have in common.
    fn several_rules(&mut self, ui: &mut Ui) {
        let ids = self.tools.style_panel.selected.clone();
        let Some(style) = self.style() else { return };
        let mut rules: Vec<Rule> = style.rules().iter().filter(|rule| ids.contains(&rule.id)).cloned().collect();
        let Some(first) = rules.first() else { return };
        let mut zooms = first.zooms;
        let colour = rules.iter_mut().find_map(|rule| main_colour(rule).cloned()).map(|colour| style.rgba(&colour));
        let frame = egui::Frame::new().fill(theme::HEADER).inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 8 });
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            ui.label(tr!("{count} rules, changed together", count = rules.len()));
            let grid = egui::Grid::new("several_rules").num_columns(2).min_col_width(70.0).spacing([8.0, 6.0]);
            allowed(ui, self.style_refusal(), |ui| _ = grid.show(ui, |ui| {
                for (label, is_names, step) in [(tr!("Widths"), false, "Widths"), (tr!("Names, icons"), true, "Names, icons")] {
                    dialog::label(ui, label);
                    ui.horizontal(|ui| {
                        for (text, by) in [("−10 %", 0.9), ("+10 %", 1.1)] {
                            if dialog::button(ui, text, ButtonKind::Plain, true).clicked() {
                                self.edit_rules(step, &ids, |rule| resize(rule, is_names, by));
                            }
                        }
                    });
                    ui.end_row();
                }
                if let Some([r, g, b, _]) = colour {
                    dialog::label(ui, tr!("Colour"));
                    let mut rgb = [r, g, b];
                    if ui.color_edit_button_srgb(&mut rgb).changed() {
                        self.edit_rules("Colour", &ids, |rule| {
                            if let Some(colour) = main_colour(rule) {
                                colour.paint = map::style::Paint::Exact(rgb);
                            }
                        });
                    }
                    ui.end_row();
                }
                dialog::label(ui, tr!("Zooms"));
                ui.horizontal(|ui| {
                    let first = ui.add(egui::DragValue::new(&mut zooms.first).range(0..=zooms.last).speed(0.1)).changed();
                    ui.label(tr!("to"));
                    let last = ui.add(egui::DragValue::new(&mut zooms.last).range(zooms.first..=LAST_ZOOM).speed(0.1)).changed();
                    if first || last {
                        self.edit_rules("Zooms", &ids, |rule| {
                            // the other end stays that of each rule
                            rule.zooms = Zooms { first: if first { zooms.first.min(rule.zooms.last) } else { rule.zooms.first }, last: if last { zooms.last.max(rule.zooms.first) } else { rule.zooms.last } };
                        });
                    }
                });
                ui.end_row();
            }));
        });
    }

    /// The rule as the program came with it, else as it was published.
    fn original_rule(&mut self, id: &str) -> Option<Rule> {
        let shown = self.styles()?.shown();
        let word = shown.word.clone();
        let find = |style: &Style| style.rules().iter().find(|rule| rule.id == id).cloned();
        let published = shown.published.as_ref().and_then(find);
        let state = &mut self.tools.style_panel;
        if state.original.as_ref().is_none_or(|original| original.0 != word) {
            let built_in = map::built_in_styles().into_iter().find(|style| style.0 == word).map(|style| style.1);
            state.original = Some((word, built_in));
        }
        state.original.as_ref().and_then(|original| original.1.as_ref()).and_then(find).or(published)
    }

    fn style_panel_footer(&mut self, ui: &mut Ui) {
        let refusal = self.style_refusal();
        let (tooltip, can_change) = (|usual: &'static str| refusal.unwrap_or(usual), |is_possible: bool| is_possible && refusal.is_none());
        let selected = self.tools.style_panel.selected.clone();
        let known: Vec<(String, Group)> = self.style().map(|style| style.rules().iter().map(|rule| (rule.id.clone(), rule.group)).collect()).unwrap_or_default();
        let is_any = known.iter().any(|(id, _)| selected.contains(id));
        // neighbours of a lone rule in its group, among those that are shown or not
        let lone = selected.first().filter(|_| selected.len() == 1).and_then(|id| known.iter().find(|rule| rule.0 == *id));
        let in_group: Vec<&String> = known.iter().filter(|rule| lone.is_some_and(|lone| rule.1 == lone.1)).map(|rule| &rule.0).collect();
        let place = lone.and_then(|lone| in_group.iter().position(|id| **id == lone.0));
        let above = place.and_then(|place| in_group.get(place + 1));
        let below = place.and_then(|place| in_group.get(place.checked_sub(1)?));
        for (icon, usual, anchor, is_above) in [(icon!("arrow-up"), tr!("Draw it over the one above"), above, true), (icon!("arrow-down"), tr!("Draw it under the one below"), below, false)] {
            if icons::button(ui, 24.0, icon, tooltip(usual), can_change(anchor.is_some()), false).clicked() && let (Some(lone), Some(anchor)) = (lone, anchor) {
                self.edit_style("Order of the rules", |style| order::move_beside(style.rules_mut(), &lone.0, anchor, is_above));
            }
        }
        if icons::button(ui, 24.0, icon!("duplicate"), tooltip(tr!("Duplicate")), can_change(is_any), false).clicked() {
            let mut copies = Vec::new();
            self.edit_style("Duplicate", |style| copies = order::duplicate(style.rules_mut(), &selected, |name| tr!("{name}, copy", name = name)));
            if let Some(copy) = copies.first().cloned() {
                self.tools.style_panel.selected = copies;
                self.select_rule(&copy);
            }
        }
        if icons::button(ui, 24.0, icon!("refresh"), tooltip(tr!("Reset to the original")), can_change(is_any), false).clicked() {
            let originals: Vec<Rule> = selected.iter().filter_map(|id| self.original_rule(id)).collect();
            self.edit_style("Reset", |style| {
                for original in originals {
                    if let Some(rule) = style.rules_mut().iter_mut().find(|rule| rule.id == original.id) {
                        *rule = original;
                    }
                }
            });
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::button(ui, 24.0, icon!("delete"), tooltip(tr!("Delete")), can_change(is_any), false).clicked() {
                self.edit_style("Delete", |style| style.rules_mut().retain(|rule| !selected.contains(&rule.id)));
                self.tools.style_panel.selected.clear();
            }
        });
    }

    // ---------------- the map ----------------

    fn moment(&mut self) -> Option<Moment> {
        let (world, state) = (self.world.as_ref()?, &mut self.tools.style_panel);
        let selectors = Selectors::follow(state.selectors.take(), world.styles.style(), world.styles.version);
        let number = state.selectors.insert(selectors).number;
        Some(Moment { view: world.view?, selectors: number, revision: world.content.uploads.last().map_or(0, |upload| upload.0), past: world.past })
    }

    fn follow_rules_on_screen(&mut self, ctx: &egui::Context) {
        let moment = self.moment();
        let state = &mut self.tools.style_panel;
        match state.asked_used.finished() {
            Some(Ok(used)) => state.used = Some(used.into_iter().collect()),
            // the last ones stay, until something else is asked
            Some(Err(e)) => log::error!("rules on screen: {e}"),
            None => {}
        }
        // once the map stops
        let is_moving = ctx.input(|input| input.pointer.any_down());
        let (Some(moment), Some(world), Some(selectors)) = (moment, &self.world, &state.selectors) else { return };
        if !state.is_only_on_screen || is_moving || state.asked_used.is_running() || state.used_at == Some(moment) {
            return;
        }
        state.used_at = Some(moment);
        state.asked_used = world.session.ask(FindRulesUsed { selectors: selectors.style.clone(), seen: moment.seen() });
    }

    /// What the rule under the pointer draws, or, while the pointer is on the map, the one chosen with the style picker: its
    /// outline would hide what is being changed in the Rule panel.
    fn outline_rule(&mut self, ui: &mut Ui, view: &MapView) {
        let state = &mut self.tools.style_panel;
        let hovered = state.hovered.take();
        match state.asked_outline.finished() {
            Some(Ok(outline)) => state.outline = state.outline_of.as_ref().map(|of| (of.0.clone(), outline.into())),
            Some(Err(e)) => log::error!("what a rule draws: {e}"),
            None => {}
        }
        let wanted = hovered.or_else(|| self.selected_rule().filter(|_| self.mode == Action::ModeStylePicker && self.pointed.is_some()).map(|rule| rule.id.clone()));
        let Some(rule) = wanted else { return };
        let moment = self.moment();
        let state = &mut self.tools.style_panel;
        if let Some((_, outline)) = state.outline.as_ref().filter(|outline| outline.0 == rule) {
            outline.draw(&ui.painter_at(view.rect), view, OUTLINE);
        }
        let (Some(moment), Some(world), Some(selectors)) = (moment, &self.world, &state.selectors) else { return };
        let wanted = Some((rule, moment));
        if state.asked_outline.is_running() || state.outline_of == wanted || ui.input(|input| input.pointer.any_down()) {
            return;
        }
        state.outline_of = wanted;
        if let Some((rule, moment)) = &state.outline_of {
            state.asked_outline = world.session.ask(FindRuleOutline { selectors: selectors.style.clone(), rule: rule.clone(), seen: moment.seen(), most_places: world.most_places() });
        }
    }

    fn pick_rule(&mut self, ui: &mut Ui, response: &Response, view: &MapView) {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if let Some(picking) = &mut self.tools.style_panel.picking
            && let Some(answer) = picking.under.finished()
        {
            let clicked_view = picking.view;
            self.tools.style_panel.picking = None;
            match answer.map(|under| self.style().map_or(Picked::Nothing, |style| on_screen::rule_at(&under, style, &clicked_view))) {
                Ok(Picked::Rule(id)) => self.select_rule(&id),
                Ok(Picked::BuiltIn) => self.status = Some((tr!("No rule of this style is about it: it has the look of what is unknown").into(), false)),
                Ok(Picked::Nothing) => self.status = Some((tr!("Only the background of the style is there").into(), false)),
                Err(e) => self.status = Some((e.to_string(), true)),
            }
        }
        let (Some(spot), Some(world), true) = (self.pointed, &self.world, response.clicked_by(PointerButton::Primary)) else { return };
        if self.tools.style_panel.picking.is_none() {
            let under = world.session.ask(FindUnder { spot, zoom: view.zoom, at: world.past });
            self.tools.style_panel.picking = Some(Picking { view: *view, under });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_filters() {
        let mut style = Style::atlas();
        let rule = style.rules_mut().iter_mut().find(|rule| rule.id == "primary").unwrap();
        let before = rule.line.as_ref().unwrap().width.0.clone();
        resize(rule, false, 0.9);
        let after = &rule.line.as_ref().unwrap().width.0;
        assert!(before.iter().zip(after).all(|(before, after)| (after.value - before.value * 0.9).abs() <= 0.005 && after.zoom == before.zoom));
        assert!(matches(rule, "primary") && matches(rule, "highway=primary") && !matches(rule, "water"));
    }
}
