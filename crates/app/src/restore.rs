//! What a changeset did, in colours on the map; undoing it; restore points.

use crate::action::Action;
use crate::app::App;
use crate::object::{name_of, title};
use crate::outline::Outline;
use crate::reading::Reading;
use crate::timeline::{date_text, short_date_text};
use crate::tool::Tool;
use crate::world_panels::{comment, count_text};
use egui::{Color32, Context, Key, Rect, Stroke, Ui};
use i18n::tr;
use std::collections::{BTreeMap, HashSet};
use store::{Changeset, Data, Db, Kind, LeftBecause, Millis, RestorePoint, Revision, Undo};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;
use ui::theme;

/// Outlined at once. shortcut: those beyond are not shown; to be drawn as a picture when someone misses them.
const MOST_OUTLINES: usize = 3000;
/// What happened to an object, on a map that is mostly light.
const CREATED: Color32 = Color32::from_rgb(0x2a, 0x8a, 0x3c);
const MODIFIED: Color32 = Color32::from_rgb(0x1f, 0x66, 0xc1);
const DELETED: Color32 = Color32::from_rgb(0xc8, 0x36, 0x2e);
/// Objects named in the dialog; the others are counted.
const NAMED: usize = 6;

pub const TOOL: Tool = Tool {
    actions: &[Action::RestorePoints, Action::NewRestorePoint],
    run: |app, _, action| match action {
        Action::RestorePoints => app.tools.restore.is_list_open = true,
        _ => app.tools.restore.new_name = Some(String::new()),
    },
    unavailable: |app, _| match &app.world {
        None => Some(tr!("Open a world first")),
        Some(world) => world.content.uploads.is_empty().then(|| tr!("Nothing here yet")),
    },
    frame: |app, ctx| app.restore_frame(ctx),
    on_map: |app, ui, _, view| {
        let painter = ui.painter_at(view.rect);
        if let Some(shown) = app.tools.restore.shown.as_ref().filter(|shown| Some(shown.changeset) == app.tools.world_panels.chosen) {
            shown.objects.iter().for_each(|(outline, colour)| outline.draw(&painter, view, *colour));
        }
    },
    on_world: |app, _| {
        app.tools.restore = State::default();
        app.read_restore_points();
    },
    is_busy: |app| app.tools.restore.reading_shown.is_running() || app.tools.restore.saving.is_running() || app.tools.restore.dialog.as_ref().is_some_and(|dialog| dialog.planning.is_running()),
    ..Tool::NONE
};

struct Shown {
    changeset: i64,
    objects: Vec<(Outline, Color32)>,
}

#[derive(Clone)]
enum Target {
    Undo(Changeset),
    Back(RestorePoint),
}

struct UndoDialog {
    target: Target,
    /// What was edited since goes back too.
    overwrite: bool,
    planning: Reading<store::Result<Undo>>,
    plan: Option<Undo>,
    /// Named the first time: they leave the plan once they go back too.
    edited_since: Vec<store::Left>,
    error: Option<String>,
}

enum Saved {
    Point,
    /// The message for the status bar.
    World(String),
}

#[derive(Default)]
pub struct State {
    shown: Option<Shown>,
    reading_shown: Reading<store::Result<Shown>>,
    points: Vec<RestorePoint>,
    is_list_open: bool,
    /// Of the restore point being made.
    new_name: Option<String>,
    dialog: Option<UndoDialog>,
    saving: Reading<Result<Saved, String>>,
}

/// Each object once, by what the changeset made of it from beginning to end.
fn objects_of(db: &Db, changeset: i64) -> store::Result<Vec<(Outline, Color32)>> {
    let mut versions: BTreeMap<(Kind, i64), (u32, u32)> = BTreeMap::new();
    for (kind, id, version) in db.changes_of(changeset)? {
        versions.entry((kind, id)).or_insert((version, version)).1 = version;
    }
    let mut changed = Vec::new();
    // nodes that show with their way
    let mut in_ways = HashSet::new();
    for ((kind, id), (first, last)) in versions {
        let Some(after) = db.version(kind, id, last)? else { continue };
        let before = if first > 1 { db.version(kind, id, first - 1)?.filter(|before| before.visible) } else { None };
        let colour = match (&before, after.visible) {
            (None, false) => continue,
            (None, true) => CREATED,
            (Some(_), true) => MODIFIED,
            (Some(_), false) => DELETED,
        };
        for version in [before.as_ref(), Some(&after)].into_iter().flatten() {
            if let Data::Way(nodes) = &version.data {
                in_ways.extend(nodes.iter().copied());
            }
        }
        let is_plain = after.tags.is_empty() && before.is_none_or(|before| before.tags.is_empty());
        changed.push((kind, id, after.revision, colour, is_plain));
    }
    // a relation would light up all its members, changed or not
    let has_places = changed.iter().any(|object| object.0 != Kind::Relation);
    changed.retain(|&(kind, id, _, _, is_plain)| match kind {
        Kind::Node => !(is_plain && in_ways.contains(&id)),
        Kind::Way => true,
        Kind::Relation => !has_places,
    });
    changed.into_iter().take(MOST_OUTLINES).map(|(kind, id, revision, colour, _)| Ok((Outline::of_object(db, kind, id, Some(revision))?, colour))).collect()
}

