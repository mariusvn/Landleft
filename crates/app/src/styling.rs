//! Drafts, publications and text files of the styles.

use crate::action::Action;
use crate::app::App;
use crate::lore::lasting;
use crate::panels::Layout;
use crate::timeline::date_text;
use crate::tool::Tool;
use crate::world_styles::WorldStyles;
use egui::{Context, RichText, Ui};
use i18n::tr;
use map::{Style, StyleError, StyleFile};
use server::Reach;
use session::{AddIcon, Asked, Documents, Session};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use store::Right;
use ui::bars;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::theme;

/// Between two looks at the text file.
const FILE_PERIOD: Duration = Duration::from_millis(500);
/// A new style is usually there after a few milliseconds: until then nothing is greyed out, nor said.
const LATE: Duration = Duration::from_millis(300);

pub const TOOL: Tool = Tool {
    actions: &[
        Action::Undo,
        Action::Redo,
        Action::NewStyle,
        Action::ImportStyle,
        Action::ExportStyle,
        Action::PublishStyle,
        Action::DiscardStyle,
        Action::OpenStyleFile,
        Action::CopyDraftAddress,
    ],
    run: |app, ctx, action| match action {
        Action::Undo | Action::Redo if app.layout == Layout::Lore => app.undo_lore(ctx, action),
        _ => app.run_style_action(ctx, action),
    },
    unavailable: |app, action| {
        if app.layout == Layout::Lore && matches!(action, Action::Undo | Action::Redo) {
            return app.lore_undo_unavailable(action);
        }
        let Some(styles) = app.styles() else { return Some(tr!("Open a world first")) };
        if !matches!(action, Action::ExportStyle | Action::CopyDraftAddress) && let Some(refusal) = app.style_refusal() {
            return Some(refusal);
        }
        match action {
            Action::Undo if styles.steps(&app.live).0 == 0 => Some(tr!("Nothing to undo")),
            Action::Redo if styles.steps(&app.live).1 == 0 => Some(tr!("Nothing to redo")),
            Action::PublishStyle if styles.shown().draft.is_none() && styles.is_served() => Some(tr!("Everything is published")),
            Action::DiscardStyle if styles.shown().draft.is_none() => Some(tr!("Everything is published")),
            Action::CopyDraftAddress if app.server_address().is_none() => Some(tr!("The server is stopped")),
            _ => None,
        }
    },
    frame: |app, ctx| {
        app.follow_styles(ctx);
        app.new_style_dialog(ctx);
        app.remove_style_dialog(ctx);
        app.others_dialog(ctx);
    },
    on_world: |app, _| {
        let is_direct = app.tools.styling.is_direct;
        app.tools.styling = State { is_direct, ..Default::default() };
        if says_late(&app.status) {
            app.status = None;
        }
    },
    on_news: |app, news| {
        app.with_styles(|styles, _, _| styles.came(news));
    },
    is_busy: |app| app.styles().is_some_and(|styles| !styles.is_settled()),
    preferences: |app, ui| {
        dialog::label(ui, tr!("Style"));
        ui.checkbox(&mut app.tools.styling.is_direct, tr!("Publish style changes directly"));
        ui.end_row();
    },
    restore: |app, storage| app.tools.styling.is_direct = storage.get_string("publish_directly").as_deref() == Some("on"),
    save: |app, storage| storage.set_string("publish_directly", if app.tools.styling.is_direct { "on" } else { "off" }.into()),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// Each change is published at once.
    is_direct: bool,
    /// The name typed for a new style while it is asked for.
    new_name: Option<String>,
    is_removing: bool,
    /// Waits for an answer: somebody else worked on the draft too.
    asked: Option<DraftChange>,
    file: Option<TextFile>,
    /// The status bar says that a new style is late, in place of this.
    is_late_told: bool,
    told_before: Option<(String, bool)>,
}

fn late_style() -> &'static str {
    tr!("The new style comes as soon as the world file is free")
}

fn says_late(status: &Option<(String, bool)>) -> bool {
    status.as_ref().is_some_and(|status| status.0 == late_style())
}

