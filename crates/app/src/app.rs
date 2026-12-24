//! The window: menus, toolbar, mode palette, panels, map and status bar.

use crate::action::Action;
use crate::connection::place_text;
use crate::job::{Done, Job, Task};
use crate::join::address_of;
use crate::open_world::{first_view, LeftViews, OpenWorld};
use crate::panels::{self, Layout};
use crate::serving::Leaving;
use crate::tool::{self, Tool};
use crate::view::{lat_lon, spot_of, Spot};
use crate::{map_ui, welcome, Args};
use egui::{Align2, Key, Pos2, Rect, RichText, Ui};
use i18n::tr;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use ui::automation::{Screenshot, Script};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::keymap::{Action as _, Keymap};
use ui::palette::Palette;
use ui::panels::Panels;
use ui::splash::{self, RecentFile};
use ui::{bars, icons, theme};

/// The modes of the left palette, in order.
const MODES: [Action; 8] =
    [Action::ModeInspect, Action::ModeStylePicker, Action::ModeCompare, Action::ModeScale, Action::ModeZoom, Action::ModeMeasure, Action::ModeArea, Action::ModeNewNote];

/// What `World::import` reads.
const OSM_EXTENSIONS: [&str; 5] = ["osm", "pbf", "xml", "gz", "bz2"];

