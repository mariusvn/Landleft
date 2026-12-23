//! Search, on the map and in the lore; Go to Coordinates, Copy Coordinates.

use crate::action::Action;
use crate::app::App;
use crate::find::{self, Hit, Names, Query, MOST_HITS};
use crate::lore::{note_icon, property_name, property_text, row_colours, CLOSE_ZOOM};
use crate::open_world::OpenWorld;
use crate::reading::Reading;
use crate::tool::Tool;
use crate::view::{from_place, lat_lon, Spot};
use egui::{Context, Key, Modifiers, Ui};
use i18n::tr;
use session::{Asked, FindLore, MOST_LORE_HITS};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use store::{Kind, LoreFound, LoreHit};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::{self, icon};
use ui::panels::{body_font, fit_text, list_row, message};
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::Search, Action::GoToCoordinates, Action::CopyCoordinates],
    run,
    frame,
    on_world: |app, _| app.tools.search = State::default(),
    is_busy: |app| app.tools.search.open.as_ref().is_some_and(|open| open.reading.is_running() || open.lore_asked.is_running() || open.found_for != open.query()),
    ..Tool::NONE
};

const WIDTH: f32 = 340.0;

#[derive(Default)]
pub struct State {
    open: Option<Open>,
    /// Read at the first search.
    names: Arc<Mutex<Names>>,
    /// What is typed in Go to Coordinates.
    coordinates: Option<String>,
}

impl State {
    pub fn is_closed(&self) -> bool {
        self.open.is_none()
    }
}

/// The view, and the selected object.
type Start = (Option<(Spot, f64)>, Option<(Kind, i64)>);

struct Open {
    text: String,
    /// Where Escape comes back.
    start: Start,
    reading: Reading<store::Result<Vec<Hit>>>,
    is_cancelled: Arc<AtomicBool>,
    /// What `hits` answers, or what is being read.
    found_for: Option<Query>,
    lore_asked: Asked<Vec<LoreHit>>,
    lore: Vec<LoreHit>,
    /// What was found on the map.
    on_map: Vec<Hit>,
    /// Both, as they are shown.
    hits: Vec<Hit>,
    selected: Option<usize>,
}

impl Open {
    fn query(&self) -> Option<Query> {
        Query::parse(&self.text)
    }

    /// The lore that has this name, the map, then the lore that speaks of it. What was chosen stays chosen: the two come one after the
    /// other.
    fn gather(&mut self) {
        let chosen = self.selected.and_then(|at| self.hits.get(at).cloned());
        let (named, speaking): (Vec<&LoreHit>, Vec<&LoreHit>) = self.lore.iter().partition(|hit| hit.found == LoreFound::Name);
        let in_lore = |hits: Vec<&LoreHit>| hits.into_iter().cloned().map(Hit::Lore).collect::<Vec<_>>();
        self.hits = in_lore(named).into_iter().chain(self.on_map.iter().cloned()).chain(in_lore(speaking)).collect();
        self.selected = chosen.and_then(|chosen| self.hits.iter().position(|hit| *hit == chosen));
    }
}

/// A search that nobody waits for any more stops by itself.
impl Drop for Open {
    fn drop(&mut self) {
        self.is_cancelled.store(true, Ordering::Relaxed);
    }
}

fn run(app: &mut App, ctx: &Context, action: Action) {
    let place = app.world.as_ref().and_then(|world| world.view).map(|view| (view.center, view.zoom));
    match action {
        Action::Search => {
            if app.tools.search.open.is_none() {
                app.search_for(String::new());
            }
        }
        Action::GoToCoordinates => app.tools.search.coordinates = Some(String::new()),
        _ => {
            if let Some(spot) = app.pointed.or(place.map(|place| place.0)) {
                let (lat, lon) = lat_lon(spot);
                let text = format!("{lat:.6}, {lon:.6}");
                app.status = Some((tr!("Copied: {text}", text = text), false));
                ctx.copy_text(text);
            }
        }
    }
}

impl App {
    /// Opens Search with a line already typed.
    pub fn search_for(&mut self, text: String) {
        let place = self.world.as_ref().and_then(|world| world.view).map(|view| (view.center, view.zoom));
        let start = (place, self.tools.object_panel.selected);
        self.tools.search.open = Some(Open { text, start, reading: Reading::default(), is_cancelled: Arc::default(), found_for: None, lore_asked: Asked::default(), lore: vec![], on_map: vec![], hits: vec![], selected: None });
    }

    /// Puts a spot in the middle of the map; None: at the present zoom.
    fn look_at(&mut self, spot: Spot, zoom: Option<f64>) {
        if let Some(view) = self.world.as_mut().and_then(|world| world.view.as_mut()) {
            view.center = spot;
            view.zoom = zoom.unwrap_or(view.zoom);
        }
    }