/// What replaces a draft, whoever worked on it.
#[derive(Clone, Copy)]
enum DraftChange {
    Publish,
    Discard,
    /// None: by what the program came with.
    TakeBack(Option<i64>),
}

/// The style in the text editor of the system.
struct TextFile {
    path: PathBuf,
    word: String,
    /// As we last read or wrote it.
    text: String,
    modified: Option<SystemTime>,
    looked_at: Instant,
    /// `WorldStyles::own_version` when the file and the window said the same. What others change does not go to the file: an editor
    /// would write over it at the next save.
    version: u64,
    /// The last good one that was read or written there. What a save changes is told from it.
    style: Style,
    errors: Vec<StyleError>,
    save: Option<Save>,
}

/// What an editor has just written, until the drawings it changed are in the world.
struct Save {
    before: Style,
    after: Style,
    /// Each with the name it has in the text.
    adding: Vec<(String, Asked<String>)>,
    /// The names they got: a drawing that changed has another one.
    names: BTreeMap<String, String>,
    /// The name of one that was not taken, and why.
    refused: Option<(String, String)>,
}

impl Save {
    fn is_done(&mut self) -> bool {
        self.adding.retain_mut(|(name, asked)| {
            match asked.finished() {
                None => return true,
                Some(Ok(made)) if made == *name => {}
                Some(Ok(made)) => drop(self.names.insert(name.clone(), made)),
                Some(Err(refusal)) => self.refused = Some((name.clone(), refusal.to_string())),
            }
            false
        });
        self.adding.is_empty()
    }
}

/// The style on screen, with the icons of the world that it uses.
fn file_of(styles: &WorldStyles) -> StyleFile {
    StyleFile { style: styles.style().clone(), drawings: styles.icons.drawings_of(styles.style()) }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|file| file.modified()).ok()
}

impl TextFile {
    fn write(&mut self, file: StyleFile) -> std::io::Result<()> {
        let text = file.to_string();
        std::fs::write(&self.path, &text)?;
        (self.text, self.style, self.modified) = (text, file.style, modified(&self.path));
        Ok(())
    }

    /// What it was and what the editor made of it since the last time, or the first thing that is wrong in it: all of them are kept.
    fn read_again(&mut self) -> Option<Result<(Style, StyleFile), StyleError>> {
        let now = modified(&self.path);
        if now == self.modified {
            return None;
        }
        // being written, or away for a moment: some editors replace the file
        let text = std::fs::read_to_string(&self.path).ok().filter(|text| !text.trim().is_empty())?;
        self.modified = now;
        if text == self.text {
            return None;
        }
        let (file, errors) = StyleFile::parse(&text);
        self.text = text;
        self.errors = errors;
        if let Some(error) = self.errors.first() {
            return Some(Err(error.clone()));
        }
        Some(Ok((std::mem::replace(&mut self.style, file.style.clone()), file)))
    }
}

/// Greys out what `add` shows if there is a refusal, and says why.
pub fn allowed(ui: &mut Ui, refusal: Option<&str>, add: impl FnOnce(&mut Ui)) {
    let shown = ui.add_enabled_ui(refusal.is_none(), add);
    if let Some(refusal) = refusal {
        shown.response.on_hover_text(refusal);
    }
}

/// With the program the system has for texts.
fn open_in_text_editor(path: &Path) -> std::io::Result<()> {
    let (program, options): (_, &[&str]) = match std::env::consts::OS {
        "windows" => ("explorer", &[]),
        "macos" => ("open", &["-t"]),
        _ => ("xdg-open", &[]),
    };
    let mut opener = std::process::Command::new(program).args(options).arg(path).spawn()?;
    // it leaves at once; someone has to take note of it
    std::thread::spawn(move || opener.wait());
    Ok(())
}

impl App {
    pub fn styles(&self) -> Option<&WorldStyles> {
        self.world.as_ref().map(|world| &world.styles)
    }

    fn with_styles<T>(&mut self, act: impl FnOnce(&mut WorldStyles, &Session, &mut Documents) -> T) -> Option<T> {
        let world = self.world.as_mut()?;
        Some(act(&mut world.styles, &world.session, &mut self.live))
    }