pub struct App {
    pub tools: tool::States,
    pub world: Option<OpenWorld>,
    /// What is being written in it, by this window and by others.
    pub live: session::Documents,
    /// A world being opened or filled.
    job: Option<Job>,
    /// Closed worlds that still finish a picture.
    pub closing: Vec<JoinHandle<()>>,
    pub recent_worlds: Vec<RecentFile>,
    left_views: LeftViews,
    /// Where the map is, or will be, in the window.
    pub map_rect: Rect,
    /// What the pointer is on.
    pub pointed: Option<Spot>,
    /// Where a rectangle to zoom into was started.
    zoom_box: Option<Pos2>,
    /// Asked for on the command line, for the first world.
    asked_view: Option<(Spot, f64)>,
    pub keymap: Keymap<Action>,
    /// Actions asked for during this frame, run at its end.
    pub pending: Vec<Action>,
    pub layout: Layout,
    /// Indexed by `Layout as usize`: each layout keeps its own panels.
    pub layouts: [Panels; 4],
    /// Only the map and the status bar.
    panels_hidden: bool,
    /// One of `MODES`.
    pub mode: Action,
    command_palette: Option<Palette>,
    shortcuts_open: bool,
    about_open: bool,
    preferences_open: bool,
    language_at_next_start: i18n::Language,
    /// The welcome card while it is shown: the picture behind its title.
    pub welcome: Option<egui::TextureHandle>,
    pub welcome_at_start: bool,
    /// Last message of the status bar, and whether it is an error.
    pub status: Option<(String, bool)>,
    script: Option<Script>,
    screenshot: Option<Screenshot>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, args: Args) -> App {
        theme::apply(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let automated = args.screenshot.is_some() || args.script.is_some();
        let script = args.script.as_deref().map(|source| {
            Script::parse(source).unwrap_or_else(|e| {
                eprintln!("--script: {e}");
                std::process::exit(2);
            })
        });
        let mut app = App {
            tools: Default::default(),
            world: None,
            live: Default::default(),
            job: None,
            closing: Vec::new(),
            recent_worlds: Vec::new(),
            left_views: LeftViews::default(),
            map_rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)),
            pointed: None,
            zoom_box: None,
            asked_view: args.view.map(|[zoom, lat, lon]| (spot_of(lat, lon), zoom)),
            // a check must not depend on the user's own keys
            keymap: if automated { Keymap::with_changes(None, "") } else { Keymap::load() },
            pending: Vec::new(),
            layout: Layout::Watch,
            layouts: Layout::ALL.map(Layout::panels),
            panels_hidden: false,
            mode: Action::ModeInspect,
            command_palette: None,
            shortcuts_open: false,
            about_open: false,
            preferences_open: false,
            language_at_next_start: i18n::language(),
            welcome: None,
            welcome_at_start: true,
            status: None,
            script,
            screenshot: args.screenshot.map(Screenshot::new),
        };
        if let Some(storage) = cc.storage.filter(|_| !automated) {
            app.restore(storage);
        }
        if !app.keymap.errors.is_empty() {
            app.status = Some((tr!("keymap.txt: {errors}", errors = app.keymap.errors.join("; ")), true));
        }
        for name in &args.exec {
            match Action::ALL.iter().find(|action| action.id() == *name) {
                Some(&action) => app.pending.push(action),
                None => {
                    eprintln!("--exec: unknown action {name}");
                    std::process::exit(2);
                }
            }
        }
        if let Some(path) = &args.world {
            app.open_file(&cc.egui_ctx, path);
        } else if args.welcome || (!automated && app.welcome_at_start) {
            app.welcome = Some(welcome::load_backdrop(&cc.egui_ctx));
        }
        app
    }

    /// Played by the command line: no question, nothing of the user's is read or written.
    pub fn is_automated(&self) -> bool {
        self.script.is_some() || self.screenshot.is_some()
    }

    fn restore(&mut self, storage: &dyn eframe::Storage) {
        for (layout, panels) in Layout::ALL.into_iter().zip(&mut self.layouts) {
            panels.restore(&storage.get_string(&format!("panels_{layout:?}")).unwrap_or_default());
        }
        let saved_layout = storage.get_string("layout").unwrap_or_default();
        self.layout = Layout::ALL.into_iter().find(|layout| format!("{layout:?}") == saved_layout).unwrap_or(Layout::Watch);
        self.welcome_at_start = storage.get_string("welcome").as_deref() != Some("off");
        self.recent_worlds = splash::recent_files_from_string(&storage.get_string("recent_worlds").unwrap_or_default());
        self.left_views = LeftViews::from_setting(&storage.get_string("views").unwrap_or_default());
        tool::ALL.iter().for_each(|tool| (tool.restore)(self, storage));
    }

    /// A world is being opened, filled or joined.
    pub fn is_opening(&self) -> bool {
        self.job.is_some() || self.tools.join.is_joining()
    }

    /// Why an action cannot be run now.
    pub fn unavailable(&self, action: Action) -> Option<&'static str> {
        use Action::*;
        if !action.is_built() {
            Some(tr!("Not available yet"))
        } else if self.is_guest() && action.is_for_host() {
            Some(tr!("This is only possible on the computer that has the world"))
        } else if action == ChangePassword && self.line_refusal().is_some() {
            self.line_refusal()
        } else if self.is_opening() && matches!(action, NewWorld | OpenWorld | Import | CloseWorld) {
            Some(tr!("Another world is being opened"))
        } else if self.world.is_none() && matches!(action, CloseWorld | ZoomIn | ZoomOut | ZoomWorld) {
            Some(tr!("Open a world first"))
        } else {
            Tool::of(action).and_then(|tool| (tool.unavailable)(self, action))
        }
    }

    fn run(&mut self, ctx: &egui::Context, action: Action) {
        if let Some(reason) = self.unavailable(action) {
            self.status = Some((tr!("{action}: {reason}", action = action.label(), reason = reason.to_lowercase()), false));
            return;
        }
        let zoom = |app: &mut App, steps| {
            if let Some(view) = app.world.as_mut().and_then(|world| world.view.as_mut()) {
                view.zoom_by_steps(steps, view.rect.center());
            }
        };
        match action {
            Action::OpenWorld => {
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("landleft worlds"), &["landleft"]).pick_file() {
                    self.open_file(ctx, &path);
                }
            }
            Action::Import => {
                if let Some(file) = rfd::FileDialog::new().add_filter(tr!("OpenStreetMap data"), &OSM_EXTENSIONS).pick_file() {
                    self.import(ctx, &file);
                }
            }
            Action::CloseWorld => {
                if self.may_leave(Leaving::CloseWorld).is_err() {
                    return;
                }
                self.close_world(ctx);
                self.welcome = Some(welcome::load_backdrop(ctx));
            }
            Action::ZoomIn => zoom(self, 1),
            Action::ZoomOut => zoom(self, -1),
            Action::ZoomWorld => {
                if let Some(world) = &mut self.world {
                    world.show_all();
                }
            }
            Action::Exit => {
                self.tools.serving.closing.is_exit = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::CommandPalette => self.command_palette = Some(Palette::default()),
            Action::Preferences => self.preferences_open = true,
            Action::HidePanels => self.panels_hidden = !self.panels_hidden,
            Action::LayoutWatch => self.show_layout(Layout::Watch),
            Action::LayoutStyle => self.show_layout(Layout::Style),
            Action::LayoutHistory => self.show_layout(Layout::History),
            Action::LayoutLore => self.show_layout(Layout::Lore),
            Action::Shortcuts => self.shortcuts_open = !self.shortcuts_open,
            Action::About => self.about_open = true,
            mode if MODES.contains(&mode) => {
                self.mode = mode;
                // where the notes are on the map, and the new one in its panel
                if mode == Action::ModeNewNote && !self.tools.lore.is_overlay_on {
                    self.show_layout(Layout::Lore);
                }
            }
            _ => match Tool::of(action) {
                Some(tool) => (tool.run)(self, ctx, action),
                None => unreachable!("{action:?} is said to be built"),
            },
        }
    }

    // ---------------- worlds ----------------

    /// A world, or a file to make one from: from a dialog, the command line, the recent ones or dropped on the window.
    pub fn open_file(&mut self, ctx: &egui::Context, path: &Path) {
        if let Some(address) = address_of(path) {
            return self.join(ctx, address);
        }
        if let Some(reason) = self.unavailable(Action::OpenWorld) {
            self.status = Some((reason.into(), false));
            return;
        }
        let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if OSM_EXTENSIONS.contains(&extension.as_str()) {
            self.import(ctx, path);
        } else {
            // the same world must be one recent world, wherever the program is started from
            self.start(ctx, Task::Open, std::path::absolute(path).unwrap_or(path.into()));
        }
    }

    /// Into the open world if it is empty, else into a new one.
    fn import(&mut self, ctx: &egui::Context, file: &Path) {
        let empty = self.world.as_ref().filter(|world| world.content.is_empty).and_then(|world| Some(world.here.as_ref()?.world.path().to_path_buf()));
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        if let Some(path) = empty.or_else(|| ask_new_world(name.split('.').next().unwrap_or_default())) {
            self.start(ctx, Task::Import(file.into()), path);
        }
    }

    pub fn start(&mut self, ctx: &egui::Context, task: Task, path: PathBuf) {
        // a file is only filled once nobody reads it, and a world has one session: it closes first
        let is_open = matches!(task, Task::Import(_) | Task::Open) && self.world.as_ref().and_then(|world| world.here.as_ref()).is_some_and(|here| here.world.path() == path);
        let leaving = Leaving::OpenAnother(task.clone(), path.clone());
        let may_leave = if is_open && matches!(task, Task::Import(_)) { self.wait_for_words(leaving) } else { self.may_leave(leaving) };
        if may_leave.is_err() {
            return;
        }
        self.status = None;
        self.tools.serving.comes_back = is_open && self.tools.serving.is_on();
        let closing = if is_open { self.take_world(ctx) } else { None };
        self.job = Some(Job::start(task, path, closing, ctx));
    }

    fn take_world(&mut self, ctx: &egui::Context) -> Option<OpenWorld> {
        self.close_documents();
        let mut world = self.world.take()?;
        self.left_views.remember(&world);
        world.server = self.tools.serving.take_server();
        tool::ALL.iter().for_each(|tool| (tool.on_world)(self, ctx));
        ctx.send_viewport_cmd(egui::ViewportCommand::Title("landleft".into()));
        Some(world)
    }

    fn close_world(&mut self, ctx: &egui::Context) {
        if let Some(world) = self.take_world(ctx) {
            self.closing.retain(|closing| !closing.is_finished());
            self.closing.push(std::thread::spawn(move || drop(world)));
        }
    }

    fn receive_world(&mut self, ctx: &egui::Context) {
        let Some(result) = self.job.as_mut().and_then(|job| job.finished(ctx)) else { return };
        let Some(job) = self.job.take() else { return };
        match result {
            Ok(Done { world, message }) => self.show_world(ctx, world, &job.path, message),
            Err(message) => {
                // the empty world that was to be filled
                if job.is_import && self.world.is_none() && job.path.exists() {
                    self.start(ctx, Task::Open, job.path.clone());
                }
                self.status = Some((message, !job.is_cancelled()));
            }
        }
    }

    /// In place of the one there was. `path`: its file, or its address.
    pub fn show_world(&mut self, ctx: &egui::Context, mut world: OpenWorld, path: &Path, message: Option<String>) {
        self.close_world(ctx);
        let left_at = self.asked_view.take().or_else(|| self.left_views.of(&world.id)).or(world.first_view);
        world.view = Some(first_view(self.map_rect, left_at, world.content.area));
        splash::remember(&mut self.recent_worlds, path, splash::unix_now());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("landleft — {}", world.name)));
        self.world = Some(world);
        tool::ALL.iter().for_each(|tool| (tool.on_world)(self, ctx));
        self.welcome = None;
        if let Some(message) = message {
            self.status = Some((message, false));
        }
    }

    pub fn show_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.panels_hidden = false;
    }

    // ---------------- bars ----------------

    fn menu_action(&mut self, ui: &mut Ui, action: Action) {
        self.menu_choice(ui, action, false);
    }

    fn menu_choice(&mut self, ui: &mut Ui, action: Action, selected: bool) {
        let shortcut = self.keymap.text(ui.ctx(), action);
        let unavailable = self.unavailable(action);
        let label = match action {
            Action::ToggleServer if self.tools.serving.is_on() => tr!("Stop the Server"),
            Action::ToggleServer => tr!("Start the Server"),
            _ => action.label(),
        };
        let selected = selected || action == Action::OpenToNetwork && self.is_open_to_network();
        let line = bars::menu_line(ui, action.icon(), label, shortcut, unavailable.is_none(), selected);
        if line.on_disabled_hover_text(unavailable.unwrap_or_default()).clicked() {
            self.pending.push(action);
        }
    }

    /// Lines of a menu; a separator between the groups.
    pub fn menu_groups(&mut self, ui: &mut Ui, groups: &[&[Action]]) {
        let is_guest = self.is_guest();
        let is_shown = |action: &&Action| !(is_guest && action.is_for_host());
        for (i, group) in groups.iter().filter(|group| group.iter().any(|action| is_shown(&action))).enumerate() {
            if i > 0 {
                ui.separator();
            }
            for &action in group.iter().filter(is_shown) {
                self.menu_action(ui, action);
            }
        }
    }

    fn menus(&mut self, ui: &mut Ui) {
        use Action::*;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
            let titles = [
                ui.menu_button(tr!("File"), |ui| self.file_menu(ui)).response,
                ui.menu_button(tr!("Edit"), |ui| self.menu_groups(ui, &[&[Undo, Redo], &[CopyCoordinates], &[Search, CommandPalette], &[Preferences]])).response,
                ui.menu_button(tr!("View"), |ui| self.view_menu(ui)).response,
                ui.menu_button(tr!("World"), |ui| self.menu_groups(ui, &[&[WorldProperties, TagDictionary], &[CheckProblems, ObjectHistory], &[RestorePoints, NewRestorePoint]])).response,
                ui.menu_button(tr!("Style"), |ui| self.style_menu(ui)).response,
                ui.menu_button(tr!("Server"), |ui| self.menu_groups(ui, &[&[ServerSettings, ToggleServer, OpenToNetwork], &[ConnectEditor], &[Users, ActivityLog], &[ChangePassword]])).response,
                ui.menu_button(tr!("Help"), |ui| self.menu_groups(ui, &[&[Guide, Shortcuts], &[About]])).response,
            ];
            bars::open_menus_on_hover(ui, &titles);
        });
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        use Action::*;
        self.menu_groups(ui, &[&[NewWorld, OpenWorld, JoinWorld]]);
        ui.add_enabled_ui(!self.recent_worlds.is_empty(), |ui| {
            ui.menu_button((bars::menu_icon(None), tr!("Open Recent")), |ui| {
                for recent in self.recent_worlds.clone() {
                    let (name, place) = match address_of(&recent.path) {
                        // kept as `address#world`: the world's number means nothing to anybody
                        Some(place) => {
                            let address = place.split('#').next().unwrap_or(place);
                            let name = self.tools.join.logins.of(place).map_or_else(|| address.to_string(), |login| place_text(&login.name, &login.host));
                            (name, address.to_string())
                        }
                        None => (recent.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), recent.path.display().to_string()),
                    };
                    if bars::menu_line(ui, None, &name, String::new(), true, false).on_hover_text(place).clicked() {
                        self.open_file(&ui.ctx().clone(), &recent.path);
                    }
                }
            });
        });
        self.menu_groups(ui, &[&[DuplicateWorld], &[Import, Export, SaveImage], &[CloseWorld], &[Exit]]);
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        use Action::*;
        self.menu_groups(ui, &[&[ZoomIn, ZoomOut, ZoomWorld, GoToCoordinates]]);
        ui.separator();
        self.menu_choice(ui, FollowEdits, self.tools.follow.is_on);
        ui.menu_button((bars::menu_icon(None), tr!("Overlays")), |ui| {
            ui.checkbox(&mut self.tools.tile_grid.is_shown, tr!("Tile grid"));
            ui.checkbox(&mut self.tools.lore.is_overlay_on, tr!("Lore"));
        });
        ui.separator();
        ui.menu_button((bars::menu_icon(None), tr!("Mode")), |ui| {
            for mode in MODES {
                self.menu_choice(ui, mode, self.mode == mode);
            }
        });
        ui.separator();
        for (layout, action) in Layout::ALL.into_iter().zip([LayoutWatch, LayoutStyle, LayoutHistory, LayoutLore]) {
            self.menu_choice(ui, action, self.layout == layout);
        }
        ui.menu_button((bars::menu_icon(None), tr!("Windows")), |ui| {
            for panel in panels::ALL {
                ui.checkbox(&mut self.layouts[self.layout as usize].state_mut(panel as usize).open, panel.title());
            }
        });
        self.menu_choice(ui, HidePanels, self.panels_hidden);
    }

    /// Icon button that asks for an action; the tooltip gives its name and shortcut.
    fn tool_button(&mut self, ui: &mut Ui, action: Action, pressed: bool) {
        let Some(icon) = action.icon() else { return };
        let tooltip = self.keymap.tooltip(ui.ctx(), action);
        let unavailable = self.unavailable(action);
        let tooltip = if let Some(reason) = unavailable { format!("{tooltip}\n{reason}") } else { tooltip };
        if icons::button(ui, 28.0, icon, &tooltip, unavailable.is_none(), pressed).clicked() {
            self.pending.push(action);
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        use Action::*;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            let groups: [&[Action]; 5] = [&[OpenWorld, ToggleServer, ConnectEditor], &[Undo, Redo], &[ZoomWorld, FollowEdits], &[Search, CheckProblems], &[Export]];
            let is_guest = self.is_guest();
            let is_shown = |action: &&Action| !(is_guest && action.is_for_host());
            for (i, group) in groups.into_iter().filter(|group| group.iter().any(|action| is_shown(&action))).enumerate() {
                if i > 0 {
                    bars::group_separator(ui);
                }
                for &action in group.iter().filter(is_shown) {
                    let is_on = action == FollowEdits && self.tools.follow.is_on || action == ToggleServer && self.tools.serving.is_on();
                    self.tool_button(ui, action, is_on);
                    if action == CheckProblems && self.world.is_some() && self.problem_count() > 0 {
                        ui.label(i18n::group_digits(self.problem_count() as i64));
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut chosen = self.layout as usize;
                if dialog::segmented(ui, &mut chosen, &Layout::ALL.map(Layout::label)) {
                    self.show_layout(Layout::ALL[chosen]);
                }
                ui.add_space(9.0);
                self.style_bar(ui);
                ui.add_space(9.0);
                self.connection_light(ui);
            });
        });
    }

    fn mode_palette(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(4.0);
            for mode in MODES {
                self.tool_button(ui, mode, self.mode == mode);
            }
            ui.add_space(5.0);
            let y = ui.cursor().top();
            let center = ui.max_rect().center().x;
            ui.painter().hline(center - 10.0..=center + 10.0, y, egui::Stroke::new(1.0_f32, theme::GROUP_SEP));
            ui.add_space(6.0);
            self.tool_button(ui, Action::EditInRosm, false);
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let mut cells = bars::StatusCells::new(ui);
        let coordinate = |name: &str, degrees: Option<f64>| format!("{name} {}", degrees.map_or("—".into(), |degrees| i18n::format_decimal(degrees, 6)));
        let pointed = self.pointed.map(lat_lon);
        let view = self.world.as_ref().and_then(|world| world.view.as_ref());
        for (width, text) in [(92.0, coordinate("lat", pointed.map(|at| at.0))), (92.0, coordinate("lon", pointed.map(|at| at.1))), (70.0, map_ui::zoom_text(view)), (197.0, self.tools.object_panel.pointed_name.clone())] {
            cells.cell(ui, width, None, &text, theme::STATUS_TEXT, None);
        }
        let opens_dialog = self.world.is_some().then_some(tr!("Address, and who is connected"));
        if let Some(afar) = self.world.as_ref().and_then(|world| world.afar.as_ref()) {
            cells.cell(ui, 149.0, Some(icons::icon!("cloud-sync")), &tr!("Host: {name}", name = afar.host), theme::STATUS_TEXT, None);
        } else if cells.cell(ui, 149.0, Some(icons::icon!("cloud-sync")), &self.server_cell_text(), if self.is_open_to_network() { theme::WARN } else { theme::STATUS_TEXT }, opens_dialog).clicked() {
            self.pending.push(Action::ServerSettings);
        }
        let tiles = match &self.world {
            None => String::new(),
            Some(world) if world.pictures.drawing == 0 => tr!("Up to date").into(),
            Some(world) if world.has_map_failed() => tr!("Not drawn").into(),
            Some(world) => tr!("Drawing {count}…", count = world.pictures.drawing),
        };
        cells.cell(ui, 88.0, None, &tiles, theme::STATUS_TEXT, None);
        let past = self.world.as_ref().and_then(|world| world.content.uploads.iter().find(|upload| Some(upload.0) == world.past));
        if let Some(&(_, at)) = past {
            cells.cell(ui, 210.0, None, &tr!("Viewing {date}", date = crate::timeline::date_text(at)), theme::WARN, None);
            if cells.cell(ui, 130.0, None, tr!("Back to Now"), theme::MENU_TEXT, Some(tr!("Shows the map as it is"))).clicked() {
                self.show_past(None);
            }
        }
        if let Some(export) = self.export_status()
            && cells.cell(ui, 260.0, Some(icons::icon!("export")), &export, theme::MENU_TEXT, Some(tr!("Shows its progress and how to stop it"))).clicked()
        {
            self.show_export();
        }
        if let Some(job) = &self.job {
            cells.rest(ui, &job.describe(), theme::MENU_TEXT);
            return;
        }
        if let Some(e) = self.world.as_ref().filter(|world| world.pictures.drawing > 0).and_then(|world| world.here.as_ref()?.tiles.failure()) {
            cells.rest(ui, &tr!("The map cannot be drawn: {error}", error = e), theme::ERROR);
            return;
        }
        if self.status_has_undo() && cells.cell(ui, 60.0, None, tr!("Undo"), theme::LINK, Some(tr!("Takes it back"))).clicked() {
            self.undo_lore(ui.ctx(), Action::Undo);
        }
        if let Some(work) = self.work_to_cancel_in_status()
            && cells.cell(ui, 70.0, None, tr!("Cancel"), theme::LINK, Some(tr!("Nothing will have changed"))).clicked()
        {
            self.cancel_work(work);
        }
        let (message, is_error) = self.status.clone().unwrap_or_default();
        cells.rest(ui, &message, if is_error { theme::ERROR } else { theme::MENU_TEXT });
    }

    // ---------------- centre and dialogs ----------------

    /// The map, or its place while there is none; over it, what to do first.
    fn centre(&mut self, ui: &mut Ui) {
        self.map_rect = self.leave_room_for_real_map(ui.max_rect());
        let told = |app: &App| (app.pointed, app.world.as_ref().map(|world| (world.view, world.pictures.drawing)));
        let told_before = told(self);
        self.pointed = None;
        if self.world.is_some() && self.is_document_large() {
            if let Some(world) = &mut self.world {
                world.follow_changes();
            }
            return self.large_document(ui);
        }
        match &mut self.world {
            Some(world) => {
                let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(self.map_rect));
                let (response, pointed) = map_ui::show(world, ui, self.mode, &mut self.zoom_box);
                self.pointed = pointed;
                for tool in &tool::ALL {
                    if let Some(view) = self.world.as_ref().and_then(|world| world.view) {
                        (tool.on_map)(self, ui, &response, &view);
                    }
                }
            }
            None => {
                ui.painter().rect_filled(self.map_rect, 0.0, theme::MAP_BG);
            }
        }
        // the status bar was drawn before the map
        if told(self) != told_before {
            ui.ctx().request_repaint();
        }
        let (text, actions): (_, &[Action]) = match (&self.job, &self.world) {
            (Some(job), _) if job.is_import => {
                if self.card(ui, &job.describe(), |ui| dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, !job.is_cancelled()).clicked()) {
                    job.cancel();
                }
                return;
            }
            (Some(job), None) => {
                self.card(ui, &job.describe(), |_| ());
                return;
            }
            (None, None) => (tr!("No world open"), &[Action::NewWorld, Action::OpenWorld]),
            (None, Some(world)) if world.content.is_empty && world.afar.is_none() => (tr!("Nothing here yet"), &[Action::ConnectEditor]),
            _ => return,
        };
        let clicked = self.card(ui, text, |ui| {
            let mut clicked = None;
            for (i, &action) in actions.iter().enumerate() {
                let (kind, unavailable) = (if i == 0 { ButtonKind::Primary } else { ButtonKind::Plain }, self.unavailable(action));
                if dialog::button(ui, action.label(), kind, unavailable.is_none()).on_disabled_hover_text(unavailable.unwrap_or_default()).clicked() {
                    clicked = Some(action);
                }
            }
            clicked
        });
        self.pending.extend(clicked);
    }

    /// One line in the middle of the map, and its buttons.
    fn card<R>(&self, ui: &Ui, text: &str, buttons: impl FnOnce(&mut Ui) -> R) -> R {
        let rect = self.map_rect;
        let area = egui::Area::new(ui.id().with("card")).order(egui::Order::Middle).constrain_to(rect).pivot(Align2::CENTER_CENTER).fixed_pos(rect.center());
        let shown = area.show(ui.ctx(), |ui| {
            let frame = egui::Frame::new().fill(dialog::BG).stroke(egui::Stroke::new(1.0_f32, theme::HOVER_BORDER)).corner_radius(3).inner_margin(egui::Margin { left: 14, right: 8, top: 8, bottom: 8 });
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add(egui::Label::new(text).extend());
                    ui.add_space(6.0);
                    buttons(ui)
                })
            })
        });
        shown.inner.inner.inner
    }

    fn about(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let (close_clicked, x_clicked) = dialog::modal(ctx, "about", 380.0, DialogHeader::new(tr!("About landleft")), |ui| {
            dialog::body(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(welcome::LOGO).fit_to_exact_size(egui::vec2(40.0, 40.0)));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("landleft {}", crate::VERSION)).font(theme::semibold(14.0)));
                        dialog::hint(ui, i18n::translate(osm::program().description));
                    });
                });
                ui.add_space(4.0);
                ui.label(tr!("Free software under the MIT licence."));
                ui.label(tr!("The picture of the welcome card is drawn from data © OpenStreetMap contributors."));
                ui.hyperlink_to("github.com/mariusvn/Landleft", "https://github.com/mariusvn/Landleft");
            });
            dialog::footer(ui, |ui| dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked())
        });
        self.about_open = !(close_clicked || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)));
    }

    fn preferences(&mut self, ctx: &egui::Context) {
        if !self.preferences_open {
            return;
        }
        let (close_clicked, x_clicked) = dialog::modal(ctx, "preferences", 450.0, DialogHeader::new(tr!("Preferences")), |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("preferences").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                    dialog::label(ui, tr!("Language"));
                    ui.vertical(|ui| {
                        let mut chosen = i18n::Language::ALL.iter().position(|&language| language == self.language_at_next_start).unwrap_or(0);
                        if dialog::segmented(ui, &mut chosen, &i18n::Language::ALL.map(i18n::Language::native_name)) {
                            self.language_at_next_start = i18n::Language::ALL[chosen];
                        }
                        if self.language_at_next_start != i18n::language() {
                            dialog::hint(ui, tr!("Applied at the next start"));
                        }
                    });
                    ui.end_row();
                    dialog::label(ui, tr!("Start-up"));
                    ui.checkbox(&mut self.welcome_at_start, tr!("Show the welcome card"));
                    ui.end_row();
                    tool::ALL.iter().for_each(|tool| (tool.preferences)(self, ui));
                });
            });
            dialog::footer(ui, |ui| dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked())
        });
        self.preferences_open = !(close_clicked || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)));
    }
}

