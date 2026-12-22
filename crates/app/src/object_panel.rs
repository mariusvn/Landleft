//! Inspect, and the Object panel.

use crate::action::Action;
use crate::app::App;
use crate::object::{self, title, Details, Extent, Version, Wanted};
use crate::panels::{Layout, Panel};
use crate::pick::{self, Found};
use crate::reading::Reading;
use crate::tool::Tool;
use crate::view::{lat_lon, MapView, Spot};
use crate::{measure, timeline};
use egui::{pos2, vec2, PointerButton, Response, Sense, Stroke, Ui};
use i18n::tr;
use store::{Kind, Revision};
use ui::dialog::{self, ButtonKind};
use ui::icons::icon;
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
    frame,
    on_map,
    on_world: |app, _| app.tools.object_panel = State::default(),
    is_busy: |app| app.tools.object_panel.details_reading.is_running() || app.tools.object_panel.picking.is_running(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    pub selected: Option<(Kind, i64)>,
    /// Of the selected object, or of the one before while it is being read.
    pub details: Option<Details>,
    details_reading: Reading<store::Result<Details>>,
    /// What was read last, even if it failed.
    read_for: Option<Wanted>,
    picking: Reading<store::Result<Vec<Found>>>,
    /// The click asked for the object below the selected one.
    goes_below: bool,
    /// The name under the pointer, and where it was looked for.
    pub pointed_name: String,
    name_reading: Reading<store::Result<Vec<Found>>>,
    name_read_at: Option<(Spot, Option<Revision>)>,
}

impl App {
    /// Outlines an object on the map and describes it in the Object panel.
    pub fn select_object(&mut self, kind: Kind, id: i64) {
        self.tools.object_panel.selected = Some((kind, id));
        self.layouts[self.layout as usize].show(Panel::Object as usize);
    }

    /// Shows this rectangle of the world, given by its north-west and south-east corners.
    pub fn go_to(&mut self, corners: [Spot; 2]) {
        if let Some(view) = self.world.as_mut().and_then(|world| world.view.as_mut()) {
            view.fit(corners);
        }
    }

    /// Looks for the objects under a spot, on another thread.
    fn read_objects_at(&self, ctx: &egui::Context, view: MapView, spot: Spot) -> Reading<store::Result<Vec<Found>>> {
        let Some(world) = &self.world else { return Reading::default() };
        let (file, tiles, past) = (world.world.clone(), world.tiles.clone(), world.past);
        Reading::start(ctx, move || {
            let style = tiles.styles().first().and_then(|(address, _)| tiles.style(address)).unwrap_or_default();
            pick::objects_at(&*file.read()?, &style, &view, spot, past)
        })
    }
}

fn on_map(app: &mut App, ui: &mut Ui, response: &Response, view: &MapView) {
    let ctx = ui.ctx().clone();
    if app.mode == Action::ModeInspect && response.clicked_by(PointerButton::Primary) && let Some(spot) = app.pointed {
        app.tools.object_panel.goes_below = ui.input(|input| input.modifiers.alt);
        app.tools.object_panel.picking = app.read_objects_at(&ctx, *view, spot);
    }
    let past = app.world.as_ref().and_then(|world| world.past);
    let pointed = app.pointed.map(|spot| (spot, past));
    if pointed.is_none() {
        app.tools.object_panel.pointed_name.clear();
        app.tools.object_panel.name_read_at = None;
    } else if app.tools.object_panel.name_read_at != pointed && !app.tools.object_panel.name_reading.is_running() && !response.dragged() {
        app.tools.object_panel.name_reading = app.read_objects_at(&ctx, *view, pointed.unwrap_or_default().0);
        app.tools.object_panel.name_read_at = pointed;
    }
    if let Some(details) = &app.tools.object_panel.details {
        details.outline.draw(&ui.painter_at(view.rect), view, theme::ACCENT);
    }
}