    /// At the start of each frame, once the news are known.
    pub fn hear_styles(&mut self) {
        self.with_styles(|styles, _, live| styles.hear(live));
    }

    /// Before the world closes.
    pub fn send_styles(&mut self) {
        self.with_styles(|styles, _, live| styles.send(live));
    }

    /// What the window shows, draft included.
    pub fn style(&self) -> Option<&Style> {
        self.styles().map(WorldStyles::style)
    }

    /// Why no style can be changed. None: they can.
    pub fn style_refusal(&self) -> Option<&'static str> {
        let is_late = self.styles().and_then(WorldStyles::adding_since).is_some_and(|since| since.elapsed() >= LATE);
        self.right_refusal().or_else(|| is_late.then(late_style))
    }

    /// Why this window may not change styles. None: it may.
    fn right_refusal(&self) -> Option<&'static str> {
        self.world.as_ref()?.session.check(Right::Styles).err().map(|refusal| lasting(refusal.to_string()))
    }

    /// Changes the draft: one undo step for each name while the mouse is held.
    pub fn edit_style(&mut self, step: &'static str, change: impl FnOnce(&mut Style)) {
        // what does it is greyed out; the right can leave while it is being done, and a new style is not late at once
        let is_adding = self.styles().is_some_and(|styles| styles.adding_since().is_some());
        if let Some(refusal) = self.right_refusal().or_else(|| is_adding.then(late_style)) {
            self.status = Some((refusal.into(), true));
            return;
        }
        self.with_styles(|styles, _, live| styles.edit(live, step, change));
    }

    /// Takes back the last change of this window to the style on screen, or does it again.
    pub fn step_back_style(&mut self, is_redo: bool) {
        self.with_styles(|styles, _, live| styles.step_back(live, is_redo));
    }

    /// What is wrong in the text file being edited; the last good style is still shown.
    pub fn style_errors(&self) -> &[StyleError] {
        self.tools.styling.file.as_ref().map_or(&[], |file| &file.errors)
    }

    fn choose_style(&mut self, at: usize) {
        let is_direct = self.tools.styling.is_direct && self.style_refusal().is_none();
        self.with_styles(|styles, session, live| {
            styles.choose(session, live, at);
            if is_direct {
                styles.publish(session, live, true);
            }
        });
    }

    /// Asks first if it is also about what somebody else did.
    fn ask_to_change_draft(&mut self, change: DraftChange) {
        if self.styles().is_some_and(|styles| !styles.other_writers().is_empty()) {
            self.tools.styling.asked = Some(change);
        } else {
            self.change_draft(change);
        }
    }

    fn change_draft(&mut self, change: DraftChange) {
        self.with_styles(|styles, session, live| match change {
            DraftChange::Publish => styles.publish(session, live, false),
            DraftChange::Discard => styles.discard(session, live),
            DraftChange::TakeBack(number) => styles.take_back(session, live, number),
        });
    }

    fn run_style_action(&mut self, ctx: &Context, action: Action) {
        let Some(styles) = self.styles() else { return };
        match action {
            Action::Undo => self.step_back_style(false),
            Action::Redo => self.step_back_style(true),
            Action::PublishStyle => self.ask_to_change_draft(DraftChange::Publish),
            Action::DiscardStyle if styles.shown().published.is_none() => self.tools.styling.is_removing = true,
            Action::DiscardStyle => self.ask_to_change_draft(DraftChange::Discard),
            Action::NewStyle => {
                let name = styles.free_name(styles.shown().label());
                self.tools.styling.new_name = Some(name);
            }
            Action::ImportStyle => {
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Map styles"), &["style", "txt"]).pick_file()
                    && let Some(result) = self.with_styles(|styles, session, _| import(styles, session, &path))
                {
                    self.status = Some(result.map_or_else(|e| (e, true), |message| (message, false)));
                }
            }
            // they would be left out of the file
            Action::ExportStyle | Action::OpenStyleFile if styles.is_missing_icons() => {
                self.status = Some((tr!("The icons of this style are still on their way. Try again in a moment.").into(), true));
            }
            Action::ExportStyle => {
                let (text, name) = (file_of(styles).to_string(), format!("{}.style", styles.shown().word));
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Map styles"), &["style"]).set_file_name(name).save_file() {
                    let written = std::fs::write(&path, text);
                    self.status = Some(match written {
                        Ok(()) => (tr!("{path} was created", path = path.display()), false),
                        Err(e) => (format!("{}: {e}", path.display()), true),
                    });
                }
            }
            Action::OpenStyleFile => {
                if let Err(e) = self.open_style_file() {
                    self.status = Some((e.to_string(), true));
                }
            }
            Action::CopyDraftAddress => {
                let word: String = form_urlencoded::byte_serialize(styles.shown().word.as_bytes()).collect();
                let path = format!("tiles/{word}/draft/{{z}}/{{x}}/{{y}}.png");
                self.copy_draft_address(ctx, &path);
            }
            _ => {}
        }
        ctx.request_repaint();
    }

    /// With the personal address of the owner, if one was made: once the world is open to others, a map program that does not log in needs it.
    fn copy_draft_address(&mut self, ctx: &Context, path: &str) {
        let (Some(world), Some(server)) = (&self.world, self.server_address()) else { return };
        let reach = self.chosen_reach().0;
        // the owner is the first account of a world
        let key = self.tools.serving.personal_keys.of(&world.id, 1).filter(|_| reach == Reach::Network);
        let personal = key.map_or(String::new(), |key| format!("k/{key}/"));
        ctx.copy_text(format!("{}/{personal}{path}", server.trim_end_matches('/')));
        let told = match reach {
            _ if world.afar.is_some() => tr!("Address copied. Only programs that log in can use it."),
            Reach::ThisComputer => tr!("Address copied"),
            Reach::Network if !personal.is_empty() => tr!("Address copied. Whoever has it acts in your name: keep it for yourself."),
            Reach::Network => tr!("Address copied. A program that does not log in, such as JOSM, needs a personal address: make one in Connect an Editor."),
            Reach::Internet => tr!("Address copied. Only programs that log in can use it over the internet."),
        };
        self.status = Some((told.into(), false));
    }

    fn open_style_file(&mut self) -> std::io::Result<()> {
        let Some(world) = &self.world else { return Ok(()) };
        let folder = std::env::temp_dir().join(format!("landleft-{}", world.id));
        std::fs::create_dir_all(&folder)?;
        let word = world.styles.shown().word.clone();
        // texts have a program on every system, styles have none
        let path = folder.join(format!("{word}.style.txt"));
        let mut file = TextFile { path, word, text: String::new(), modified: None, looked_at: Instant::now(), version: world.styles.own_version, style: Style::default(), errors: vec![], save: None };
        file.write(file_of(&world.styles))?;
        open_in_text_editor(&file.path)?;
        self.tools.styling.file = Some(file);
        Ok(())
    }

    fn follow_styles(&mut self, ctx: &Context) {
        // of the text file: it goes to its own style, whichever one is coming
        let refusal = self.right_refusal();
        let State { is_direct, file, is_late_told, told_before, .. } = &mut self.tools.styling;
        let Some(world) = &mut self.world else { return };
        let (styles, session, live) = (&mut world.styles, &world.session, &mut self.live);
        let is_mouse_held = ctx.input(|input| input.pointer.any_down());
        if let Some(file) = file {
            if file.save.is_none() && file.looked_at.elapsed() >= FILE_PERIOD {
                file.looked_at = Instant::now();
                let had_errors = !file.errors.is_empty();
                match file.read_again() {
                    None => {}
                    Some(Err(error)) => self.status = Some((format!("{}: {error}", file.path.display()), true)),
                    Some(Ok((before, StyleFile { style: after, drawings }))) => {
                        if let Some(refusal) = refusal {
                            self.status = Some((refusal.into(), true));
                        } else {
                            let is_new = |(name, svg): &(String, String)| after.own_icons().any(|used| used == name) && styles.icons.svg(name).is_none_or(|known| *known != *svg.as_bytes());
                            let add = |(name, svg): (String, String)| (name.clone(), session.change(AddIcon { file_name: name, svg: svg.into_bytes() }));
                            let adding = drawings.into_iter().filter(is_new).map(add).collect();
                            file.save = Some(Save { before, after, adding, names: BTreeMap::new(), refused: None });
                        }
                        if had_errors && refusal.is_none() {
                            self.status = None;
                        }
                    }
                }
            }
            if let Some(Save { before, mut after, names, refused, .. }) = file.save.take_if(Save::is_done) {
                if let Some((name, reason)) = refused {
                    let line = file.text.lines().position(|line| line.trim().strip_prefix("drawing").is_some_and(|rest| rest.trim() == name)).map_or(1, |at| at + 1);
                    let error = StyleError { line, message: format!("{name}: {reason}") };
                    self.status = Some((format!("{}: {error}", file.path.display()), true));
                    // the next save is told from what the window still shows
                    (file.style, file.errors) = (before, vec![error]);
                } else if let Some(at) = styles.all().iter().position(|style| style.word == file.word) {
                    after.rename_icons(&names);
                    styles.choose(session, live, at);
                    styles.edit(live, "Open the Text File", |style| *style = style.with_changes(&before, &after));
                    // otherwise the text gets the new names
                    if names.is_empty() {
                        file.version = styles.own_version;
                    }
                }
            }
            // a text with errors is someone's work: it is left alone; and a drawing that is still on its way would disappear from it
            if !is_mouse_held && file.save.is_none() && !styles.is_missing_icons() && file.version != styles.own_version && file.errors.is_empty() && file.modified == modified(&file.path) && styles.shown().word == file.word {
                file.version = styles.own_version;
                let now = file_of(styles);
                if now.to_string() != file.text && let Err(e) = file.write(now) {
                    self.status = Some((format!("{}: {e}", file.path.display()), true));
                }
            }
            ctx.request_repaint_after(FILE_PERIOD);
        }
        let problem = styles.follow(ctx, session, live, is_mouse_held, *is_direct);
        let until_late = styles.adding_since().map(|since| LATE.saturating_sub(since.elapsed()));
        if let Some(rest) = until_late.filter(|rest| !rest.is_zero()) {
            ctx.request_repaint_after(rest);
        }
        if until_late.is_none() {
            *is_late_told = false;
            let before = told_before.take();
            // also when only a refused change said it
            if says_late(&self.status) {
                self.status = before;
            }
        } else if until_late.is_some_and(|rest| rest.is_zero()) && !*is_late_told {
            *is_late_told = true;
            if !says_late(&self.status) {
                *told_before = self.status.replace((late_style().into(), false));
            }
        }
        if let Some(problem) = problem {
            self.status = Some((problem, true));
        }
    }

    fn new_style_dialog(&mut self, ctx: &Context) {
        let Some(name) = &mut self.tools.styling.new_name else { return };
        let ((is_made, is_cancelled), x_clicked) = dialog::modal(ctx, "new_style", 340.0, DialogHeader::new(tr!("New Style")), |ui| {
            dialog::body(ui, |ui| {
                dialog::label(ui, tr!("Name"));
                let field = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                if ctx.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                dialog::hint(ui, tr!("It is not on the map of the others until it is published."));
            });
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                let can_be_made = !name.trim().is_empty();
                let is_made = dialog::button(ui, tr!("Create"), ButtonKind::Primary, can_be_made).clicked() || can_be_made && ctx.input(|input| input.key_pressed(egui::Key::Enter));
                (is_made, is_cancelled)
            })
        });
        let name = name.trim().to_string();
        if is_made {
            self.with_styles(|styles, session, _| {
                let mut style = styles.style().clone();
                style.name = name;
                styles.add(session, style, vec![]);
            });
        }
        if is_made || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.tools.styling.new_name = None;
        }
    }

    fn remove_style_dialog(&mut self, ctx: &Context) {
        if !self.tools.styling.is_removing {
            return;
        }
        let Some((name, others)) = self.styles().map(|styles| (styles.shown().label().to_string(), styles.other_writers())) else { return };
        let ((is_removed, is_cancelled), x_clicked) = dialog::modal(ctx, "remove_style", 380.0, DialogHeader::new(tr!("Discard Changes")), |ui| {
            dialog::body(ui, |ui| {
                ui.label(tr!("{name} was never published: discarding it removes it from this world.", name = name));
                if !others.is_empty() {
                    ui.label(tr!("Also changed by {names}", names = others));
                }
            });
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                (dialog::button(ui, tr!("Remove"), ButtonKind::Danger, true).clicked(), is_cancelled)
            })
        });
        if is_removed {
            self.change_draft(DraftChange::Discard);
        }
        self.tools.styling.is_removing = !(is_removed || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(egui::Key::Escape)));
    }

    /// Who else worked on the draft, before all of it is published or leaves.
    fn others_dialog(&mut self, ctx: &Context) {
        let (Some(change), Some(others)) = (self.tools.styling.asked, self.styles().map(WorldStyles::other_writers)) else { return };
        let (title, consequence, label, kind) = match change {
            DraftChange::Publish => (tr!("Publish"), tr!("Publishing gives these changes too."), tr!("Publish"), ButtonKind::Primary),
            DraftChange::Discard => (tr!("Discard Changes"), tr!("These changes leave too, for everybody. Undo brings them back."), tr!("Discard"), ButtonKind::Danger),
            DraftChange::TakeBack(_) => (tr!("Take Back a Publication"), tr!("These changes leave too, for everybody. Undo brings them back."), tr!("Take Back"), ButtonKind::Danger),
        };
        let ((is_agreed, is_cancelled), x_clicked) = dialog::modal(ctx, "others_draft", 380.0, DialogHeader::new(title), |ui| {
            dialog::body(ui, |ui| {
                ui.label(tr!("Also changed by {names}", names = others));
                ui.label(consequence);
            });
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                (dialog::button(ui, label, kind, true).clicked(), is_cancelled)
            })
        });
        if is_agreed || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.tools.styling.asked = None;
        }
        if is_agreed {
            self.change_draft(change);
        }
    }

    // ---------------- menu and toolbar ----------------

    pub fn style_menu(&mut self, ui: &mut Ui) {
        use Action::*;
        let mut chosen = None;
        if let Some(styles) = self.styles() {
            for (at, style) in styles.all().iter().enumerate() {
                if bars::menu_line(ui, None, style.label(), String::new(), true, style.word == styles.shown().word).clicked() {
                    chosen = Some(at);
                }
            }
            ui.separator();
        }
        if let Some(at) = chosen {
            self.choose_style(at);
        }
        self.menu_groups(ui, &[&[NewStyle, ImportStyle, ExportStyle], &[PublishStyle, DiscardStyle]]);
        self.publications_menu(ui);
        self.menu_groups(ui, &[&[], &[OpenStyleFile, CopyDraftAddress]]);
    }

    fn publications_menu(&mut self, ui: &mut Ui) {
        let Some(shown) = self.styles().map(WorldStyles::shown) else { return };
        let refusal = self.style_refusal();
        let mut chosen = None;
        let mut publications: Vec<(Option<i64>, String)> = shown.publications.iter().rev().map(|&(number, at)| (Some(number), date_text(at))).collect();
        if map::built_in_styles().iter().any(|style| style.0 == shown.word) {
            publications.push((None, tr!("Original").into()));
        }
        ui.add_enabled_ui(refusal.is_none() && !publications.is_empty(), |ui| {
            let menu = ui.menu_button((bars::menu_icon(None), tr!("Take Back a Publication")), |ui| {
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for (number, label) in publications {
                        if bars::menu_line(ui, None, &label, String::new(), true, false).clicked() {
                            chosen = Some(number);
                        }
                    }
                });
            });
            if let Some(refusal) = refusal {
                menu.response.on_disabled_hover_text(refusal);
            }
        });
        if let Some(number) = chosen {
            self.ask_to_change_draft(DraftChange::TakeBack(number));
        }
    }

    /// At the right end of the toolbar, from right to left.
    pub fn style_bar(&mut self, ui: &mut Ui) {
        let Some(styles) = self.styles() else {
            ui.add_enabled_ui(false, |ui| {
                let list = egui::ComboBox::from_id_salt("style").width(131.0).selected_text(tr!("No style")).show_ui(ui, |_| ());
                list.response.on_disabled_hover_text(tr!("Open a world first"));
            });
            return;
        };
        let shown = styles.shown();
        let refusal = self.style_refusal();
        let mut chosen = None;
        egui::ComboBox::from_id_salt("style").width(131.0).selected_text(shown.label()).show_ui(ui, |ui| {
            for (at, style) in styles.all().iter().enumerate() {
                if ui.selectable_label(style.word == shown.word, style.label()).clicked() {
                    chosen = Some(at);
                }
            }
        });
        let (is_changed, is_served, other_writers) = (shown.draft.is_some(), styles.is_served(), styles.other_writers());
        if is_changed || !is_served {
            let others = tr!("Others see {name}", name = styles.served().label());
            let (state, actions): (_, &[Action]) =
                if is_changed { (tr!("Unpublished changes"), &[Action::PublishStyle, Action::DiscardStyle, Action::ModeCompare]) } else { (tr!("Only in this window"), &[Action::PublishStyle]) };
            ui.add_space(9.0);
            ui.spacing_mut().item_spacing.x = 7.0;
            // on a narrow window they are in the menu
            if ui.available_width() > 330.0 {
                for &action in actions {
                    let (label, kind) = match action {
                        Action::PublishStyle => (tr!("Publish"), ButtonKind::Primary),
                        Action::DiscardStyle => (tr!("Discard"), ButtonKind::Plain),
                        _ => (tr!("Compare"), ButtonKind::Plain),
                    };
                    let refusal = refusal.filter(|_| action != Action::ModeCompare);
                    let mut button = dialog::button(ui, label, kind, refusal.is_none()).on_disabled_hover_text(refusal.unwrap_or_default());
                    if !other_writers.is_empty() && action != Action::ModeCompare {
                        button = button.on_hover_text(tr!("Also changed by {names}", names = other_writers));
                    }
                    if button.clicked() {
                        self.pending.push(action);
                    }
                }
            }
            if ui.available_width() > 130.0 {
                ui.label(RichText::new(state).color(theme::WARN)).on_hover_text(others);
            }
        }
        if let Some(at) = chosen {
            self.choose_style(at);
        }
    }
}