fn plan(db: &Db, target: &Target, overwrite: bool) -> store::Result<Undo> {
    match target {
        Target::Undo(changeset) => db.undo_of(changeset.id, overwrite),
        Target::Back(point) => db.way_back_to(point.revision),
    }
}

/// Of the changeset that undoes another.
fn undo_comment(target: &Target) -> String {
    match target {
        Target::Undo(changeset) => {
            let quoted: String = comment(changeset).unwrap_or_default().chars().take(150).collect();
            tr!("Undo changeset {id}: {comment}", id = changeset.id, comment = quoted)
        }
        Target::Back(point) => tr!("Back to {name}", name = point.name.chars().take(150).collect::<String>()),
    }
}

impl App {
    fn read_restore_points(&mut self) {
        let Some(world) = &self.world else { return };
        match world.world.read().and_then(|snapshot| snapshot.restore_points()) {
            Ok(points) => self.tools.restore.points = points,
            Err(e) => self.status = Some((e.to_string(), true)),
        }
    }

    /// Asks before undoing a changeset: what would change is read first.
    pub fn ask_undo(&mut self, ctx: &Context, changeset: Changeset) {
        self.ask_to_go_back(ctx, Target::Undo(changeset));
    }

    fn ask_to_go_back(&mut self, ctx: &Context, target: Target) {
        let mut dialog = UndoDialog { target, overwrite: false, planning: Reading::default(), plan: None, edited_since: vec![], error: None };
        self.plan_undo(ctx, &mut dialog);
        self.tools.restore.dialog = Some(dialog);
    }

    fn plan_undo(&self, ctx: &Context, dialog: &mut UndoDialog) {
        let Some(world) = &self.world else { return };
        let (world, target, overwrite) = (world.world.clone(), dialog.target.clone(), dialog.overwrite);
        dialog.plan = None;
        dialog.planning = Reading::start(ctx, move || plan(&*world.read()?, &target, overwrite));
    }

    fn apply_undo(&mut self, ctx: &Context, dialog: &UndoDialog) {
        let (Some(world), Some(shown)) = (&self.world, dialog.plan.clone()) else { return };
        let (world, tiles, target, overwrite) = (world.world.clone(), world.tiles.clone(), dialog.target.clone(), dialog.overwrite);
        self.tools.restore.saving = Reading::start(ctx, move || {
            let apply = || -> store::Result<bool> {
                let owner = world.read()?.users()?.first().map(|user| user.id);
                let mut edit = world.write()?;
                // only what was read and accepted
                if plan(&edit, &target, overwrite)? != shown {
                    return Ok(false);
                }
                edit.apply_undo(owner.unwrap_or(1), &shown, &undo_comment(&target))?;
                edit.commit()?;
                Ok(true)
            };
            if !apply().map_err(|e| e.to_string())? {
                return Err(tr!("The world has just changed. Look again at what will be undone.").into());
            }
            if let Err(e) = tiles.world_changed() {
                log::error!("tiles after an undo: {e}");
            }
            Ok(Saved::World(match &target {
                Target::Undo(_) => tr!("The changeset is undone").into(),
                Target::Back(point) => tr!("The world is back to {name}", name = point.name),
            }))
        });
    }

    fn change_points(&mut self, ctx: &Context, change: impl FnOnce(&mut store::Edit) -> store::Result<()> + Send + 'static) {
        let Some(world) = self.world.as_ref().map(|world| world.world.clone()) else { return };
        self.tools.restore.saving = Reading::start(ctx, move || {
            let save = || -> store::Result<Saved> {
                let mut edit = world.write()?;
                change(&mut edit)?;
                edit.commit()?;
                Ok(Saved::Point)
            };
            save().map_err(|e| e.to_string())
        });
    }

