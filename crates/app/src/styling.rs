//! Drafts, publications and text files of the styles.

use crate::action::Action;
use crate::app::App;
use crate::panels::Layout;
use crate::timeline::date_text;
use crate::tool::Tool;
use crate::world_styles::WorldStyles;
use egui::{Context, RichText, Ui};
use i18n::tr;
use map::{Style, StyleError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use ui::bars;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::theme;

/// Between two looks at the text file.
const FILE_PERIOD: Duration = Duration::from_millis(500);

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
        match action {
            Action::Undo if !styles.can_undo() => Some(tr!("Nothing to undo")),
            Action::Redo if !styles.can_redo() => Some(tr!("Nothing to redo")),
            Action::PublishStyle if styles.shown().draft.is_none() && styles.is_served() => Some(tr!("Everything is published")),
            Action::DiscardStyle if styles.shown().draft.is_none() => Some(tr!("Everything is published")),
            _ => None,
        }
    },
    frame: |app, ctx| {
        app.follow_styles(ctx);
        app.new_style_dialog(ctx);
        app.remove_style_dialog(ctx);
    },
    on_world: |app, _| {
        let is_direct = app.tools.styling.is_direct;
        app.tools.styling = State { is_direct, ..Default::default() };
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
    file: Option<TextFile>,
}

/// The style in the text editor of the system.
struct TextFile {
    path: PathBuf,
    word: String,
    /// As we last read or wrote it.
    text: String,
    modified: Option<SystemTime>,
    looked_at: Instant,
    /// `WorldStyles::version` when the file and the window said the same.
    version: u64,
    errors: Vec<StyleError>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|file| file.modified()).ok()
}

impl TextFile {
    fn write(&mut self, text: String) -> std::io::Result<()> {
        std::fs::write(&self.path, &text)?;
        (self.text, self.modified) = (text, modified(&self.path));
        Ok(())
    }

