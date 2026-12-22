//! The window: menus, toolbar, mode palette, panels, map and status bar.

use crate::action::Action;
use crate::panels::{self, Layout};
use crate::{welcome, Args};
use egui::{Align2, Key, RichText, Ui};
use i18n::tr;
use ui::automation::{Screenshot, Script};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::keymap::{Action as _, Keymap};
use ui::palette::Palette;
use ui::panels::Panels;
use ui::{bars, icons, theme};

/// The modes of the left palette, in order.
const MODES: [Action; 6] = [Action::ModeInspect, Action::ModeStylePicker, Action::ModeCompare, Action::ModeZoom, Action::ModeMeasure, Action::ModeArea];

pub struct App {
    pub keymap: Keymap<Action>,
    /// Actions asked for during this frame, run at its end.
    pub pending: Vec<Action>,
    pub layout: Layout,
    /// Indexed by `Layout as usize`: each layout keeps its own panels.
    pub layouts: [Panels; 3],
    /// Only the map and the status bar.
    panels_hidden: bool,
    /// One of `MODES`.
    mode: Action,
    command_palette: Option<Palette>,
    shortcuts_open: bool,
    about_open: bool,
    preferences_open: bool,
    language_at_next_start: i18n::Language,
    /// The welcome card while it is shown: the picture behind its title.
    pub welcome: Option<egui::TextureHandle>,
    pub welcome_at_start: bool,
    /// Last message of the status bar, and whether it is an error.
    status: Option<(String, bool)>,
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
        if args.welcome || (!automated && app.welcome_at_start) {
            app.welcome = Some(welcome::load_backdrop(&cc.egui_ctx));
        }
        app
    }

    fn restore(&mut self, storage: &dyn eframe::Storage) {
        for (layout, panels) in Layout::ALL.into_iter().zip(&mut self.layouts) {
            panels.restore(&storage.get_string(&format!("panels_{layout:?}")).unwrap_or_default());
        }
        let saved_layout = storage.get_string("layout").unwrap_or_default();
        self.layout = Layout::ALL.into_iter().find(|layout| format!("{layout:?}") == saved_layout).unwrap_or(Layout::Watch);
        self.welcome_at_start = storage.get_string("welcome").as_deref() != Some("off");
    }

    fn run(&mut self, ctx: &egui::Context, action: Action) {
        if !action.is_built() {
            self.status = Some((tr!("{action}: not available yet", action = action.label()), false));
            return;
        }
        match action {
            Action::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::CommandPalette => self.command_palette = Some(Palette::default()),
            Action::Preferences => self.preferences_open = true,
            Action::HidePanels => self.panels_hidden = !self.panels_hidden,
            Action::LayoutWatch => self.show_layout(Layout::Watch),
            Action::LayoutStyle => self.show_layout(Layout::Style),
            Action::LayoutHistory => self.show_layout(Layout::History),
            Action::Shortcuts => self.shortcuts_open = !self.shortcuts_open,
            Action::About => self.about_open = true,
            mode if MODES.contains(&mode) => self.mode = mode,
            _ => unreachable!("{action:?} is said to be built"),
        }
    }

    fn show_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.panels_hidden = false;
    }

    // ---------------- bars ----------------

    fn menu_action(&mut self, ui: &mut Ui, action: Action) {
        self.menu_choice(ui, action, false);
    }

    fn menu_choice(&mut self, ui: &mut Ui, action: Action, selected: bool) {
        let shortcut = self.keymap.text(ui.ctx(), action);
        let line = bars::menu_line(ui, action.icon(), action.label(), shortcut, action.is_built(), selected);
        if line.on_disabled_hover_text(tr!("Not available yet")).clicked() {
            self.pending.push(action);
        }
    }

    /// Lines of a menu; a separator between the groups.
    fn menu_groups(&mut self, ui: &mut Ui, groups: &[&[Action]]) {
        for (i, group) in groups.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            for &action in *group {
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
                ui.menu_button(tr!("File"), |ui| self.menu_groups(ui, &[&[NewWorld, OpenWorld, DuplicateWorld], &[Import, Export, SaveImage], &[CloseWorld], &[Exit]])).response,
                ui.menu_button(tr!("Edit"), |ui| self.menu_groups(ui, &[&[Undo, Redo], &[CopyCoordinates], &[Search, CommandPalette], &[Preferences]])).response,
                ui.menu_button(tr!("View"), |ui| self.view_menu(ui)).response,
                ui.menu_button(tr!("World"), |ui| self.menu_groups(ui, &[&[WorldProperties, TagDictionary], &[CheckProblems, ObjectHistory], &[RestorePoints, NewRestorePoint]])).response,
                ui.menu_button(tr!("Style"), |ui| self.menu_groups(ui, &[&[NewStyle, ImportStyle, ExportStyle], &[PublishStyle, DiscardStyle], &[OpenStyleFile]])).response,
                ui.menu_button(tr!("Server"), |ui| self.menu_groups(ui, &[&[ToggleServer, OpenToNetwork], &[ConnectEditor], &[Users, ActivityLog]])).response,
                ui.menu_button(tr!("Help"), |ui| self.menu_groups(ui, &[&[Shortcuts], &[About]])).response,
            ];
            bars::open_menus_on_hover(ui, &titles);
        });
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        use Action::*;
        self.menu_groups(ui, &[&[ZoomIn, ZoomOut, ZoomWorld, GoToCoordinates], &[FollowEdits]]);
        ui.separator();
        ui.menu_button((bars::menu_icon(None), tr!("Mode")), |ui| {
            for mode in MODES {
                self.menu_choice(ui, mode, self.mode == mode);
            }
        });
        ui.separator();
        for (layout, action) in Layout::ALL.into_iter().zip([LayoutWatch, LayoutStyle, LayoutHistory]) {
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
        let tooltip = if action.is_built() { tooltip } else { tr!("{action} (not available yet)", action = tooltip) };
        if icons::button(ui, 28.0, icon, &tooltip, action.is_built(), pressed).clicked() {
            self.pending.push(action);
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        use Action::*;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            let groups: [&[Action]; 5] = [&[OpenWorld, ToggleServer, ConnectEditor], &[Undo, Redo], &[ZoomWorld, FollowEdits], &[Search, CheckProblems], &[Export]];
            for (i, group) in groups.into_iter().enumerate() {
                if i > 0 {
                    bars::group_separator(ui);
                }
                for &action in group {
                    self.tool_button(ui, action, false);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut chosen = self.layout as usize;
                if dialog::segmented(ui, &mut chosen, &Layout::ALL.map(Layout::label)) {
                    self.show_layout(Layout::ALL[chosen]);
                }
                ui.add_space(9.0);
                ui.add_enabled_ui(false, |ui| {
                    egui::ComboBox::from_id_salt("style").width(131.0).selected_text(tr!("No style")).show_ui(ui, |_| {}).response.on_disabled_hover_text(tr!("Open a world first"));
                });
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
        for (width, text) in [(92.0, "lat —"), (92.0, "lon —"), (64.0, tr!("zoom —")), (203.0, "")] {
            cells.cell(ui, width, None, text, theme::STATUS_TEXT, None);
        }
        cells.cell(ui, 149.0, Some(icons::icon!("cloud-sync")), tr!("Server stopped"), theme::STATUS_TEXT, None);
        cells.cell(ui, 73.0, None, "", theme::STATUS_TEXT, None);
        let (message, is_error) = self.status.clone().unwrap_or_default();
        cells.rest(ui, &message, if is_error { theme::ERROR } else { theme::MENU_TEXT });
    }

    // ---------------- centre and dialogs ----------------

    /// The place of the map, while there is none: what to do first.
    fn no_world(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, theme::MAP_BG);
        egui::Area::new(ui.id().with("no-world")).order(egui::Order::Middle).constrain_to(rect).pivot(Align2::CENTER_CENTER).fixed_pos(rect.center()).show(ui.ctx(), |ui| {
            let frame = egui::Frame::new().fill(dialog::BG).stroke(egui::Stroke::new(1.0_f32, theme::HOVER_BORDER)).corner_radius(3).inner_margin(egui::Margin { left: 14, right: 8, top: 8, bottom: 8 });
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add(egui::Label::new(tr!("No world open")).extend());
                    ui.add_space(6.0);
                    for (action, kind) in [(Action::NewWorld, ButtonKind::Primary), (Action::OpenWorld, ButtonKind::Plain)] {
                        if dialog::button(ui, action.label(), kind, action.is_built()).on_disabled_hover_text(tr!("Not available yet")).clicked() {
                            self.pending.push(action);
                        }
                    }
                });
            });
        });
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
        let (close_clicked, x_clicked) = dialog::modal(ctx, "preferences", 380.0, DialogHeader::new(tr!("Preferences")), |ui| {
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
                });
            });
            dialog::footer(ui, |ui| dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked())
        });
        self.preferences_open = !(close_clicked || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui::startup::begin_frame(&ctx);
        let typing = ctx.egui_wants_keyboard_input() || self.command_palette.is_some() || self.about_open || self.preferences_open;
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
        egui::CentralPanel::default().frame(egui::Frame::NONE).show_inside(ui, |ui| self.no_world(ui));
        ui::panels::drop_overlay(self, &ctx);
        if let Some(action) = ui::palette::show(&ctx, &mut self.command_palette, &self.keymap, |action: Action| (action.icon(), action.is_built())) {
            self.pending.push(action);
        }
        self.keymap.window(&ctx, &mut self.shortcuts_open);
        self.about(&ctx);
        self.preferences(&ctx);
        welcome::show(self, &ctx);
        if !self.pending.is_empty() {
            for action in std::mem::take(&mut self.pending) {
                self.run(&ctx, action);
            }
            ctx.request_repaint();
        }
        let script_done = self.script.as_ref().is_none_or(Script::done);
        if let Some(screenshot) = &mut self.screenshot {
            // a few frames first: icons load and panels settle
            screenshot.end_frame(&ctx, script_done && ctx.cumulative_frame_nr() > 8);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(script) = &mut self.script {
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
        storage.set_string("language", self.language_at_next_start.code().into());
    }
}