    fn restore_frame(&mut self, ctx: &Context) {
        self.follow_chosen_changeset(ctx);
        match self.tools.restore.saving.finished() {
            Some(Ok(Saved::Point)) => self.read_restore_points(),
            Some(Ok(Saved::World(message))) => {
                (self.tools.restore.dialog, self.status) = (None, Some((message, false)));
                self.show_past(None);
            }
            Some(Err(e)) => match self.tools.restore.dialog.take() {
                Some(mut dialog) => {
                    self.plan_undo(ctx, &mut dialog);
                    dialog.error = Some(e);
                    self.tools.restore.dialog = Some(dialog);
                }
                None => self.status = Some((e, true)),
            },
            None => {}
        }
        self.points_dialog(ctx);
        self.new_point_dialog(ctx);
        self.undo_dialog(ctx);
    }

    /// One at a time: whatever is chosen meanwhile is read next.
    fn follow_chosen_changeset(&mut self, ctx: &Context) {
        match self.tools.restore.reading_shown.finished() {
            Some(Ok(shown)) => self.tools.restore.shown = Some(shown),
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        let (Some(chosen), Some(world)) = (self.tools.world_panels.chosen, &self.world) else { return };
        let restore = &mut self.tools.restore;
        if restore.reading_shown.is_running() || restore.shown.as_ref().is_some_and(|shown| shown.changeset == chosen) {
            return;
        }
        let world = world.world.clone();
        // even if it cannot be read: once is enough
        restore.shown = Some(Shown { changeset: chosen, objects: vec![] });
        restore.reading_shown = Reading::start(ctx, move || Ok(Shown { changeset: chosen, objects: objects_of(&*world.read()?, chosen)? }));
    }

    fn undo_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.tools.restore.dialog.take() else { return };
        match dialog.planning.finished() {
            Some(Ok(plan)) => {
                if !dialog.overwrite {
                    dialog.edited_since = plan.left.iter().filter(|left| left.because == LeftBecause::EditedSince).cloned().collect();
                }
                dialog.plan = Some(plan);
            }
            Some(Err(e)) => dialog.error = Some(e.to_string()),
            None => {}
        }
        let is_saving = self.tools.restore.saving.is_running();
        let was_overwrite = dialog.overwrite;
        let is_undo = matches!(dialog.target, Target::Undo(_));
        let header = DialogHeader::new(if is_undo { tr!("Undo This Changeset") } else { tr!("Bring the World Back") }).icon(icon!("undo"), dialog::ICON_BLUE);
        let (answer, x_clicked) = dialog::modal(ctx, "undo", 510.0, header, |ui| {
            dialog::body(ui, |ui| dialog.body(ui));
            dialog::footer(ui, |ui| {
                // in French, "Cancel" and "Undo" are one word
                let cancelled = dialog::button(ui, tr!("Change Nothing"), ButtonKind::Plain, !is_saving).clicked().then_some(false);
                let can_apply = !is_saving && dialog.plan.as_ref().is_some_and(|plan| !plan.changes.is_empty());
                let label = if is_undo { tr!("Undo Changeset") } else { tr!("Bring It Back") };
                cancelled.or(dialog::button(ui, label, ButtonKind::Primary, can_apply).clicked().then_some(true))
            })
        });
        if !is_saving && (answer == Some(false) || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape))) {
            return;
        }
        if dialog.overwrite != was_overwrite {
            self.plan_undo(ctx, &mut dialog);
        }
        if answer == Some(true) {
            dialog.error = None;
            self.apply_undo(ctx, &dialog);
        }
        self.tools.restore.dialog = Some(dialog);
    }

    fn points_dialog(&mut self, ctx: &Context) {
        if !self.tools.restore.is_list_open {
            return;
        }
        enum Choice {
            Show(Revision),
            Back(RestorePoint),
            Forget(i64),
            New,
            Close,
        }
        let points = self.tools.restore.points.clone();
        let (choice, x_clicked) = dialog::modal(ctx, "restore_points", 560.0, DialogHeader::new(tr!("Restore Points")).icon(icon!("history"), dialog::ICON_BLUE), |ui| {
            let mut choice = None;
            dialog::body(ui, |ui| {
                if points.is_empty() {
                    dialog::hint(ui, tr!("A restore point gives a name to a moment of the world, to look at it again or to go back to it."));
                }
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for point in points.iter().rev() {
                        ui.horizontal(|ui| {
                            ui.allocate_ui(egui::vec2(250.0, 36.0), |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.add(egui::Label::new(&point.name).truncate()).on_hover_text(&point.name);
                                    dialog::hint(ui, date_text(point.at));
                                });
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui::icons::button(ui, 24.0, icon!("delete"), tr!("Forget this name; the world does not change"), true, false).clicked() {
                                    choice = Some(Choice::Forget(point.id));
                                }
                                if dialog::button(ui, tr!("Go Back to It…"), ButtonKind::Plain, true).clicked() {
                                    choice = Some(Choice::Back(point.clone()));
                                }
                                if dialog::button(ui, tr!("Show It"), ButtonKind::Plain, true).on_hover_text(tr!("Shows the map as it was")).clicked() {
                                    choice = Some(Choice::Show(point.revision));
                                }
                            });
                        });
                    }
                });
            });
            dialog::footer(ui, |ui| {
                if dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked() {
                    choice = Some(Choice::Close);
                }
                if dialog::button(ui, tr!("New Restore Point…"), ButtonKind::Primary, true).clicked() {
                    choice = Some(Choice::New);
                }
            });
            choice
        });
        let closes = x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) || !matches!(choice, None | Some(Choice::Forget(_)));
        self.tools.restore.is_list_open = !closes;
        match choice {
            Some(Choice::Show(revision)) => {
                // the present, if nothing came since
                let is_last = self.world.as_ref().and_then(|world| world.content.uploads.last()).is_some_and(|last| last.0 <= revision);
                self.show_past((!is_last).then_some(revision));
            }
            Some(Choice::Back(point)) => self.ask_to_go_back(ctx, Target::Back(point)),
            Some(Choice::Forget(id)) => self.change_points(ctx, move |edit| edit.remove_restore_point(id)),
            Some(Choice::New) => self.tools.restore.new_name = Some(String::new()),
            Some(Choice::Close) | None => {}
        }
    }

    /// Names the moment that is shown.
    fn new_point_dialog(&mut self, ctx: &Context) {
        let Some(mut name) = self.tools.restore.new_name.take() else { return };
        let Some(world) = &self.world else { return };
        let uploads = &world.content.uploads;
        let Some(&(revision, at)) = uploads.iter().find(|upload| Some(upload.0) == world.past).or(uploads.last()) else { return };
        let is_past = world.past.is_some();
        let (answer, x_clicked) = dialog::modal(ctx, "new_restore_point", 420.0, DialogHeader::new(tr!("New Restore Point")), |ui| {
            dialog::body(ui, |ui| {
                dialog::label(ui, tr!("Name"));
                let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY).hint_text(tr!("Before the new harbour")));
                if ui.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                dialog::hint(ui, if is_past { tr!("For the world as it is shown: {date}", date = date_text(at)) } else { tr!("For the world as it is now.").into() });
            });
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked().then_some(false);
                let is_named = !name.trim().is_empty();
                let accepted = dialog::button(ui, tr!("Create"), ButtonKind::Primary, is_named).clicked() || is_named && ui.input(|input| input.key_pressed(Key::Enter));
                cancelled.or(accepted.then_some(true))
            })
        });
        if answer == Some(true) {
            self.change_points(ctx, move |edit| edit.add_restore_point(name.trim(), revision));
        } else if answer.is_none() && !x_clicked && !ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.restore.new_name = Some(name);
        }
    }

    /// The flags of the Timeline: gives the moment of the one that is clicked.
    pub fn restore_flags(&self, ui: &Ui, axis: Rect, x_of: impl Fn(Millis) -> f32) -> Option<Revision> {
        let mut clicked = None;
        for point in &self.tools.restore.points {
            let x = x_of(point.at);
            if !axis.x_range().expand(0.5).contains(x) {
                continue;
            }
            let painter = ui.painter();
            painter.vline(x, axis.top() - 10.0..=axis.bottom(), Stroke::new(1.0_f32, theme::ACCENT));
            let flag = Rect::from_min_size(egui::pos2(x, axis.top() - 12.0), egui::vec2(10.0, 8.0));
            painter.rect_filled(flag, 0.0, theme::ACCENT);
            let response = ui.interact(flag.expand(3.0), ui.id().with(("flag", point.id)), egui::Sense::click());
            if response.on_hover_text(format!("{}\n{}", point.name, date_text(point.at))).clicked() {
                clicked = Some(point.revision);
            }
        }
        clicked
    }
}

