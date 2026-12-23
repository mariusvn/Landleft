//! Inspect, and the Object panel.

use crate::action::Action;
use crate::app::App;
use crate::french::rule_name;
use crate::editor::Editor;
use crate::object::{title, Details, Wanted};
use crate::panels::{Layout, Panel};
use crate::pick;
use crate::search::kind_icon;
use crate::tool::Tool;
use crate::view::{lat_lon, MapView, Spot};
use crate::{measure, timeline};
use egui::{pos2, vec2, PointerButton, Response, Sense, Stroke, Ui};
use i18n::tr;
use session::{Asked, Extent, FindNear, NearShape, ObjectDetails, ReadObject, VersionMade};
use std::time::{Duration, Instant};
use store::{Kind, Revision};
use ui::dialog::{self, ButtonKind};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, list_row, message};
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::ObjectHistory],
    run: |app, _, _| {
        app.show_layout(Layout::History);
        app.layouts[Layout::History as usize].show(Panel::Object as usize);
    },
    unavailable: |app, _| app.tools.object_panel.selected.is_none().then(|| tr!("Click an object on the map first")),
    panels: &[Panel::Object],
    panel: |app, ui, _| panel(app, ui),
    note: |app, _| app.tools.object_panel.selected.map(|(kind, id)| title(kind, id)).unwrap_or_default(),
    footers: &[Panel::Object],
    footer: |app, ui, _| footer(app, ui),
    frame: |app, _| frame(app),
    on_map,
    on_world: |app, _| app.tools.object_panel = State::default(),
    is_busy: |app| app.tools.object_panel.details_reading.is_running() || app.tools.object_panel.picking.is_running(),
    ..Tool::NONE
};

/// How long the pointer of a guest must stay where it is before the name there is asked for.
const REST: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct State {
    pub selected: Option<(Kind, i64)>,
    /// Of the selected object, or of the one before while it is being read.
    pub details: Option<Details>,
    /// The map is to show the object being read.
    goes_there: bool,
    details_reading: Asked<ObjectDetails>,
    /// What was asked for last, even if it failed.
    read_for: Option<Wanted>,
    picking: Asked<Vec<NearShape>>,
    /// The click asked for the object below the selected one.
    goes_below: bool,
    /// The name under the pointer, and where it was looked for.
    pub pointed_name: String,
    name_reading: Asked<Vec<NearShape>>,
    name_read_at: Option<(Spot, Option<Revision>)>,
    /// Where the pointer of a guest is, and since when.
    rests_since: Option<((Spot, Option<Revision>), Instant)>,
}

impl App {
    /// Outlines an object on the map and describes it in the Object panel.
    pub fn select_object(&mut self, kind: Kind, id: i64) {
        self.tools.object_panel.selected = Some((kind, id));
        self.layouts[self.layout as usize].show(Panel::Object as usize);
    }

    /// The same, and the map goes there as soon as it is known where.
    pub fn show_object(&mut self, kind: Kind, id: i64) {
        self.select_object(kind, id);
        self.tools.object_panel.goes_there = true;
    }

    /// Shows this rectangle of the world, given by its north-west and south-east corners.
    pub fn go_to(&mut self, corners: [Spot; 2]) {
        if let Some(view) = self.world.as_mut().and_then(|world| world.view.as_mut()) {
            view.fit(corners);
        }
    }

    fn ask_shapes_near(&self, view: &MapView, spot: Spot, is_for_name: bool) -> Asked<Vec<NearShape>> {
        self.world.as_ref().map(|world| world.session.ask(FindNear { spot, zoom: view.zoom, at: world.past, is_for_name })).unwrap_or_default()
    }

    /// For a guest: a question at each move would fill the line of the host. The name that was there, or was asked for, is given up.
    fn is_pointer_resting(&mut self, ctx: &egui::Context, pointed: (Spot, Option<Revision>)) -> bool {
        let state = &mut self.tools.object_panel;
        let since = match state.rests_since.filter(|rest| rest.0 == pointed) {
            Some((_, since)) => since,
            None => {
                state.pointed_name.clear();
                (state.name_reading, state.name_read_at) = (Asked::default(), None);
                state.rests_since.insert((pointed, Instant::now())).1
            }
        };
        let left = REST.saturating_sub(since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
        }
        left.is_zero()
    }

