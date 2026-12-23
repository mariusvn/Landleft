//! What a changeset did, in colours on the map; undoing it; restore points.

use crate::action::Action;
use crate::app::App;
use crate::dictionary::Work;
use crate::lore::lasting;
use crate::object::title;
use crate::outline::Outline;
use crate::timeline::{date_text, short_date_text};
use crate::tool::Tool;
use crate::world_panels::{comment, count_text};
use egui::{Color32, Context, Key, Rect, Stroke, Ui};
use i18n::tr;
use session::{
    ApplyUndo, Asked, ChangeRestorePoints, Deed, LeftObjects, LongWork, News, PlanUndo, ReadChangesetObjects, ReadRestorePoints, Refusal, Shared, UndoPlan, UndoTarget,
};
use store::{Changeset, LeftBecause, Millis, RestorePoint, Revision, Right};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;
use ui::theme;

/// What happened to an object, on a map that is mostly light.
const CREATED: Color32 = Color32::from_rgb(0x2a, 0x8a, 0x3c);
const MODIFIED: Color32 = Color32::from_rgb(0x1f, 0x66, 0xc1);
const DELETED: Color32 = Color32::from_rgb(0xc8, 0x36, 0x2e);

fn colour(deed: Deed) -> Color32 {
    match deed {
        Deed::Created => CREATED,
        Deed::Modified => MODIFIED,
        Deed::Deleted => DELETED,
    }
}