impl UndoDialog {
    fn body(&mut self, ui: &mut Ui) {
        let sentence = match &self.target {
            Target::Undo(changeset) => tr!("“{comment}”, by {name}, {date}.", comment = comment(changeset).unwrap_or(tr!("No comment")), name = changeset.user_name, date = short_date_text(changeset.last_change)),
            Target::Back(point) => tr!("“{name}”, {date}. Everything changed since then goes back.", name = point.name, date = date_text(point.at)),
        };
        ui.add(egui::Label::new(sentence).wrap());
        ui.add_space(4.0);
        if let Some(plan) = &self.plan {
            let is_nothing = plan.changes.is_empty();
            if is_nothing && plan.left.is_empty() {
                ui.label(tr!("Nothing is left to undo. An import cannot be undone: it made the world."));
            } else {
                dialog::list_box(ui, |ui| {
                    let rows = [(tr!("Created, will be deleted"), plan.deleted), (tr!("Modified, will go back to their earlier version"), plan.modified), (tr!("Deleted, will come back"), plan.revived)];
                    for (i, (text, count)) in rows.into_iter().enumerate() {
                        dialog::row(ui, i == 0, None, text, false, &count_text(count as u64));
                    }
                });
            }
            ui.add_space(4.0);
            let edited = &self.edited_since;
            if !edited.is_empty() {
                let title = if edited.len() > 1 { tr!("{count} objects were edited since", count = edited.len()) } else { tr!("1 object was edited since").into() };
                dialog::alert(ui, false, &title, |ui| {
                    named(ui, edited, |left| tr!("{object}: {name}, {date}", object = left_name(left), name = left.by, date = short_date_text(left.at)));
                    ui.radio_value(&mut self.overwrite, false, tr!("Keep as they are now"));
                    ui.radio_value(&mut self.overwrite, true, tr!("Undo these edits too"));
                });
            }
            let stuck: Vec<_> = plan.left.iter().filter(|left| left.because != LeftBecause::EditedSince).cloned().collect();
            if !stuck.is_empty() {
                let title = if stuck.len() > 1 { tr!("{count} objects have to stay as they are", count = stuck.len()) } else { tr!("1 object has to stay as it is").into() };
                dialog::alert(ui, false, &title, |ui| {
                    named(ui, &stuck, |left| match left.because {
                        LeftBecause::StillUsed => tr!("{object}: something else uses it now", object = left_name(left)),
                        _ => tr!("{object}: a part of it was deleted since", object = left_name(left)),
                    });
                });
            }
            if !is_nothing {
                dialog::hint(ui, tr!("This makes a new changeset, so it can be undone as well."));
            }
        } else if self.error.is_none() {
            dialog::hint(ui, tr!("Reading what will change…"));
        }
        if let Some(error) = &self.error {
            dialog::error_line(ui, error);
        }
    }
}