    /// `near`: found for the view of a frame or two ago, which makes no difference.
    fn objects_among(&self, near: &[NearShape]) -> Vec<pick::Found> {
        let (Some(style), Some(view)) = (self.style(), self.world.as_ref().and_then(|world| world.view)) else { return Vec::new() };
        pick::hits(near, style, &view)
    }
}

fn on_map(app: &mut App, ui: &mut Ui, response: &Response, view: &MapView) {
    // in the Lore tab, the panels are for the notes
    let is_wanted = app.layout != Layout::Lore || app.layouts[app.layout as usize].state(Panel::Object as usize).open;
    if is_wanted && app.mode == Action::ModeInspect && response.clicked_by(PointerButton::Primary) && let Some(spot) = app.pointed {
        app.tools.object_panel.goes_below = ui.input(|input| input.modifiers.alt);
        app.tools.object_panel.picking = app.ask_shapes_near(view, spot, false);
    }
    let past = app.world.as_ref().and_then(|world| world.past);
    let pointed = app.pointed.map(|spot| (spot, past));
    if let Some(place) = pointed {
        let is_afar = app.is_guest();
        if app.tools.object_panel.name_read_at != pointed && !response.dragged() {
            let may_ask = if is_afar { app.is_pointer_resting(ui.ctx(), place) } else { !app.tools.object_panel.name_reading.is_running() };
            if may_ask {
                app.tools.object_panel.name_reading = app.ask_shapes_near(view, place.0, is_afar);
                app.tools.object_panel.name_read_at = pointed;
            }
        }
    } else {
        app.tools.object_panel.pointed_name.clear();
        app.tools.object_panel.name_read_at = None;
    }
    if let Some(details) = &app.tools.object_panel.details {
        details.outline.draw(&ui.painter_at(view.rect), view, crate::outline::SELECTED);
    }
}

