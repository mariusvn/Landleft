//! Export: what, where, for what. Also the Area mode, whose rectangle is one of the places.
//!
//! A kind of export is one file, a `Kind` in `KINDS`: its formats, its own rows in the dialog, its estimate and its run. The
//! dialog and the command line both give it an `Order`.

mod data;
pub mod task;
mod tiles;

use crate::action::Action;
use crate::app::App;
use crate::tool::Tool;
use crate::view::{self, MapView, Spot};
use egui::{Context, Key, PointerButton, Pos2, Rect, Response, Stroke, StrokeKind, Ui};
use i18n::tr;
use map::{Icons, Style};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::{ChangesetFilter, Frame, World};
use task::{Estimating, Task};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;
use ui::theme;

/// An answer to "What".
pub struct Kind {
    /// On the command line.
    pub word: &'static str,
    pub label: fn() -> &'static str,
    /// The answers to "For what".
    pub formats: &'static [Format],
    /// Its own rows in the dialog, a grid of two columns.
    pub rows: fn(&mut App, &mut Ui),
    /// Tells what it knows as soon as it knows it, then better and better; stops when told false.
    pub estimate: fn(&Order, &mut dyn FnMut(Estimate) -> bool) -> Result<(), String>,
    /// Makes this file or folder, which does not exist, and gives a line for the status bar. What a failure leaves is taken away by
    /// `deliver`. The progress goes from 0 to 1, and stops everything with false.
    pub run: Run,
}

type Run = fn(&Order, &Path, &mut dyn FnMut(f32) -> bool) -> Result<String, String>;

pub struct Format {
    pub label: fn() -> &'static str,
    /// Of its file. None: it is a folder.
    pub extension: Option<&'static str>,
}

pub static KINDS: [Kind; 3] = [tiles::KIND, tiles::VECTOR_KIND, data::KIND];

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Estimate {
    pub tiles: Option<u64>,
    pub bytes: Option<f64>,
    pub seconds: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    World,
    Visible,
    Drawn,
}

/// What is remembered from one export to the next.
#[derive(Clone, PartialEq, Debug)]
pub struct Choices {
    /// In `KINDS`.
    pub kind: usize,
    /// In `Kind::formats`.
    pub format: usize,
    pub place: Place,
    pub first_zoom: u8,
    pub last_zoom: u8,
    /// 2: twice as many pixels, for fine screens.
    pub scale: u32,
    /// Of OSM data: invented tags become the ones they are similar to.
    pub is_translated: bool,
    /// Of OSM data: coastlines get the land on their left.
    pub is_coast_oriented: bool,
    /// Of vector tiles: in the layers of Shortbread.
    pub is_shortbread: bool,
}

impl Default for Choices {
    fn default() -> Choices {
        Choices { kind: 0, format: 0, place: Place::World, first_zoom: 0, last_zoom: 14, scale: 1, is_translated: false, is_coast_oriented: false, is_shortbread: false }
    }
}

impl Choices {
    pub fn kind(&self) -> &'static Kind {
        &KINDS[self.kind]
    }

    pub fn format(&self) -> &'static Format {
        &self.kind().formats[self.format]
    }

    fn to_setting(&self) -> String {
        let numbers = [self.kind as u32, self.format as u32, self.place as u32, self.first_zoom.into(), self.last_zoom.into(), self.scale, self.is_translated.into(), self.is_coast_oriented.into(), self.is_shortbread.into()];
        numbers.map(|number| number.to_string()).join(" ")
    }

    fn from_setting(setting: &str) -> Option<Choices> {
        let numbers: Vec<u8> = setting.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
        // the last ones were not there in older versions
        let &[kind, format, place, first_zoom, last_zoom, scale, is_translated, is_coast_oriented, ref later @ ..] = &numbers[..] else { return None };
        // a rectangle is not remembered
        let place = if place == Place::Visible as u8 { Place::Visible } else { Place::World };
        let choices = Choices { kind: kind.into(), format: format.into(), place, first_zoom, last_zoom, scale: scale.into(), is_translated: is_translated == 1, is_coast_oriented: is_coast_oriented == 1, is_shortbread: later == [1] };
        let is_known = KINDS.get(choices.kind).is_some_and(|kind| choices.format < kind.formats.len());
        (is_known && first_zoom <= last_zoom && last_zoom <= store::LAST_ZOOM && matches!(scale, 1 | 2)).then_some(choices)
    }
}