    fn show_hit(&mut self, hit: &Hit) {
        match hit {
            &Hit::Place(spot, zoom) => self.look_at(spot, zoom),
            &Hit::Object { kind, id, .. } => self.show_object(kind, id),
            Hit::Lore(hit) => {
                self.open_lore(hit.thing.note, hit.thing.document);
                if let Some(note) = &hit.note {
                    let zoom = self.world.as_ref().and_then(|world| world.view).map(|view| view.zoom.max(CLOSE_ZOOM));
                    self.look_at(store::project(note.lat, note.lon).map(from_place), zoom);
                }
            }
        }
    }
}

fn frame(app: &mut App, ctx: &Context) {
    go_to_coordinates(app, ctx);
    // out of the way of what a result does to the program
    let Some(mut open) = app.tools.search.open.take() else { return };
    let keys = [Key::ArrowDown, Key::ArrowUp, Key::Enter, Key::Escape];
    let [down, up, enter, escape] = keys.map(|key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key)));
    if escape {
        if let Some((spot, zoom)) = open.start.0 {
            app.look_at(spot, Some(zoom));
        }
        app.tools.object_panel.selected = open.start.1;
        return;
    }
    if let Some(world) = &app.world {
        search(&mut open, world, app.tools.search.names.clone(), ctx);
    }
    match open.reading.finished() {
        Some(Ok(hits)) => {
            open.on_map = hits;
            open.gather();
        }
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    match open.lore_asked.finished() {
        Some(Ok(hits)) => {
            open.lore = hits;
            open.gather();
        }
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    if open.found_for != open.query() && !open.reading.is_running() && !open.lore_asked.is_running() {
        ctx.request_repaint();
    }
    let last = open.hits.len().checked_sub(1);
    let moved = match open.selected {
        None if down || enter => last.map(|_| 0),
        Some(selected) if down => last.map(|last| (selected + 1).min(last)),
        Some(selected) if up => Some(selected.saturating_sub(1)),
        selected => selected,
    };
    let is_moved = moved != open.selected;
    let clicked = show(app, ctx, &mut open, is_moved);
    let chosen = clicked.or(moved);
    if let Some(chosen) = chosen.filter(|_| chosen != open.selected) {
        app.show_hit(&open.hits[chosen]);
    }
    open.selected = chosen;
    let is_closed = enter && chosen.is_some();
    if !is_closed && app.world.is_some() {
        app.tools.search.open = Some(open);
    }
}

/// Starts looking for what is typed, once the thread that looked for something else is done.
fn search(open: &mut Open, world: &OpenWorld, names: Arc<Mutex<Names>>, ctx: &Context) {
    let query = open.query();
    if query == open.found_for {
        return;
    }
    if open.reading.is_running() {
        // the names, once read, serve every search
        if !matches!(open.found_for, Some(Query::Name(_))) {
            open.is_cancelled.store(true, Ordering::Relaxed);
        }
        return;
    }
    // the lore cannot be told to stop: one at a time
    if open.lore_asked.is_running() {
        return;
    }
    open.found_for = query.clone();
    (open.selected, open.lore_asked) = (None, Asked::default());
    match &query {
        Some(Query::Name(text)) => open.lore_asked = world.session.ask(FindLore { text: text.clone() }),
        _ => open.lore.clear(),
    }
    let Some(query) = query else {
        open.on_map.clear();
        return open.gather();
    };
    let (world, centre) = (world.world.clone(), world.view.map_or([0.5; 2], |view| view.center));
    open.is_cancelled = Arc::default();
    let is_cancelled = open.is_cancelled.clone();
    open.reading = Reading::start(ctx, move || {
        let start = std::time::Instant::now();
        let found = find::find(&world, &mut names.lock().unwrap_or_else(PoisonError::into_inner), &query, centre, &is_cancelled);
        log::debug!("{query:?}: {:?} found in {:.1?}", found.as_ref().map(Vec::len), start.elapsed());
        found
    });
}

/// The field and what was found, on the left of the map. Returns the line clicked.
fn show(app: &App, ctx: &Context, open: &mut Open, scrolls: bool) -> Option<usize> {
    let mut clicked = None;
    let area = egui::Area::new("search".into()).order(egui::Order::Foreground).fixed_pos(app.map_rect.min + egui::vec2(10.0, 10.0));
    area.show(ctx, |ui| {
        dialog::frame().show(ui, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 22.0), egui::Sense::hover());
                    icons::paint(ui, icon!("search"), icon_rect.center(), 16.0, theme::WEAK);
                    let field = egui::TextEdit::singleline(&mut open.text).hint_text(tr!("Name, coordinates, way 123, key=value")).frame(egui::Frame::NONE).desired_width(f32::INFINITY);
                    ui.add(field).request_focus();
                });
            });
            if open.found_for.is_none() {
                return;
            }
            ui.separator();
            let height = (app.map_rect.height() - 110.0).max(72.0);
            egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(height).min_scrolled_height(height).show(ui, |ui| {
                for (i, hit) in open.hits.iter().enumerate() {
                    let row = match hit {
                        Hit::Place(spot, _) => {
                            let (lat, lon) = lat_lon(*spot);
                            list_row(ui, open.selected == Some(i), Some(icon!("pin")), &format!("{lat:.6}, {lon:.6}"), tr!("Go there"))
                        }
                        Hit::Object { kind, name, note, .. } => list_row(ui, open.selected == Some(i), Some(kind_icon(*kind)), name, note),
                        Hit::Lore(hit) => lore_row(ui, open.selected == Some(i), hit),
                    };
                    if row.clicked() {
                        clicked = Some(i);
                    }
                    if scrolls && open.selected == Some(i) {
                        row.scroll_to_me(None);
                    }
                }
                footer(ui, open);
            });
        });
    });
    clicked
}