/// Adds the style of a file. Lines that cannot be used are left out, and told.
fn import(styles: &mut WorldStyles, session: &Session, path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (StyleFile { style, drawings }, errors) = StyleFile::parse(&text);
    if style.rules().is_empty() {
        return Err(tr!("{path} is not a map style", path = path.display()));
    }
    styles.add(session, style, drawings);
    match errors.first() {
        None => Ok(tr!("{path} was imported", path = path.display())),
        Some(first) => Err(tr!("{path} was imported without {count} lines that are not understood, the first: {error}", path = path.display(), count = errors.len(), error = first)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_in_the_text_file_keeps_the_last_good_style() {
        let directory = tempfile::tempdir().unwrap();
        let mut file = TextFile { path: directory.path().join("a.style.txt"), word: "a".into(), text: String::new(), modified: None, looked_at: Instant::now(), version: 0, style: Style::default(), errors: vec![], save: None };
        file.write(StyleFile { style: Style::night(), drawings: vec![] }).unwrap();
        assert!(file.read_again().is_none());
        let mut save = |text: &str| {
            std::fs::write(&file.path, text).unwrap();
            // two saves in the same instant look like one
            file.modified = None;
            let read = file.read_again().and_then(Result::ok).map(|(_, file)| file.style.name);
            (read, file.errors.iter().map(|error| error.line).collect::<Vec<_>>())
        };
        assert_eq!(save("style A\nglow #fff"), (None, vec![2]));
        assert_eq!(save(""), (None, vec![2]));
        assert_eq!(save("style A\n\ncolour sea #fff"), (Some("A".into()), vec![]));
    }
}