/// All that a kind needs to know.
#[derive(Clone)]
pub struct Order {
    pub world: Arc<World>,
    /// As it is published.
    pub style: Arc<Style>,
    pub icons: Icons,
    pub choices: Choices,
    /// None: the whole world.
    pub area: Option<Frame>,
    /// Whom the data must be credited to.
    pub credit: Option<String>,
}

impl Order {
    fn is_same(&self, other: &Order) -> bool {
        Arc::ptr_eq(&self.world, &other.world) && Arc::ptr_eq(&self.style, &other.style) && self.choices == other.choices && self.area == other.area && self.credit == other.credit
    }

    /// Around all that was ever changed when the whole world is asked for. Reads the world.
    pub fn frame(&self) -> Result<Frame, String> {
        if let Some(area) = self.area {
            return Ok(area);
        }
        let changesets = self.world.read().and_then(|snapshot| snapshot.changesets(&ChangesetFilter::default(), i64::MAX as usize)).map_err(in_words)?;
        let area = changesets.iter().filter_map(|changeset| changeset.area).reduce(store::Area::union);
        area.map(|area| frame_of(view::corners(area))).ok_or_else(|| tr!("Nothing here yet").into())
    }
}

pub fn frame_of(corners: [Spot; 2]) -> Frame {
    // `as` stops at the bounds of u32
    let [min, max] = corners.map(|corner| corner.map(|axis| (axis * 4_294_967_296.0) as u32));
    Frame { min, max }
}

pub fn in_words(e: store::Error) -> String {
    match e {
        store::Error::Cancelled => tr!("Export cancelled").into(),
        e => e.to_string(),
    }
}

/// Why nothing can be saved there. What is there already is only replaced if it is a file with the extension of the format.
fn problem_with(path: &Path, format: &Format) -> Option<String> {
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty());
    if path.file_name().is_none() {
        return Some(tr!("Choose where to save it").into());
    }
    if folder.is_some_and(|folder| !folder.is_dir()) {
        return Some(tr!("There is no folder {path}", path = folder.unwrap_or(path).display()));
    }
    match format.extension {
        Some(extension) if !path.to_string_lossy().to_lowercase().ends_with(&format!(".{extension}")) => Some(tr!("The name must end in .{extension}", extension = extension)),
        Some(_) => path.is_dir().then(|| tr!("{path} already exists", path = path.display())),
        None if path.is_dir() => std::fs::read_dir(path).map_or(true, |mut files| files.next().is_some()).then(|| tr!("The folder {path} is not empty", path = path.display())),
        None => path.exists().then(|| tr!("{path} already exists", path = path.display())),
    }
}

/// Written beside its place, taken away unless it could be put there.
struct Partial(PathBuf);