fn footer(ui: &mut Ui, open: &Open) {
    if open.reading.is_running() || open.lore_asked.is_running() {
        message(ui, tr!("Searching…"));
    } else if open.hits.is_empty() {
        message(ui, tr!("Nothing found"));
    } else if open.on_map.len() == MOST_HITS || open.lore.len() == MOST_LORE_HITS {
        message(ui, &tr!("Only the first {count} are shown", count = open.hits.len()));
    }
}

/// A note or a document; under its name, the words that were found if they are not in it.
fn lore_row(ui: &mut Ui, is_selected: bool, hit: &LoreHit) -> egui::Response {
    let icon = match (&hit.note, hit.thing.document) {
        (Some(note), None) => note_icon(&note.kind),
        _ => icon!("list"),
    };
    let name = match (&hit.note, hit.thing.document) {
        (Some(note), Some(_)) => format!("{}: {}", note.name, hit.thing.name),
        _ => hit.thing.name.clone(),
    };
    let under = match &hit.found {
        LoreFound::Name => {
            let what = hit.note.as_ref().filter(|_| hit.thing.document.is_none()).map_or(tr!("Document"), |note| i18n::translate(store::lore_kind(&note.kind).name));
            return list_row(ui, is_selected, Some(icon), &name, what);
        }
        LoreFound::Property(word, value) => format!("{}: {}", property_name(word), property_text(word, value)),
        LoreFound::Text(words) => words.clone(),
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::click());
    let (background, text, told) = row_colours(is_selected, response.hovered());
    ui.painter().rect_filled(rect, 0.0, background);
    icons::paint(ui, icon, rect.left_top() + egui::vec2(15.0, 12.0), 14.0, if is_selected { theme::SEL_ICON } else { theme::ICON });
    fit_text(ui, rect.left_top() + egui::vec2(30.0, 11.0), &name, body_font(), text, rect.width() - 38.0);
    fit_text(ui, rect.left_top() + egui::vec2(30.0, 27.0), &under, body_font(), told, rect.width() - 38.0);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_selected, &name));
    response
}

pub fn kind_icon(kind: Kind) -> egui::ImageSource<'static> {
    match kind {
        Kind::Node => icon!("poi"),
        Kind::Way => icon!("way"),
        Kind::Relation => icon!("relation"),
    }
}

fn go_to_coordinates(app: &mut App, ctx: &Context) {
    let Some(mut text) = app.tools.search.coordinates.take() else { return };
    let place = find::place(text.trim());
    let (clicked, x_clicked) = dialog::modal(ctx, "coordinates", 340.0, DialogHeader::new(tr!("Go to Coordinates")), |ui| {
        dialog::body(ui, |ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut text).hint_text("43.413029, 3.713465").desired_width(f32::INFINITY));
            field.request_focus();
            if place.is_none() && !text.trim().is_empty() {
                dialog::mark_invalid(ui, &field);
            }
            dialog::hint(ui, tr!("Latitude then longitude, or the address of a map"));
        });
        dialog::footer(ui, |ui| {
            let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
            (cancelled, dialog::button(ui, tr!("Go There"), ButtonKind::Primary, place.is_some()).clicked())
        })
    });
    let (cancelled, accepted) = clicked;
    if cancelled || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
        return;
    }
    match place.filter(|_| accepted || ctx.input(|input| input.key_pressed(Key::Enter))) {
        Some((spot, zoom)) => app.look_at(spot, zoom),
        None => app.tools.search.coordinates = Some(text),
    }
}