fn frame(app: &mut App, ctx: &egui::Context) {
    let state = &mut app.tools.object_panel;
    if let Some(found) = state.name_reading.finished() {
        let name = found.ok().and_then(|found| found.into_iter().find_map(|found| found.name)).unwrap_or_default();
        state.pointed_name = if state.name_read_at.is_some() { name } else { String::new() };
    }
    match state.picking.finished() {
        Some(Ok(found)) => {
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
    let Some(world) = &app.world else { return };
    let state = &mut app.tools.object_panel;
    match state.details_reading.finished() {
        Some(Ok(details)) => state.details = Some(details),
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    let known = world.content.uploads.last().map_or(0, |upload| upload.0);
    let wanted = state.selected.map(|(kind, id)| Wanted { kind, id, at: world.past, known });
    if wanted.is_none() {
        state.details = None;
        state.read_for = None;
    } else if wanted != state.read_for && !state.details_reading.is_running() {
        state.read_for = wanted;
        if let Some(wanted) = wanted {
            let file = world.world.clone();
            state.details_reading = Reading::start(ctx, move || object::read(&*file.read()?, wanted));
        }
    }
}

// ---------------- the panel ----------------

fn panel(app: &mut App, ui: &mut Ui) {
    let Some(details) = &app.tools.object_panel.details else {
        return message(ui, tr!("Click an object on the map"));
    };
    let (mut selected, mut wanted_date) = (None, None);
    match (&details.object, &details.changed) {
        (Some(object), Some(changed)) => {
            tag_table(ui, &object.tags);
            ui.add_space(4.0);
            if details.is_deleted {
                field(ui, tr!("Deleted"), &tr!("{date}, by {user}", date = timeline::date_text(changed.at), user = changed.user_name), theme::ERROR);
            } else {
                field(ui, tr!("Last change"), &tr!("{date}, by {user}", date = timeline::date_text(changed.at), user = changed.user_name), theme::TEXT);
            }
            field(ui, tr!("Changeset"), &changed.changeset.to_string(), theme::TEXT);
            field(ui, tr!("Version"), &object.version.to_string(), theme::TEXT);
            match details.extent {
                Some(Extent::At(spot)) => {
                    let (lat, lon) = lat_lon(spot);
                    field(ui, tr!("Position"), &format!("{lat:.6}, {lon:.6}"), theme::TEXT);
                }
                Some(Extent::Length(metres)) => field(ui, tr!("Length"), &measure::distance_text(metres), theme::TEXT),
                Some(Extent::Area(square_metres)) => field(ui, tr!("Surface area"), &measure::area_text(square_metres), theme::TEXT),
                None => {}
            }
            field(ui, tr!("Drawn by"), &drawn_by(app, details), theme::TEXT);
            ui.add_space(4.0);
        }
        _ => message(ui, tr!("Not there yet at this date")),
    }
    if !details.parents.is_empty() {
        section(ui, tr!("Belongs to"), &details.parents.len().to_string(), |ui| {
            for parent in &details.parents {
                let icon = if parent.kind == Kind::Way { icon!("way") } else { icon!("relation") };
                let number = title(parent.kind, parent.id);
                let note = if parent.role.is_empty() { &number } else { &parent.role };
                if list_row(ui, false, Some(icon), &parent.name, note).on_hover_text(&number).clicked() {
                    selected = Some((parent.kind, parent.id));
                }
            }
        });
    }
    if !details.versions.is_empty() {
        section(ui, tr!("Versions"), &details.versions.len().to_string(), |ui| {
            let past = details.wanted.at.unwrap_or(Revision::MAX);
            let shown = details.versions.iter().find(|version| version.revision <= past).map(|version| version.number);
            for version in &details.versions {
                if version_row(ui, version, shown == Some(version.number)).clicked() {
                    // the last upload is the present
                    wanted_date = Some(Some(version.revision).filter(|&revision| revision < details.wanted.known));
                }
            }
        });
    }
    if let Some((kind, id)) = selected {
        app.select_object(kind, id);
    }
    if let Some(revision) = wanted_date {
        app.show_past(revision);
    }
}

fn version_row(ui: &mut Ui, version: &Version, is_shown: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let fill = if is_shown { theme::SEL_BG } else if response.hovered() { theme::HOVER } else { egui::Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 0.0, fill);
    let (text, weak) = if is_shown { (theme::SEL_TEXT, theme::SEL_NOTE) } else { (theme::TEXT, theme::WEAK) };
    let note = ui.painter().layout_no_wrap(format!("{}, {}", timeline::day_text(version.made.at), version.made.user_name), body_font(), weak);
    let note_left = rect.right() - 8.0 - note.size().x;
    ui.painter().galley(pos2(note_left, rect.center().y - note.size().y / 2.0), note, weak);
    let number = fit_text(ui, pos2(rect.left() + 8.0, rect.center().y), &version.number.to_string(), body_font(), text, 60.0);
    let left = number.right() + 8.0;
    fit_text(ui, pos2(left, rect.center().y), &version.changes.join(", "), body_font(), text, note_left - left - 8.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_shown, version.changes.join(", ")));
    let made = tr!("{date}, by {user}", date = timeline::date_text(version.made.at), user = version.made.user_name);
    response.on_hover_text(format!("{made}\n{}", version.changes.join("\n")))
}

/// The rules that draw it at the zoom of the map, by name.
fn drawn_by(app: &App, details: &Details) -> String {
    let (Some(world), Some(shape)) = (&app.world, &details.shape) else { return tr!("nothing").into() };
    let level = world.view.map_or(store::LAST_ZOOM, |view| view.level());
    let style = world.tiles.styles().first().and_then(|(address, _)| world.tiles.style(address)).unwrap_or_default();
    let names: Vec<&str> = style.rules_for(shape, level).into_iter().map(|rule| rule.name.as_str()).collect();
    if names.is_empty() { tr!("nothing at this zoom").into() } else { names.join(", ") }
}

fn footer(app: &mut App, ui: &mut Ui) {
    let corners = app.tools.object_panel.details.as_ref().and_then(|details| details.outline.corners());
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let link = dialog::button(ui, tr!("Copy Link"), ButtonKind::Plain, corners.is_some()).on_hover_text(tr!("The address of this place on the server's map"));
        if link.clicked() && let Some([min, max]) = corners {
            let (lat, lon) = lat_lon([(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0]);
            let mut view = app.world.as_ref().and_then(|world| world.view).unwrap_or(MapView::whole_world(app.map_rect));
            view.fit([min, max]);
            // the usual address of a server that is stopped
            ui.ctx().copy_text(format!("http://127.0.0.1:8080/#{}/{lat:.6}/{lon:.6}", view.level()));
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
    ui::icons::paint(ui, caret, pos2(rect.left() + 11.0, rect.center().y), 12.0, theme::WEAK);
    fit_text(ui, pos2(rect.left() + 21.0, rect.center().y), name, body_font(), theme::TEXT, rect.width() - 80.0);
    ui.painter().text(rect.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, note, body_font(), theme::WEAK);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, is_open, name));
    if is_open {
        add(ui);
    }
}