impl Partial {
    fn remove(&self) {
        let _ = if self.0.is_dir() { std::fs::remove_dir_all(&self.0) } else { std::fs::remove_file(&self.0) };
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Has something written beside `path`, which only appears, or is replaced, once all of it is there.
pub fn put_in_place<T>(path: &Path, write: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let partial = Partial(path.with_file_name(format!(".{}.partial", path.file_name().unwrap_or_default().to_string_lossy())));
    // of a run that was killed
    partial.remove();
    let written = write(&partial.0)?;
    if path.is_dir() {
        // `problem_with` found it empty, and this only works if it still is
        std::fs::remove_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    std::fs::rename(&partial.0, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(written)
}

/// Runs an order to its end.
pub fn deliver(order: &Order, path: &Path, progress: &mut dyn FnMut(f32) -> bool) -> Result<String, String> {
    if let Some(problem) = problem_with(path, order.choices.format()) {
        return Err(problem);
    }
    put_in_place(path, |partial| (order.choices.kind().run)(order, partial, progress))
}

pub fn size_text(bytes: f64) -> String {
    let number = |unit: f64| i18n::format_decimal(bytes / unit, usize::from(bytes / unit < 10.0));
    match bytes {
        ..1e6 => tr!("{size} KB", size = number(1e3)),
        ..1e9 => tr!("{size} MB", size = number(1e6)),
        _ => tr!("{size} GB", size = number(1e9)),
    }
}

pub fn time_text(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as i64;
    match minutes {
        ..1 => tr!("{count} s", count = seconds.ceil() as i64),
        1..60 => tr!("{count} min", count = minutes),
        _ => tr!("{hours} h {minutes} min", hours = i18n::group_digits(minutes / 60), minutes = minutes % 60),
    }
}

pub const TOOL: Tool = Tool {
    actions: &[Action::Export],
    run: |app, _, _| app.open_export(),
    unavailable: |app, _| match &app.world {
        None => Some(tr!("Open a world first")),
        // the running one can still be looked at
        Some(world) if world.content.is_empty && app.tools.export.task.is_none() => Some(tr!("Nothing here yet")),
        _ => None,
    },
    frame: |app, ctx| app.export_frame(ctx),
    on_map: |app, ui, response, view| app.area_mode(ui, response, view),
    on_world: |app, _| {
        let state = &mut app.tools.export;
        (state.open, state.area, state.estimating, state.style) = (false, None, None, 0);
    },
    is_busy: |app| app.tools.export.open && app.tools.export.estimating.as_ref().is_some_and(|estimating| !estimating.is_finished()),
    restore: |app, storage| {
        let state = &mut app.tools.export;
        state.choices = storage.get_string("export").and_then(|setting| Choices::from_setting(&setting)).unwrap_or_default();
        state.folder = storage.get_string("export_folder").map(PathBuf::from).filter(|folder| !folder.as_os_str().is_empty());
    },
    save: |app, storage| {
        let state = &app.tools.export;
        storage.set_string("export", state.choices.to_setting());
        storage.set_string("export_folder", state.folder.as_ref().map(|folder| folder.display().to_string()).unwrap_or_default());
    },
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// Of the Area mode.
    area: Option<[Spot; 2]>,
    /// Where the rectangle being drawn starts.
    start: Option<Spot>,
    open: bool,
    pub choices: Choices,
    /// In `Tiles::styles`; 0: the published one.
    style: usize,
    path: String,
    /// Of `path`.
    problem: Option<String>,
    replaces: bool,
    /// Where the last one was saved.
    folder: Option<PathBuf>,
    estimating: Option<Estimating>,
    task: Option<Task>,
}

impl State {
    fn check_path(&mut self) {
        let path = Path::new(&self.path);
        self.problem = problem_with(path, self.choices.format());
        self.replaces = self.problem.is_none() && path.is_file();
    }

    /// Goes to another format and gives the name its extension.
    fn set_format(&mut self, kind: usize, format: usize) {
        let ending = |format: &Format| format.extension.map_or(String::new(), |extension| format!(".{extension}"));
        let name = self.path.strip_suffix(&ending(self.choices.format())).unwrap_or(&self.path).to_string();
        (self.choices.kind, self.choices.format) = (kind, format);
        self.path = name + &ending(self.choices.format());
        self.check_path();
    }
}

impl App {
    /// The rectangle of the Area mode: north-west and south-east corners.
    pub fn drawn_area(&self) -> Option<[Spot; 2]> {
        self.tools.export.area
    }

    fn open_export(&mut self) {
        let Some(here) = self.world.as_ref().and_then(|world| world.here.as_ref()) else { return };
        let state = &mut self.tools.export;
        state.open = true;
        if state.path.is_empty() || Path::new(&state.path).file_stem() != here.world.path().file_stem() {
            let path = here.world.path();
            let folder = state.folder.as_deref().filter(|folder| folder.is_dir()).or(path.parent()).unwrap_or(Path::new(""));
            state.path = folder.join(path.file_stem().unwrap_or_default()).display().to_string();
            // the name of a folder has no ending: this adds that of a file
            let ending = state.choices.format().extension.map_or(String::new(), |extension| format!(".{extension}"));
            state.path += &ending;
        }
        state.check_path();
    }

    /// What the dialog asks for now. None: the place is not known.
    fn export_order(&self) -> Option<Order> {
        let (world, state) = (self.world.as_ref()?, &self.tools.export);
        let area = match state.choices.place {
            Place::World => None,
            Place::Visible => {
                let view = world.view?;
                Some([view.to_spot(view.rect.min), view.to_spot(view.rect.max)].map(|corner| corner.map(|axis| axis.clamp(0.0, 1.0))))
            }
            Place::Drawn => Some(state.area?),
        };
        let here = world.here.as_ref()?;
        let styles = here.tiles.styles();
        let style = here.tiles.style(&styles.get(state.style).or(styles.first())?.0)?;
        let credit = Some(world.content.credit.clone()).filter(|credit| !credit.is_empty());
        Some(Order { world: here.world.clone(), style, icons: here.tiles.icons().clone(), choices: state.choices.clone(), area: area.map(frame_of), credit })
    }

    fn export_frame(&mut self, ctx: &Context) {
        if let Some(result) = self.tools.export.task.as_mut().and_then(|task| task.finished(ctx)) {
            let was_cancelled = self.tools.export.task.take().is_some_and(|task| task.is_cancelled());
            self.tools.export.open = false;
            self.status = Some(match result {
                Ok(message) => (message, false),
                Err(message) => (message, !was_cancelled),
            });
        }
        if !self.tools.export.open {
            self.tools.export.estimating = None;
            return;
        }
        let header = DialogHeader::new(tr!("Export")).icon(icon!("export"), dialog::ICON_BLUE);
        let (close_clicked, x_clicked) = dialog::modal(ctx, "export", 520.0, header, |ui| if self.tools.export.task.is_some() { self.export_progress(ui) } else { self.export_choices(ui) });
        if close_clicked || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.export.open = false;
        }
    }

    /// For the status bar, while one runs.
    pub fn export_status(&self) -> Option<String> {
        self.tools.export.task.as_ref().map(Task::describe)
    }

    pub fn show_export(&mut self) {
        self.tools.export.open = true;
    }

    /// True: to be closed.
    fn export_progress(&mut self, ui: &mut Ui) -> bool {
        let Some(task) = &self.tools.export.task else { return true };
        dialog::body(ui, |ui| {
            ui.label(task.describe());
            ui.add(egui::ProgressBar::new(task.done()).desired_height(6.0));
            dialog::hint(ui, task.seconds_left().map_or(String::new(), |seconds| tr!("about {time} left", time = time_text(seconds))));
        });
        dialog::footer(ui, |ui| {
            let close_clicked = dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked();
            if dialog::button(ui, tr!("Cancel the Export"), ButtonKind::Danger, !task.is_cancelled()).clicked() {
                task.cancel();
            }
            close_clicked
        })
    }

    /// True: to be closed.
    fn export_choices(&mut self, ui: &mut Ui) -> bool {
        let order = self.export_order();
        let state = &mut self.tools.export;
        match &order {
            Some(order) => {
                if !state.estimating.as_ref().is_some_and(|estimating| estimating.order.is_same(order)) {
                    // one at a time: each uses several cores until it notices
                    if state.estimating.as_ref().is_none_or(Estimating::is_stopped) {
                        state.estimating = Some(Estimating::start(order.clone(), ui.ctx()));
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                }
            }
            None => state.estimating = None,
        }
        let mut close = false;
        dialog::body(ui, |ui| {
            egui::Grid::new("export").num_columns(2).min_col_width(78.0).spacing([12.0, 10.0]).show(ui, |ui| {
                let state = &mut self.tools.export;
                if KINDS.len() > 1 {
                    dialog::label(ui, tr!("What"));
                    let mut kind = state.choices.kind;
                    if dialog::segmented(ui, &mut kind, &KINDS.iter().map(|kind| (kind.label)()).collect::<Vec<_>>()) {
                        state.set_format(kind, 0);
                    }
                    ui.end_row();
                }
                dialog::label(ui, tr!("Where"));
                ui.horizontal(|ui| {
                    let mut place = state.choices.place as usize;
                    if dialog::segmented(ui, &mut place, &[tr!("Whole world"), tr!("Visible area"), tr!("Drawn area")]) {
                        state.choices.place = [Place::World, Place::Visible, Place::Drawn][place];
                    }
                    if state.choices.place == Place::Drawn && dialog::button(ui, if state.area.is_some() { tr!("Draw Another") } else { tr!("Draw It") }, ButtonKind::Plain, true).clicked() {
                        self.mode = Action::ModeArea;
                        close = true;
                    }
                });
                ui.end_row();
                dialog::label(ui, tr!("For what"));
                let mut format = state.choices.format;
                if dialog::segmented(ui, &mut format, &state.choices.kind().formats.iter().map(|format| (format.label)()).collect::<Vec<_>>()) {
                    state.set_format(state.choices.kind, format);
                }
                ui.end_row();
                (state.choices.kind().rows)(self, ui);
                dialog::label(ui, tr!("Save as"));
                self.export_path(ui);
                ui.end_row();
            });
            let state = &self.tools.export;
            if let Some(problem) = &state.problem {
                dialog::error_line(ui, problem);
            } else if state.replaces {
                ui.colored_label(theme::WARN, tr!("This file exists and will be replaced."));
            }
            ui.add_space(4.0);
            let (estimate, is_first, failure) = state.estimating.as_ref().map_or_else(Default::default, Estimating::latest);
            let waiting = || if is_first { "…".to_string() } else { "—".to_string() };
            dialog::list_box(ui, |ui| {
                if let Some(tiles) = estimate.tiles {
                    dialog::row(ui, true, None, tr!("Tiles"), false, &i18n::group_digits(tiles as i64));
                }
                let size = estimate.bytes.map_or_else(waiting, |bytes| tr!("about {size}", size = size_text(bytes)));
                dialog::row(ui, estimate.tiles.is_none(), None, tr!("Size, estimated"), false, &size);
                let time = estimate.seconds.map_or_else(waiting, |seconds| tr!("about {time}", time = time_text(seconds)));
                dialog::row(ui, false, None, tr!("Time, estimated"), false, &time);
            });
            if let Some(failure) = failure {
                dialog::error_line(ui, &failure);
            }
        });
        dialog::footer(ui, |ui| {
            close |= dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
            let state = &mut self.tools.export;
            let can_start = order.is_some() && state.problem.is_none();
            if dialog::button(ui, tr!("Export"), ButtonKind::Primary, can_start).clicked()
                && let Some(order) = order
            {
                let path = PathBuf::from(&state.path);
                state.folder = path.parent().map(Path::to_path_buf);
                // it would only slow the export down
                state.estimating = None;
                state.task = Some(Task::start(path.clone(), ui.ctx(), move |progress| deliver(&order, &path, progress)));
                close = true;
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| dialog::hint(ui, tr!("The window stays usable while it runs.")));
        });
        close
    }

    fn export_path(&mut self, ui: &mut Ui) {
        let state = &mut self.tools.export;
        ui.horizontal(|ui| {
            let browse_width = 90.0;
            if ui.add(egui::TextEdit::singleline(&mut state.path).desired_width(ui.available_width() - browse_width)).changed() {
                state.check_path();
            }
            if dialog::button(ui, tr!("Browse…"), ButtonKind::Plain, true).clicked() {
                let path = PathBuf::from(&state.path);
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let mut browser = rfd::FileDialog::new();
                if let Some(folder) = path.parent().filter(|folder| folder.is_dir()) {
                    browser = browser.set_directory(folder);
                }
                let format = state.choices.format();
                let chosen = match format.extension {
                    Some(extension) => browser.add_filter((format.label)(), &[extension]).set_file_name(name).save_file(),
                    // a new folder in the one that is chosen
                    None => browser.pick_folder().map(|folder| folder.join(name)),
                };
                if let Some(chosen) = chosen {
                    state.path = chosen.display().to_string();
                    state.check_path();
                }
            }
        });
    }

    fn area_mode(&mut self, ui: &mut Ui, response: &Response, view: &MapView) {
        let state = &mut self.tools.export;
        if self.mode != Action::ModeArea {
            state.start = None;
            return;
        }
        if response.hovered() && !response.dragged_by(PointerButton::Secondary) && !response.dragged_by(PointerButton::Middle) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let spot = |at: Pos2| view.to_spot(at).map(|axis| axis.clamp(0.0, 1.0));
        if response.drag_started_by(PointerButton::Primary) {
            state.start = ui.input(|input| input.pointer.press_origin()).map(spot);
        }
        if let (Some(start), Some(end)) = (state.start, response.interact_pointer_pos().map(spot)) {
            state.area = Some([[start[0].min(end[0]), start[1].min(end[1])], [start[0].max(end[0]), start[1].max(end[1])]]);
        }
        let place = |area| view.place(area, ui.ctx().pixels_per_point());
        let is_tiny = |rect: Rect| rect.width() < 4.0 || rect.height() < 4.0;
        if response.drag_stopped_by(PointerButton::Primary) && state.start.take().is_some() && state.area.is_some_and(|area| is_tiny(place(area))) || response.clicked_by(PointerButton::Primary) {
            state.area = None;
        }
        let Some(area) = state.area else { return };
        let rect = place(area);
        ui.painter_at(view.rect).rect(rect, 0.0, theme::ACCENT.gamma_multiply(0.12), Stroke::new(1.0_f32, theme::ACCENT), StrokeKind::Middle);
        if state.start.is_some() {
            return;
        }
        let visible = rect.intersect(view.rect);
        if !visible.is_positive() {
            return;
        }
        let buttons = egui::Area::new(ui.id().with("area")).order(egui::Order::Middle).constrain_to(view.rect).pivot(egui::Align2::CENTER_TOP).fixed_pos(visible.center_bottom() + egui::vec2(0.0, 8.0));
        buttons.show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (action, label) in [(Action::Export, tr!("Export This Area…")), (Action::SaveImage, tr!("Save as Image…"))] {
                    let unavailable = self.unavailable(action);
                    if dialog::button(ui, label, ButtonKind::Plain, unavailable.is_none()).on_disabled_hover_text(unavailable.unwrap_or_default()).clicked() {
                        self.tools.export.choices.place = Place::Drawn;
                        self.pending.push(action);
                    }
                }
            });
        });
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A world with an island of four degrees, in a folder.
    pub fn island(folder: &Path) -> Arc<World> {
        let world = World::create(&folder.join("Bréval.landleft"), &store::NewWorld { name: "Bréval", base: store::Base::Ocean, owner: "o" }).unwrap();
        let nodes: String = [(1, 0, 0), (2, 0, 4), (3, 4, 4), (4, 4, 0)].iter().map(|(id, lat, lon)| format!("<node id='{id}' version='1' lat='{lat}' lon='{lon}'/>")).collect();
        let coast = "<way id='1' version='1'><nd ref='1'/><nd ref='2'/><nd ref='3'/><nd ref='4'/><nd ref='1'/><tag k='natural' v='coastline'/></way>";
        let file = folder.join("island.osm");
        std::fs::write(&file, format!("<osm version='0.6'>{nodes}{coast}</osm>")).unwrap();
        world.import(&file, 1, &mut |_, _| true).unwrap();
        std::fs::remove_file(file).unwrap();
        Arc::new(world)
    }

    pub fn order(world: &Arc<World>, choices: Choices) -> Order {
        Order { world: world.clone(), style: Arc::new(Style::atlas()), icons: Icons::default(), choices, area: None, credit: None }
    }

    #[test]
    fn nothing_is_left_but_what_is_whole() {
        let folder = tempfile::tempdir().unwrap();
        let world = island(folder.path());
        let names = || {
            let mut names: Vec<String> = std::fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).filter(|name| !name.contains(".landleft")).collect();
            names.sort();
            names
        };
        let choices = |format| Choices { format, last_zoom: 3, ..Default::default() };
        let (file, tiles) = (folder.path().join("a.pmtiles"), folder.path().join("tiles"));
        std::fs::write(&file, "the last one").unwrap();
        assert_eq!(deliver(&order(&world, choices(2)), &file, &mut |_| false).unwrap_err(), "Export cancelled");
        assert_eq!((names(), std::fs::read(&file).unwrap()), (vec!["a.pmtiles".to_string()], b"the last one".to_vec()));
        let mut done = 0.0;
        deliver(&order(&world, choices(2)), &file, &mut |part| { done = part; true }).unwrap();
        assert!(std::fs::read(&file).unwrap().starts_with(b"PMTiles") && done == 1.0);
        std::fs::create_dir(&tiles).unwrap();
        deliver(&order(&world, choices(0)), &tiles, &mut |_| true).unwrap();
        assert!(tiles.join("0/0/0.png").is_file());
        assert_eq!(names(), ["a.pmtiles", "tiles"]);
        // nothing of the user is written over by mistake
        for (format, path) in [(0, tiles.clone()), (0, file.clone()), (2, world.path().into()), (1, file.clone()), (2, folder.path().join("no/a.pmtiles")), (0, PathBuf::new())] {
            assert!(deliver(&order(&world, choices(format)), &path, &mut |_| true).is_err(), "{}", path.display());
        }
        assert!(tiles.join("0/0/0.png").is_file() && World::open(world.path()).is_ok());
    }