fn left_name(left: &store::Left) -> String {
    let object = store::Object { id: left.id, version: 0, revision: 0, visible: true, tags: left.tags.clone(), data: match left.kind {
        Kind::Node => Data::Node { lat: 0, lon: 0 },
        Kind::Way => Data::Way(vec![]),
        Kind::Relation => Data::Relation(vec![]),
    } };
    let (name, title) = (name_of(&object), title(left.kind, left.id));
    if name == title { title } else { format!("{name} ({title})") }
}

/// The first ones, a line each, and how many more there are.
fn named(ui: &mut Ui, left: &[store::Left], line: impl Fn(&store::Left) -> String) {
    for left in left.iter().take(NAMED) {
        ui.add(egui::Label::new(line(left)).truncate());
    }
    if left.len() > NAMED {
        ui.label(tr!("and {count} more", count = left.len() - NAMED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Action, Change, World};

    #[test]
    fn objects_have_the_colour_of_what_happened() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let send = |changes: &[Change]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, changes).unwrap();
            edit.commit().unwrap();
            objects_of(&world.read().unwrap(), changeset).unwrap().into_iter().map(|(outline, colour)| (outline.lines.len(), outline.points.len(), colour)).collect::<Vec<_>>()
        };
        let change = |action, id, version, name: &str, data| Change { action, id, version, tags: if name.is_empty() { vec![] } else { vec![("name".into(), name.into())] }, data };
        let node = |lat| Data::Node { lat, lon: 0 };
        // the nodes of the way show with it, but for the one that is something
        let made = send(&[change(Action::Create, -1, 0, "", node(1)), change(Action::Create, -2, 0, "a", node(2)), change(Action::Create, -1, 0, "", Data::Way(vec![-1, -2]))]);
        assert_eq!(made, [(0, 1, CREATED), (1, 0, CREATED)]);
        let changed = send(&[change(Action::Modify, 1, 1, "", node(5)), change(Action::Delete { if_unused: false }, 1, 1, "", Data::Way(vec![])), change(Action::Delete { if_unused: false }, 2, 1, "", node(0))]);
        assert_eq!(changed, [(0, 1, DELETED), (1, 0, DELETED)]);
        assert_eq!(send(&[change(Action::Modify, 1, 2, "", node(7))]), [(0, 1, MODIFIED)]);
    }
}