fn frame(app: &mut App) {
    if let Some(near) = app.tools.object_panel.name_reading.finished() {
        // at each move of the pointer: the rules are only tried on what can answer
        let named: Vec<NearShape> = near.unwrap_or_default().into_iter().filter(|near| near.shape.tag("name").is_some()).collect();
        let name = app.objects_among(&named).into_iter().find_map(|found| found.name).unwrap_or_default();
        let state = &mut app.tools.object_panel;
        state.pointed_name = if state.name_read_at.is_some() { name } else { String::new() };
    }
    match app.tools.object_panel.picking.finished() {
        Some(Ok(near)) => {
            let found = app.objects_among(&near);
            let state = &mut app.tools.object_panel;
            let selected = state.selected.and_then(|selected| found.iter().position(|found| (found.kind, found.id) == selected));
            let next = selected.filter(|_| state.goes_below).map_or(0, |selected| (selected + 1) % found.len());
            match found.get(next) {
                Some(found) => app.select_object(found.kind, found.id),
                None => state.selected = None,
            }
        }
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    let state = &mut app.tools.object_panel;
    match state.details_reading.finished() {
        Some(Ok(read)) => state.details = state.read_for.map(|wanted| Details::new(wanted, read)),
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    let read = state.details.as_ref().filter(|details| state.goes_there && Some((details.wanted.kind, details.wanted.id)) == state.selected);
    if let Some(corners) = read.map(|details| details.outline.corners()) {
        state.goes_there = false;
        if let Some(corners) = corners {
            app.go_to(corners);
        }
    }
    let Some(world) = &app.world else { return };
    let state = &mut app.tools.object_panel;
    let wanted = state.selected.map(|(kind, id)| Wanted { kind, id, at: world.past, known: world.content.revision() });
    if wanted.is_none() {
        state.details = None;
        state.read_for = None;
    } else if wanted != state.read_for && !state.details_reading.is_running() {
        state.read_for = wanted;
        if let Some(Wanted { kind, id, at, .. }) = wanted {
            state.details_reading = world.session.ask(ReadObject { kind, id, at, most_places: world.most_places() });
        }
    }
}

// ---------------- the panel ----------------

fn panel(app: &mut App, ui: &mut Ui) {
    let Some(details) = &app.tools.object_panel.details else {
        return message(ui, tr!("Click an object on the map"));
    };
    let (mut selected, mut wanted_date, mut rule) = (None, None, None);
    let read = &details.read;
    match (&read.object, &read.changed) {
        (Some(object), Some(changed)) => {
            tag_table(ui, &object.tags);
            ui.add_space(4.0);
            if read.is_deleted {
                field(ui, tr!("Deleted"), &tr!("{date}, by {user}", date = timeline::date_text(changed.at), user = changed.user_name), theme::ERROR);
            } else {
                field(ui, tr!("Last change"), &tr!("{date}, by {user}", date = timeline::date_text(changed.at), user = changed.user_name), theme::TEXT);
            }
            field(ui, tr!("Changeset"), &changed.changeset.to_string(), theme::TEXT);
            field(ui, tr!("Version"), &object.number.to_string(), theme::TEXT);
            match read.extent {
                Some(Extent::At(spot)) => {
                    let (lat, lon) = lat_lon(spot);
                    field(ui, tr!("Position"), &format!("{lat:.6}, {lon:.6}"), theme::TEXT);
                }
                Some(Extent::Length(metres)) => field(ui, tr!("Length"), &measure::distance_text(metres), theme::TEXT),
                Some(Extent::Area(square_metres)) => field(ui, tr!("Surface area"), &measure::area_text(square_metres), theme::TEXT),
                None => {}
            }
            drawn_by(app, ui, details, &mut rule);
            ui.add_space(4.0);
        }
        _ => message(ui, tr!("Not there yet at this date")),
    }
    if !read.parents.is_empty() {
        section(ui, tr!("Belongs to"), &read.parents.len().to_string(), |ui| {
            for parent in &read.parents {
                let icon = kind_icon(parent.kind);
                let number = title(parent.kind, parent.id);
                let note = if parent.role.is_empty() { &number } else { &parent.role };
                if list_row(ui, false, Some(icon), parent.name.as_deref().unwrap_or(&number), note).on_hover_text(&number).clicked() {
                    selected = Some((parent.kind, parent.id));
                }
            }
        });
    }
    if !read.versions.is_empty() {
        section(ui, tr!("Versions"), &read.versions.len().to_string(), |ui| {
            let past = details.wanted.at.unwrap_or(Revision::MAX);
            let shown = read.versions.iter().find(|version| version.revision <= past).map(|version| version.number);
            for (version, changes) in read.versions.iter().zip(&details.changes) {
                if version_row(ui, version, changes, shown == Some(version.number)).clicked() {
                    // the last upload is the present
                    wanted_date = Some(Some(version.revision).filter(|&revision| revision < details.wanted.known));
                }
            }
        });
    }
    if let Some((kind, id)) = selected {
        app.select_object(kind, id);
    }
    if let Some(id) = rule {
        app.select_rule(&id);
    }
    if let Some(revision) = wanted_date {
        app.show_past(revision);
    }
}

fn version_row(ui: &mut Ui, version: &VersionMade, changes: &[String], is_shown: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let fill = if is_shown { theme::SEL_BG } else if response.hovered() { theme::HOVER } else { egui::Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 0.0, fill);
    let (text, weak) = if is_shown { (theme::SEL_TEXT, theme::SEL_NOTE) } else { (theme::TEXT, theme::WEAK) };
    let note = ui.painter().layout_no_wrap(format!("{}, {}", timeline::day_text(version.made.at), version.made.user_name), body_font(), weak);
    let note_left = rect.right() - 8.0 - note.size().x;
    ui.painter().galley(pos2(note_left, rect.center().y - note.size().y / 2.0), note, weak);
    let number = fit_text(ui, pos2(rect.left() + 8.0, rect.center().y), &version.number.to_string(), body_font(), text, 60.0);
    let left = number.right() + 8.0;
    fit_text(ui, pos2(left, rect.center().y), &changes.join(", "), body_font(), text, note_left - left - 8.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_shown, changes.join(", ")));
    let made = tr!("{date}, by {user}", date = timeline::date_text(version.made.at), user = version.made.user_name);
    response.on_hover_text(format!("{made}\n{}", changes.join("\n")))
}

/// The rules that draw it at the zoom of the map; a click opens one.
fn drawn_by(app: &App, ui: &mut Ui, details: &Details, clicked: &mut Option<String>) {
    let (Some(world), Some(style)) = (&app.world, app.style()) else { return };
    let level = world.view.map_or(store::LAST_ZOOM, |view| view.level());
    let rules = details.read.shape.as_ref().map(|shape| style.rules_for(shape, level)).unwrap_or_default();
    if rules.is_empty() {
        let text = if details.read.shape.is_some() { tr!("nothing at this zoom") } else { tr!("nothing") };
        return field(ui, tr!("Drawn by"), text, theme::TEXT);
    }
    for (i, rule) in rules.into_iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
        if i == 0 {
            fit_text(ui, pos2(rect.left() + 8.0, rect.center().y), tr!("Drawn by"), body_font(), theme::WEAK, 86.0);
        }
        // those built in for what the style does not know cannot be changed
        let is_in_style = style.rules().iter().any(|own| own.id == rule.id);
        let text = fit_text(ui, pos2(rect.left() + 100.0, rect.center().y), rule_name(&rule.name), body_font(), if is_in_style { theme::LINK } else { theme::TEXT }, rect.width() - 108.0);
        if is_in_style {
            if response.hovered() {
                ui.painter().hline(text.x_range(), text.bottom(), Stroke::new(1.0_f32, theme::LINK));
            }
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, rule_name(&rule.name)));
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *clicked = Some(rule.id.clone());
            }
        }
    }
}

