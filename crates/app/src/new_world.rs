//! New World and Duplicate World: a name, a place, and what it starts as.

use crate::action::Action;
use crate::app::App;
use crate::job::Task;
use crate::reading::Reading;
use crate::tool::Tool;
use egui::{Context, Key, Ui};
use i18n::tr;
use std::path::{Path, PathBuf};
use store::Base;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;

pub const TOOL: Tool = Tool {
    actions: &[Action::NewWorld, Action::DuplicateWorld],
    run: |app, _, action| app.open_new_world_dialog(action == Action::DuplicateWorld),
    unavailable: |app, action| match action {
        Action::DuplicateWorld if app.world.is_none() => Some(tr!("Open a world first")),
        Action::DuplicateWorld if app.tools.new_world.copying.is_running() => Some(tr!("A copy is being made")),
        _ => None,
    },
    frame: |app, ctx| app.new_world_frame(ctx),
    is_busy: |app| app.tools.new_world.copying.is_running(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    dialog: Option<Dialog>,
    pub copying: Reading<Result<PathBuf, String>>,
}

struct Dialog {
    is_copy: bool,
    name: String,
    folder: PathBuf,
    /// With Browse; else the file is named after the world.
    chosen_path: Option<PathBuf>,
    is_land: bool,
    /// A copy that is another world, rather than a backup of this one.
    is_separate: bool,
    /// Of a backup.
    backup_name: String,
    error: Option<String>,
}

/// A name every system accepts for a file.
fn file_name(world_name: &str) -> String {
    let name: String = world_name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let name = name.trim_matches([' ', '.']);
    format!("{}.landleft", if name.is_empty() { "world" } else { name })
}

impl Dialog {
    fn path(&self) -> PathBuf {
        let name = if self.is_copy && !self.is_separate { &self.backup_name } else { &self.name };
        self.chosen_path.clone().unwrap_or_else(|| self.folder.join(file_name(name)))
    }

    fn place_row(&mut self, ui: &mut Ui) {
        dialog::label(ui, tr!("Place"));
        ui.horizontal(|ui| {
            let path = self.path();
            ui.allocate_ui(egui::vec2(310.0, 24.0), |ui| ui.add(egui::Label::new(path.display().to_string()).truncate())).inner.on_hover_text(path.display().to_string());
            if dialog::button(ui, tr!("Browse…"), ButtonKind::Plain, true).clicked() {
                let asked = rfd::FileDialog::new().add_filter(tr!("landleft worlds"), &["landleft"]).set_file_name(path.file_name().unwrap_or_default().to_string_lossy());
                let chosen = asked.set_directory(path.parent().unwrap_or(Path::new("."))).save_file();
                self.chosen_path = chosen.or(self.chosen_path.take());
            }
        });
        ui.end_row();
    }

    /// Whether it was accepted, or given up.
    fn show(&mut self, ctx: &Context) -> Option<bool> {
        let header = if self.is_copy { DialogHeader::new(tr!("Duplicate World")).icon(icon!("duplicate"), dialog::ICON_BLUE) } else { DialogHeader::new(tr!("New World")) };
        let (answer, x_clicked) = dialog::modal(ctx, "new_world", 540.0, header, |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("new_world").num_columns(2).min_col_width(74.0).spacing([16.0, 10.0]).show(ui, |ui| {
                    if self.is_copy {
                        dialog::label(ui, tr!("Make"));
                        dialog::segmented_switch(ui, &mut self.is_separate, [tr!("A backup"), tr!("Another world")]);
                        ui.end_row();
                    }
                    if !self.is_copy || self.is_separate {
                        dialog::label(ui, tr!("Name"));
                        let field = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(394.0));
                        if ui.memory(|memory| memory.focused().is_none()) {
                            field.request_focus();
                        }
                        ui.end_row();
                    }
                    self.place_row(ui);
                    if !self.is_copy {
                        dialog::label(ui, tr!("Starts as"));
                        dialog::segmented_switch(ui, &mut self.is_land, [tr!("Ocean"), tr!("Land")]);
                        ui.end_row();
                    }
                });
                dialog::hint(
                    ui,
                    match (self.is_copy, self.is_separate, self.is_land) {
                        (true, false, _) => tr!("To go back to if something goes wrong. For editors, it is the same world."),
                        (true, true, _) => tr!("Editors never mix the data of the two worlds."),
                        (false, _, false) => tr!("Draw a closed coastline to make the first island."),
                        (false, _, true) => tr!("Draw coastlines to make the seas, water areas for the lakes."),
                    },
                );
                if let Some(error) = &self.error {
                    dialog::error_line(ui, error);
                }
            });
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                let is_named = !self.name.trim().is_empty() || self.is_copy && !self.is_separate;
                let label = if self.is_copy { tr!("Duplicate") } else { tr!("Create") };
                let accepted = dialog::button(ui, label, ButtonKind::Primary, is_named).clicked() || is_named && ui.input(|input| input.key_pressed(Key::Enter));
                if cancelled { Some(false) } else { accepted.then_some(true) }
            })
        });
        if x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) { Some(false) } else { answer }
    }
}