    #[test]
    fn choices_are_remembered() {
        let choices = Choices { format: 1, place: Place::Visible, first_zoom: 3, last_zoom: 12, scale: 2, is_coast_oriented: true, is_shortbread: true, ..Default::default() };
        assert_eq!(Choices::from_setting(&choices.to_setting()), Some(choices.clone()));
        // as 0.1.0 wrote them
        assert_eq!(Choices::from_setting("0 1 1 3 12 2 0 1"), Some(Choices { is_shortbread: false, ..choices }));
        for wrong in ["", "0 0 0 3 2 1 0 0", "9 0 0 0 2 1 0 0", "0 9 0 0 2 1 0 0", "0 0 0 0 99 1 0 0", "0 0 0 0 2 3 0 0", "0 0 0 0 2 1"] {
            assert_eq!(Choices::from_setting(wrong), None, "{wrong}");
        }
        let mut state = State { path: "a.b/v1.2".into(), ..Default::default() };
        state.set_format(0, 1);
        assert_eq!(state.path, "a.b/v1.2.mbtiles");
        state.set_format(0, 0);
        assert_eq!(state.path, "a.b/v1.2");
    }

    #[test]
    fn sizes_and_times_are_short() {
        assert_eq!([400.0, 3.81e8, 1.24e9].map(size_text), ["0.4 KB", "381 MB", "1.2 GB"]);
        assert_eq!([0.2, 59.0, 95.0, 7300.0].map(time_text), ["1 s", "1 min", "2 min", "2 h 2 min"]);
    }
}