fn footer(app: &mut App, ui: &mut Ui) {
    let selected = app.tools.object_panel.selected;
    for (editor, label) in [(Editor::Rosm, tr!("Edit in rosm")), (Editor::Josm, tr!("Edit in JOSM"))] {
        if dialog::button(ui, label, ButtonKind::Plain, selected.is_some()).clicked() {
            app.edit_in(&ui.ctx().clone(), editor, selected);
        }
    }
    let corners = app.tools.object_panel.details.as_ref().and_then(|details| details.outline.corners());
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let tooltip = format!("{}\n{}", tr!("Copy Link"), tr!("The address of this place on the server's map"));
        let link = icons::button(ui, 24.0, icon!("copy"), &tooltip, corners.is_some(), false);
        if link.clicked() && let Some([min, max]) = corners {
            let (lat, lon) = lat_lon([(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0]);
            let mut view = app.world.as_ref().and_then(|world| world.view).unwrap_or(MapView::whole_world(app.map_rect));
            view.fit([min, max]);
            // the usual one when it is stopped
            let address = app.server_address().unwrap_or_else(|| format!("http://127.0.0.1:{}", server::Options::default().port));
            ui.ctx().copy_text(format!("{}/#{}/{lat:.6}/{lon:.6}", address.trim_end_matches('/'), view.level()));
            app.status = Some((tr!("Link copied").into(), false));
        }
    });
}

/// Keys and values, on lines across the panel.
fn tag_table(ui: &mut Ui, tags: &store::Tags) {
    if tags.is_empty() {
        return message(ui, tr!("No tags"));
    }
    let line = Stroke::new(1.0_f32, theme::BORDER);
    let head = (tr!("Key").to_string(), tr!("Value").to_string());
    for (i, (key, value)) in std::iter::once(&head).chain(tags).enumerate() {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 23.0), Sense::hover());
        let middle = rect.left() + rect.width() * 0.375;
        let colour = if i == 0 { theme::WEAK } else { theme::TEXT };
        fit_text(ui, pos2(rect.left() + 8.0, rect.center().y), key, body_font(), colour, middle - rect.left() - 14.0);
        fit_text(ui, pos2(middle + 8.0, rect.center().y), value, body_font(), colour, rect.right() - middle - 14.0);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, line);
        ui.painter().vline(middle, rect.y_range(), line);
        if i > 0 {
            response.on_hover_text(format!("{key}={value}"));
        }
    }
}

/// A name and what it is worth.
fn field(ui: &mut Ui, label: &str, value: &str, colour: egui::Color32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    fit_text(ui, pos2(rect.left() + 8.0, rect.center().y), label, body_font(), theme::WEAK, 86.0);
    fit_text(ui, pos2(rect.left() + 100.0, rect.center().y), value, body_font(), colour, rect.width() - 108.0);
    response.on_hover_text(value);
}

/// A part of a panel that folds.
pub fn section(ui: &mut Ui, name: &str, note: &str, add: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(("section", name));
    let mut is_open = ui.data(|data| data.get_temp(id)).unwrap_or(true);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    if response.clicked() {
        is_open = !is_open;
        ui.data_mut(|data| data.insert_temp(id, is_open));
    }
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::HOVER);
    }
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::BORDER));
    let caret = if is_open { icon!("chevron-down") } else { icon!("chevron-right") };
    icons::paint(ui, caret, pos2(rect.left() + 11.0, rect.center().y), 12.0, theme::WEAK);
    fit_text(ui, pos2(rect.left() + 21.0, rect.center().y), name, body_font(), theme::TEXT, rect.width() - 80.0);
    ui.painter().text(rect.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, note, body_font(), theme::WEAK);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, name));
    if is_open {
        add(ui);
    }
}