impl App {
    /// Beside the last world, else among the documents of the user.
    fn worlds_folder(&self) -> PathBuf {
        let last = self.recent_worlds.first().and_then(|recent| recent.path.parent()).filter(|folder| folder.is_dir());
        let home = || std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
        let documents = || home().map(|home| home.join("Documents")).filter(|folder| folder.is_dir()).or_else(home);
        last.map(Path::to_path_buf).or_else(documents).unwrap_or_default()
    }

    fn open_new_world_dialog(&mut self, is_copy: bool) {
        let copied = self.world.as_ref().filter(|_| is_copy);
        let folder = copied.and_then(|world| world.here.as_ref()?.world.path().parent()).map_or_else(|| self.worlds_folder(), Path::to_path_buf);
        let copied_name = copied.map(|world| world.name.clone()).unwrap_or_default();
        self.tools.new_world.dialog = Some(Dialog {
            is_copy,
            name: if is_copy { tr!("{name}, copy", name = copied_name) } else { String::new() },
            folder,
            chosen_path: None,
            is_land: false,
            is_separate: false,
            backup_name: format!("{copied_name} {}", jiff::ZonedDateTime::now().strftime("%Y-%m-%d %Hh%M")),
            error: None,
        });
    }

    fn new_world_frame(&mut self, ctx: &Context) {
        match self.tools.new_world.copying.finished() {
            Some(Ok(path)) => self.status = Some((tr!("{path} was created", path = path.display()), false)),
            Some(Err(e)) => self.status = Some((tr!("The world was not duplicated: {error}", error = e), true)),
            None => {}
        }
        let Some(mut dialog) = self.tools.new_world.dialog.take() else { return };
        let path = match dialog.show(ctx) {
            Some(true) => dialog.path(),
            Some(false) => return,
            None => {
                self.tools.new_world.dialog = Some(dialog);
                return;
            }
        };
        // a world is never written over another
        if path.exists() {
            dialog.error = Some(store::Error::AlreadyExists(path).to_string());
            self.tools.new_world.dialog = Some(dialog);
            return;
        }
        let name = dialog.name.trim().to_string();
        if !dialog.is_copy {
            self.start(ctx, Task::Create { name, base: if dialog.is_land { Base::Land } else { Base::Ocean } }, path);
        } else if let Some((world, here)) = self.world.as_ref().and_then(|world| Some((world, world.here.as_ref()?))) {
            self.status = Some((tr!("Duplicating {world}…", world = world.name), false));
            let (world, separate) = (here.world.clone(), dialog.is_separate.then_some(name));
            self.tools.new_world.copying = Reading::start(ctx, move || world.duplicate(&path, separate.as_deref()).map(|_| path).map_err(|e| e.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_named_after_their_world() {
        for (world, file) in [("Bréval", "Bréval.landleft"), ("a/b: \"c\"?", "a-b- -c--.landleft"), (" .. ", "world.landleft"), ("", "world.landleft")] {
            assert_eq!(file_name(world), file);
        }
    }
}