    /// What the editor saved since the last time, or the first thing that is wrong in it: all of them are kept.
    fn read_again(&mut self) -> Option<Result<Style, StyleError>> {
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
        let (style, errors) = Style::parse(&text);
        self.text = text;
        self.errors = errors;
        Some(self.errors.first().map_or(Ok(style), |error| Err(error.clone())))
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

    fn styles_mut(&mut self) -> Option<&mut WorldStyles> {
        self.world.as_mut().map(|world| &mut world.styles)
    }

    /// What the window shows, draft included.
    pub fn style(&self) -> Option<&Style> {
        self.styles().map(WorldStyles::style)
    }

    /// Changes the draft: one undo step for each name while the mouse is held.
    pub fn edit_style(&mut self, step: &'static str, change: impl FnOnce(&mut Style)) {
        if let Some(styles) = self.styles_mut() {
            styles.edit(step, change);
        }
    }

    /// What is wrong in the text file being edited; the last good style is still shown.
    pub fn style_errors(&self) -> &[StyleError] {
        self.tools.styling.file.as_ref().map_or(&[], |file| &file.errors)
    }

    fn choose_style(&mut self, at: usize) {
        let is_direct = self.tools.styling.is_direct;
        if let Some(styles) = self.styles_mut() {
            styles.choose(at);
            if is_direct {
                styles.publish(true);
            }
        }
    }

    fn run_style_action(&mut self, ctx: &Context, action: Action) {
        let Some(styles) = self.styles_mut() else { return };
        match action {
            Action::Undo => styles.undo(),
            Action::Redo => styles.redo(),
            Action::PublishStyle => styles.publish(false),
            Action::DiscardStyle if styles.shown().published.is_none() => self.tools.styling.is_removing = true,
            Action::DiscardStyle => styles.discard(),
            Action::NewStyle => {
                let name = styles.free_name(styles.shown().label());
                self.tools.styling.new_name = Some(name);
            }
            Action::ImportStyle => {
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Map styles"), &["style", "txt"]).pick_file() {
                    let result = import(styles, &path);
                    self.status = Some(result.map_or_else(|e| (e, true), |message| (message, false)));
                }
            }
            Action::ExportStyle => {
                let (text, name) = (styles.style().to_string(), format!("{}.style", styles.shown().word));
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
            _ => {}
        }
        ctx.request_repaint();
    }

    fn open_style_file(&mut self) -> std::io::Result<()> {
        let Some(world) = &self.world else { return Ok(()) };
        let folder = std::env::temp_dir().join(format!("landleft-{}", world.world.id()));
        std::fs::create_dir_all(&folder)?;
        let word = world.styles.shown().word.clone();
        // texts have a program on every system, styles have none
        let path = folder.join(format!("{word}.style.txt"));
        let mut file = TextFile { path, word, text: String::new(), modified: None, looked_at: Instant::now(), version: world.styles.version, errors: vec![] };
        file.write(world.styles.style().to_string())?;
        open_in_text_editor(&file.path)?;
        self.tools.styling.file = Some(file);
        Ok(())
    }

    fn follow_styles(&mut self, ctx: &Context) {
        let State { is_direct, file, .. } = &mut self.tools.styling;
        let Some(styles) = self.world.as_mut().map(|world| &mut world.styles) else { return };
        let is_mouse_held = ctx.input(|input| input.pointer.any_down());
        if let Some(file) = file {
            if file.looked_at.elapsed() >= FILE_PERIOD {
                file.looked_at = Instant::now();
                let had_errors = !file.errors.is_empty();
                match file.read_again() {
                    None => {}
                    Some(Err(error)) => self.status = Some((format!("{}: {error}", file.path.display()), true)),
                    Some(Ok(read)) => {
                        if let Some(at) = styles.all().iter().position(|style| style.word == file.word) {
                            styles.choose(at);
                            styles.edit("Open the Text File", |style| *style = read);
                            file.version = styles.version;
                        }
                        if had_errors {
                            self.status = None;
                        }
                    }
                }
            }
            // a text with errors is someone's work: it is left alone
            if !is_mouse_held && file.version != styles.version && file.errors.is_empty() && file.modified == modified(&file.path) && styles.shown().word == file.word {
                file.version = styles.version;
                let text = styles.style().to_string();
                if text != file.text && let Err(e) = file.write(text) {
                    self.status = Some((format!("{}: {e}", file.path.display()), true));
                }
            }
            ctx.request_repaint_after(FILE_PERIOD);
        }
        if let Some(problem) = styles.follow(is_mouse_held, *is_direct) {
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
                dialog::hint(ui, tr!("Only you see it until it is published."));
            });
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                let can_be_made = !name.trim().is_empty();
                let is_made = dialog::button(ui, tr!("Create"), ButtonKind::Primary, can_be_made).clicked() || can_be_made && ctx.input(|input| input.key_pressed(egui::Key::Enter));
                (is_made, is_cancelled)
            })
        });
        let name = name.trim().to_string();
        if is_made && let Some(styles) = self.styles_mut() {
            let mut style = styles.style().clone();
            style.name = name;
            styles.add(style);
        }
        if is_made || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.tools.styling.new_name = None;
        }
    }

    fn remove_style_dialog(&mut self, ctx: &Context) {
        if !self.tools.styling.is_removing {
            return;
        }
        let Some(name) = self.styles().map(|styles| styles.shown().label().to_string()) else { return };
        let ((is_removed, is_cancelled), x_clicked) = dialog::modal(ctx, "remove_style", 380.0, DialogHeader::new(tr!("Discard Changes")), |ui| {
            dialog::body(ui, |ui| ui.label(tr!("{name} was never published: discarding it removes it from this world.", name = name)));
            dialog::footer(ui, |ui| {
                let is_cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                (dialog::button(ui, tr!("Remove"), ButtonKind::Danger, true).clicked(), is_cancelled)
            })
        });
        if is_removed && let Some(styles) = self.styles_mut() {
            styles.discard();
        }
        self.tools.styling.is_removing = !(is_removed || is_cancelled || x_clicked || ctx.input(|input| input.key_pressed(egui::Key::Escape)));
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
        self.menu_groups(ui, &[&[], &[OpenStyleFile]]);
    }

    fn publications_menu(&mut self, ui: &mut Ui) {
        let Some(shown) = self.styles().map(WorldStyles::shown) else { return };
        let mut publications: Vec<(Option<i64>, String)> = shown.publications.iter().rev().map(|&(number, at)| (Some(number), date_text(at))).collect();
        if map::built_in_styles().iter().any(|style| style.0 == shown.word) {
            publications.push((None, tr!("Original").into()));
        }
        ui.add_enabled_ui(!publications.is_empty(), |ui| {
            ui.menu_button((bars::menu_icon(None), tr!("Take Back a Publication")), |ui| {
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for (number, label) in publications {
                        if bars::menu_line(ui, None, &label, String::new(), true, false).clicked()
                            && let Some(Err(e)) = self.styles_mut().map(|styles| styles.take_back(number))
                        {
                            self.status = Some((e.to_string(), true));
                        }
                    }
                });
            });
        });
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
        let mut chosen = None;
        egui::ComboBox::from_id_salt("style").width(131.0).selected_text(shown.label()).show_ui(ui, |ui| {
            for (at, style) in styles.all().iter().enumerate() {
                if ui.selectable_label(style.word == shown.word, style.label()).clicked() {
                    chosen = Some(at);
                }
            }
        });
        let (is_changed, is_served) = (shown.draft.is_some(), styles.is_served());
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
                    if dialog::button(ui, label, kind, true).clicked() {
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
fn import(styles: &mut WorldStyles, path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (style, errors) = Style::parse(&text);
    if style.rules().is_empty() {
        return Err(tr!("{path} is not a map style", path = path.display()));
    }
    styles.add(style);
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
        let mut file = TextFile { path: directory.path().join("a.style.txt"), word: "a".into(), text: String::new(), modified: None, looked_at: Instant::now(), version: 0, errors: vec![] };
        file.write(Style::night().to_string()).unwrap();
        assert!(file.read_again().is_none());
        let mut save = |text: &str| {
            std::fs::write(&file.path, text).unwrap();
            // two saves in the same instant look like one
            file.modified = None;
            let read = file.read_again().and_then(Result::ok).map(|style| style.name);
            (read, file.errors.iter().map(|error| error.line).collect::<Vec<_>>())
        };
        assert_eq!(save("style A\nglow #fff"), (None, vec![2]));
        assert_eq!(save(""), (None, vec![2]));
        assert_eq!(save("style A\n\ncolour sea #fff"), (Some("A".into()), vec![]));
    }
}