pub const TOOL: Tool = Tool {
    actions: &[Action::RestorePoints, Action::NewRestorePoint],
    run: |app, _, action| match action {
        Action::RestorePoints => app.tools.restore.is_list_open = true,
        _ => app.tools.restore.new_name = Some(String::new()),
    },
    unavailable: |app, action| match &app.world {
        None => Some(tr!("Open a world first")),
        Some(world) if world.content.uploads.is_empty() => Some(tr!("Nothing here yet")),
        Some(world) => world.session.check(Right::History).err().filter(|_| action == Action::NewRestorePoint).map(|refusal| lasting(refusal.to_string())),
    },
    frame: |app, ctx| app.restore_frame(ctx),
    on_map: |app, ui, _, view| {
        let painter = ui.painter_at(view.rect);
        if let Some(shown) = app.tools.restore.shown.as_ref().filter(|shown| Some(shown.changeset) == app.tools.world_panels.chosen) {
            shown.objects.iter().for_each(|(outline, colour)| outline.draw(&painter, view, *colour));
        }
    },
    on_world: |app, _| {
        app.tools.restore = State { are_points_old: app.world.is_some(), ..State::default() };
    },
    on_news: |app, news| app.tools.restore.are_points_old |= matches!(news, News::ReadAgain(Shared::RestorePoints) | News::StartAgain),
    is_busy: |app| {
        let state = &app.tools.restore;
        state.reading_shown.is_running() || state.reading_points.is_running() || state.is_saving() || state.dialog.as_ref().is_some_and(|dialog| dialog.planning.is_running())
    },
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

impl Target {
    fn to_undo(&self) -> UndoTarget {
        match self {
            Target::Undo(changeset) => UndoTarget::Changeset(changeset.id),
            Target::Back(point) => UndoTarget::Since(point.revision),
        }
    }
}

/// The undo of this window.
const OWN_UNDO: Work = (None, LongWork::Undo);

struct UndoDialog {
    target: Target,
    /// What was edited since goes back too.
    overwrite: bool,
    planning: Asked<UndoPlan>,
    plan: Option<UndoPlan>,
    /// Named the first time: they leave the plan once they go back too.
    edited_since: LeftObjects,
    error: Option<String>,
}

#[derive(Default)]
pub struct State {
    shown: Option<Shown>,
    reading_shown: Asked<Vec<(Deed, session::Outline)>>,
    points: Vec<RestorePoint>,
    are_points_old: bool,
    reading_points: Asked<Vec<RestorePoint>>,
    is_list_open: bool,
    /// Of the restore point being made.
    new_name: Option<String>,
    dialog: Option<UndoDialog>,
    saving_points: Asked<()>,
    undoing: Asked<bool>,
}

impl State {
    pub fn is_undoing(&self) -> bool {
        self.undoing.is_running()
    }

    fn is_saving(&self) -> bool {
        self.saving_points.is_running() || self.undoing.is_running()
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
    /// Asks before undoing a changeset: what would change is read first.
    pub fn ask_undo(&mut self, changeset: Changeset) {
        self.ask_to_go_back(Target::Undo(changeset));
    }

    fn ask_to_go_back(&mut self, target: Target) {
        let mut dialog = UndoDialog { target, overwrite: false, planning: Asked::default(), plan: None, edited_since: LeftObjects::default(), error: None };
        self.plan_undo(&mut dialog);
        self.tools.restore.dialog = Some(dialog);
    }

    fn plan_undo(&self, dialog: &mut UndoDialog) {
        let Some(world) = &self.world else { return };
        dialog.plan = None;
        dialog.planning = world.session.ask(PlanUndo { target: dialog.target.to_undo(), overwrite: dialog.overwrite });
    }

    fn change_points(&mut self, change: ChangeRestorePoints) {
        if let Some(world) = &self.world {
            self.tools.restore.saving_points = world.session.change(change);
        }
    }

    fn restore_frame(&mut self, ctx: &Context) {
        self.follow_chosen_changeset();
        self.follow_points();
        if let Some(undone) = self.tools.restore.undoing.finished() {
            self.follow_undone(undone);
        }
        self.points_dialog(ctx);
        self.new_point_dialog(ctx);
        self.undo_dialog(ctx);
    }

    fn follow_undone(&mut self, undone: Result<bool, Refusal>) {
        let Some(mut dialog) = self.tools.restore.dialog.take() else { return };
        dialog.error = Some(match undone {
            Ok(true) => {
                let told = match &dialog.target {
                    Target::Undo(_) => tr!("The changeset is undone").into(),
                    Target::Back(point) => tr!("The world is back to {name}", name = point.name),
                };
                self.status = Some((told, false));
                self.show_past(None);
                return;
            }
            Ok(false) => tr!("The world has just changed. Look again at what will be undone.").into(),
            Err(e @ Refusal::Cancelled) => {
                self.status = Some((e.to_string(), false));
                return;
            }
            Err(e) => e.to_string(),
        });
        self.plan_undo(&mut dialog);
        self.tools.restore.dialog = Some(dialog);
    }

    fn follow_points(&mut self) {
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.restore;
        if let Some(Err(e)) = state.saving_points.finished() {
            self.status = Some((e.to_string(), true));
        }
        match state.reading_points.finished() {
            Some(Ok(points)) => state.points = points,
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        if state.are_points_old && !state.reading_points.is_running() {
            (state.are_points_old, state.reading_points) = (false, world.session.ask(ReadRestorePoints));
        }
    }

    /// One at a time: whatever is chosen meanwhile is read next.
    fn follow_chosen_changeset(&mut self) {
        let restore = &mut self.tools.restore;
        match (restore.reading_shown.finished(), &mut restore.shown) {
            (Some(Ok(objects)), Some(shown)) => shown.objects = objects.into_iter().map(|(deed, outline)| (outline.into(), colour(deed))).collect(),
            (Some(Err(e)), _) => self.status = Some((e.to_string(), true)),
            _ => {}
        }
        let (Some(chosen), Some(world)) = (self.tools.world_panels.chosen, &self.world) else { return };
        if restore.reading_shown.is_running() || restore.shown.as_ref().is_some_and(|shown| shown.changeset == chosen) {
            return;
        }
        // even if it cannot be read: once is enough
        restore.shown = Some(Shown { changeset: chosen, objects: vec![] });
        restore.reading_shown = world.session.ask(ReadChangesetObjects { changeset: chosen, most_places: world.most_places() });
    }

    fn undo_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.tools.restore.dialog.take() else { return };
        match dialog.planning.finished() {
            Some(Ok(plan)) => {
                if !dialog.overwrite {
                    dialog.edited_since = plan.edited_since.clone();
                }
                dialog.plan = Some(plan);
            }
            Some(Err(e)) => dialog.error = Some(e.to_string()),
            None => {}
        }
        let is_saving = self.tools.restore.undoing.is_running();
        let is_cancelling = self.tools.dictionary.is_cancelling(OWN_UNDO);
        // it would only wait behind
        let is_other_change = self.tools.dictionary.is_changing();
        let was_overwrite = dialog.overwrite;
        let is_undo = matches!(dialog.target, Target::Undo(_));
        let header = DialogHeader::new(if is_undo { tr!("Undo This Changeset") } else { tr!("Bring the World Back") }).icon(icon!("undo"), dialog::ICON_BLUE);
        let (answer, x_clicked) = dialog::modal(ctx, "undo", 510.0, header, |ui| {
            dialog::body(ui, |ui| dialog.body(ui));
            dialog::footer(ui, |ui| {
                // in French, "Cancel" and "Undo" are one word
                let cancelled = dialog::button(ui, if is_cancelling { tr!("Cancelling…") } else { tr!("Change Nothing") }, ButtonKind::Plain, !is_cancelling).clicked().then_some(false);
                let can_apply = !is_saving && !is_other_change && dialog.plan.as_ref().is_some_and(|plan| !plan.is_nothing());
                let label = if is_undo { tr!("Undo Changeset") } else { tr!("Bring It Back") };
                let mut applies = dialog::button(ui, label, ButtonKind::Primary, can_apply);
                if is_other_change {
                    applies = applies.on_disabled_hover_text(tr!("Another change is being made"));
                }
                cancelled.or(applies.clicked().then_some(true))
            })
        });
        if !is_saving && (answer == Some(false) || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape))) {
            return;
        }
        if is_saving && answer == Some(false) {
            self.cancel_work(OWN_UNDO);
        }
        if dialog.overwrite != was_overwrite {
            self.plan_undo(&mut dialog);
        }
        if answer == Some(true)
            && let (Some(world), Some(plan)) = (&self.world, &dialog.plan)
        {
            dialog.error = None;
            let undo = ApplyUndo { target: dialog.target.to_undo(), overwrite: dialog.overwrite, signature: plan.signature, comment: undo_comment(&dialog.target) };
            self.tools.restore.undoing = world.session.change(undo);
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
        let refusal = self.world.as_ref().and_then(|world| world.session.check(Right::History).err()).map(|refusal| refusal.to_string());
        let (may_change, reason) = (refusal.is_none(), refusal.unwrap_or_default());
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
                                if ui::icons::button(ui, 24.0, icon!("delete"), if may_change { tr!("Forget this name; the world does not change") } else { &reason }, may_change, false).clicked() {
                                    choice = Some(Choice::Forget(point.id));
                                }
                                if dialog::button(ui, tr!("Go Back to It…"), ButtonKind::Plain, may_change).on_disabled_hover_text(&reason).clicked() {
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
                if dialog::button(ui, tr!("New Restore Point…"), ButtonKind::Primary, may_change).on_disabled_hover_text(&reason).clicked() {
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
                let is_last = self.world.as_ref().is_some_and(|world| world.content.revision() <= revision);
                self.show_past((!is_last).then_some(revision));
            }
            Some(Choice::Back(point)) => self.ask_to_go_back(Target::Back(point)),
            Some(Choice::Forget(id)) => self.change_points(ChangeRestorePoints::Forget { id }),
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
            self.change_points(ChangeRestorePoints::Add { name: name.trim().into(), revision });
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
            let is_nothing = plan.is_nothing();
            if is_nothing && plan.edited_since.count + plan.stuck.count == 0 {
                ui.label(tr!("Nothing is left to undo. An import cannot be undone: it made the world."));
            } else {
                dialog::list_box(ui, |ui| {
                    let rows = [(tr!("Created, will be deleted"), plan.deleted), (tr!("Modified, will go back to their earlier version"), plan.modified), (tr!("Deleted, will come back"), plan.revived)];
                    for (i, (text, count)) in rows.into_iter().enumerate() {
                        dialog::row(ui, i == 0, None, text, false, &count_text(count.into()));
                    }
                });
            }
            ui.add_space(4.0);
            let edited = &self.edited_since;
            if edited.count > 0 {
                let title = if edited.count > 1 { tr!("{count} objects were edited since", count = edited.count) } else { tr!("1 object was edited since").into() };
                dialog::alert(ui, false, &title, |ui| {
                    named(ui, edited, |left| tr!("{object}: {name}, {date}", object = left_name(left), name = left.by, date = short_date_text(left.at)));
                    ui.radio_value(&mut self.overwrite, false, tr!("Keep as they are now"));
                    ui.radio_value(&mut self.overwrite, true, tr!("Undo these edits too"));
                });
            }
            let stuck = &plan.stuck;
            if stuck.count > 0 {
                let title = if stuck.count > 1 { tr!("{count} objects have to stay as they are", count = stuck.count) } else { tr!("1 object has to stay as it is").into() };
                dialog::alert(ui, false, &title, |ui| {
                    named(ui, stuck, |left| match left.because {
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
    let title = title(left.kind, left.id);
    match session::said_name(&left.tags) {
        Some(name) => format!("{name} ({title})"),
        None => title,
    }
}

/// The first ones, a line each, and how many more there are.
fn named(ui: &mut Ui, left: &LeftObjects, line: impl Fn(&store::Left) -> String) {
    for left in &left.first {
        ui.add(egui::Label::new(line(left)).truncate());
    }
    let more = left.count - left.first.len() as u32;
    if more > 0 {
        ui.label(tr!("and {count} more", count = more));
    }
}