impl eframe::App for App {
    /// Before each frame, and also while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.follow_tray(ctx);
        #[cfg(target_os = "macos")]
        {
            crate::mac::set_up(ctx);
            if crate::mac::take_quit() {
                self.quit(ctx);
            }
            if let Some(path) = crate::opened_files::take(ctx, !self.is_opening()) {
                self.bring_window_back(ctx);
                self.welcome = None;
                // opening it again would cut its guests off for nothing
                if !self.world.as_ref().and_then(|world| world.here.as_ref()).is_some_and(|here| here.world.path() == path) {
                    self.open_file(ctx, &path);
                }
            }
        }
        self.follow_connection(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui::startup::begin_frame(&ctx);
        self.hear_news();
        log::debug!("frame at {:.4} s, the one before took {:.1} ms", ctx.input(|input| input.time), frame.info().cpu_usage.unwrap_or_default() * 1e3);
        #[cfg(target_os = "macos")]
        if let Some(window) = frame.winit_window() {
            crate::mac::use_option_as_modifier(window, ctx.egui_wants_keyboard_input());
        }
        let typing = ctx.egui_wants_keyboard_input() || self.command_palette.is_some() || ctx.memory(|memory| memory.top_modal_layer().is_some());
        if !typing && let Some(action) = self.keymap.pressed(&ctx) {
            self.pending.push(action);
        }
        let bar = |fill, margin_x: i8, margin_y: i8| egui::Frame::NONE.fill(fill).inner_margin(egui::Margin::symmetric(margin_x, margin_y));
        egui::Panel::top("menu").exact_size(24.0).show_separator_line(false).frame(bar(theme::BAR, 4, 1)).show_inside(ui, |ui| self.menus(ui));
        egui::Panel::top("toolbar").exact_size(36.0).frame(bar(theme::BAR, 6, 0)).show_inside(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status").exact_size(24.0).frame(bar(theme::STATUS, 0, 0)).show_inside(ui, |ui| self.status_bar(ui));
        egui::Panel::left("modes").resizable(false).exact_size(36.0).frame(bar(theme::BAR, 0, 0)).show_inside(ui, |ui| self.mode_palette(ui));
        if !self.panels_hidden {
            let arrangement = format!("{:?}", self.layout);
            ui::panels::docks(self, ui, &arrangement);
        }
        self.connection_band(ui);
        egui::CentralPanel::default().frame(egui::Frame::NONE).show_inside(ui, |ui| self.centre(ui));
        ui::panels::drop_overlay(self, &ctx);
        // after the map: a world that arrives knows the size it gets
        self.receive_world(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|input| input.raw.dropped_files.iter().filter_map(|file| file.path.clone()).collect());
        if self.world.is_some() && dropped.iter().any(|path| crate::lore::is_document(path)) {
            self.import_lore(&ctx, dropped.into_iter().filter(|path| crate::lore::is_document(path)).collect());
        } else if self.takes_icons() && dropped.iter().any(|path| crate::rule_panel::is_svg(path)) {
            self.add_icons(&ctx, dropped.into_iter().filter(|path| crate::rule_panel::is_svg(path)).collect(), None);
        } else if self.world.is_some() && dropped.iter().any(|path| crate::rule_panel::is_svg(path)) {
            self.status = Some((tr!("Choose a rule in the Style panel first, then drop the icon again").into(), true));
        } else if let Some(path) = dropped.first() {
            self.welcome = None;
            self.open_file(&ctx, path);
        }
        let mut palette = self.command_palette.take();
        self.pending.extend(ui::palette::show(&ctx, &mut palette, &self.keymap, |action: Action| (action.icon(), self.unavailable(action).is_none())));
        self.command_palette = palette;
        self.keymap.window(&ctx, &mut self.shortcuts_open);
        self.about(&ctx);
        self.preferences(&ctx);
        tool::ALL.iter().for_each(|tool| (tool.frame)(self, &ctx));
        welcome::show(self, &ctx);
        // those of the command line are for the world that is being opened
        if !self.pending.is_empty() && !(self.is_automated() && self.is_opening()) {
            for action in std::mem::take(&mut self.pending) {
                self.run(&ctx, action);
            }
            ctx.request_repaint();
        }
        let is_settled = self.job.is_none() && self.world.as_ref().is_none_or(OpenWorld::is_settled) && !tool::ALL.iter().any(|tool| (tool.is_busy)(self));
        let script_done = self.script.as_ref().is_none_or(Script::done) && is_settled;
        if let Some(screenshot) = &mut self.screenshot {
            // a few frames first: icons load and panels settle
            screenshot.end_frame(&ctx, script_done && ctx.cumulative_frame_nr() > 8);
        }
        self.say_changes();
        crate::navigation::end_frame();
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::action::read_digits_by_place(&mut raw.events);
        // it plays on the world of the command line, not while it is being opened
        let is_opening = self.is_opening();
        if let Some(script) = self.script.as_mut().filter(|_| !is_opening) {
            script.feed(raw);
            ctx.request_repaint();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        for (layout, panels) in Layout::ALL.into_iter().zip(&self.layouts) {
            storage.set_string(&format!("panels_{layout:?}"), panels.to_setting());
        }
        storage.set_string("layout", format!("{:?}", self.layout));
        storage.set_string("welcome", if self.welcome_at_start { "on" } else { "off" }.into());
        storage.set_string("recent_worlds", splash::recent_files_to_string(&self.recent_worlds));
        if let Some(world) = &self.world {
            self.left_views.remember(world);
        }
        storage.set_string("views", self.left_views.to_setting());
        tool::ALL.iter().for_each(|tool| (tool.save)(self, storage));
        storage.set_string("language", self.language_at_next_start.code().into());
    }
    /// Worlds are closed before the program ends: each is then a single file.
    fn on_exit(&mut self) {
        self.job = None;
        self.close_documents();
        drop(self.tools.serving.take_server());
        self.tools.serving.wait_for_stop();
        self.world = None;
        self.tools.new_world.copying = Default::default();
        for closing in self.closing.drain(..) {
            let _ = closing.join();
        }
    }
}

/// Where to save a world made from a file.
fn ask_new_world(name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter(tr!("landleft worlds"), &["landleft"]).set_file_name(format!("{name}.landleft")).save_file()
}
