//! Users: who may read and change the world; and what opens the Activity Log.

use crate::action::Action;
use crate::app::App;
use crate::tool::Tool;
use egui::{Context, Key, Rect, Sense, Shape, Ui};
use i18n::tr;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use store::{Edit, Role, User, World};
use ui::dialog::{self, ButtonKind, Cell, DialogHeader};
use ui::icons::icon;
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::Users, Action::ActivityLog],
    run: |app, _, action| match action {
        Action::Users => app.tools.users.open = true,
        _ => app.tools.users.is_log_open = !app.tools.users.is_log_open,
    },
    frame: |app, ctx| {
        app.users_window(ctx);
        app.activity_log(ctx);
    },
    // a change that has begun ends by itself
    on_world: |app, _| app.tools.users = State::default(),
    is_busy: |app| app.tools.users.change.is_some(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub is_log_open: bool,
    /// In `store::Db::users`.
    selected: usize,
    form: Option<Form>,
    /// Being written: a password takes time to hash, and an upload may hold the file.
    change: Option<JoinHandle<Result<(), String>>>,
    error: Option<String>,
}

/// A new account, or a new password for this user.
#[derive(Default)]
struct Form {
    user: Option<User>,
    name: String,
    role: usize,
    password: String,
    is_shown: bool,
}

pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::Owner => tr!("Owner"),
        Role::Editor => tr!("Editor"),
        Role::Viewer => tr!("Viewer"),
    }
}

/// Visits are only written down every few minutes.
const NOW: i64 = 10 * 60_000;

fn cells(user: &User, now: store::Millis) -> [Cell; 3] {
    let role = if user.disabled { tr!("{role}, disabled", role = role_name(user.role)) } else { role_name(user.role).to_string() };
    let visit = match user.last_visit {
        None => tr!("Never").to_string(),
        Some(at) if now - at < NOW => tr!("Now").to_string(),
        Some(at) => crate::timeline::short_date_text(at),
    };
    [&user.name, &role, &visit].map(|text| Cell { absent: user.disabled, ..Cell::plain(text) })
}

fn is_last_owner(users: &[User], user: &User) -> bool {
    let is_owner = |user: &User| user.role == Role::Owner && !user.disabled;
    is_owner(user) && users.iter().filter(|user| is_owner(user)).count() == 1
}

fn edit(world: &World, change: impl FnOnce(&mut Edit) -> store::Result<()>) -> Result<(), String> {
    let edited = || {
        let mut edit = world.write()?;
        change(&mut edit)?;
        edit.commit()
    };
    edited().map_err(|e| e.to_string())
}

impl State {
    pub fn is_form_open(&self) -> bool {
        self.form.is_some()
    }

    fn start(&mut self, world: &Arc<World>, ctx: &Context, change: impl FnOnce(&World) -> Result<(), String> + Send + 'static) {
        let (world, ctx) = (world.clone(), ctx.clone());
        self.error = None;
        self.change = Some(std::thread::spawn(move || {
            let result = change(&world);
            drop(world);
            ctx.request_repaint();
            result
        }));
    }
}

impl App {
    /// To set a first password, for instance before others can reach the server.
    pub fn ask_password(&mut self, user: &User) {
        self.tools.users.form = Some(Form { user: Some(user.clone()), ..Default::default() });
    }

    fn users_window(&mut self, ctx: &Context) {
        let Some(world) = self.world.as_ref().map(|world| world.world.clone()) else { return };
        let state = &mut self.tools.users;
        if let Some(change) = state.change.take_if(|change| change.is_finished()) {
            match change.join().unwrap_or_else(|_| Err(tr!("an unexpected error").into())) {
                Ok(()) => state.form = None,
                Err(e) => state.error = Some(e),
            }
        }
        if state.open {
            // someone may come in the meantime
            ctx.request_repaint_after(Duration::from_secs(5));
            let users = world.read().and_then(|snapshot| snapshot.users());
            let header = DialogHeader::new(tr!("Users")).icon(icon!("user"), dialog::ICON_BLUE);
            let (_, x_clicked) = dialog::modal(ctx, "users", 520.0, header, |ui| match users {
                Ok(users) => state.list(ui, &world, &users),
                Err(e) => dialog::body(ui, |ui| dialog::error_line(ui, &e.to_string())),
            });
            if x_clicked || state.form.is_none() && ctx.input(|input| input.key_pressed(Key::Escape)) {
                (state.open, state.error) = (false, None);
            }
        }
        if state.form.is_some() {
            state.form(ctx, &world);
        }
    }
}

impl State {
    fn list(&mut self, ui: &mut Ui, world: &Arc<World>, users: &[User]) {
        self.selected = self.selected.min(users.len().saturating_sub(1));
        dialog::body(ui, |ui| {
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                let now = store::now();
                let rows: Vec<[Cell; 3]> = users.iter().map(|user| cells(user, now)).collect();
                let (top, width) = (ui.cursor().min, ui.available_width());
                let under = ui.painter().add(Shape::Noop);
                dialog::table(ui, &[0.35, 0.3, 0.35], Some(&[tr!("Name"), tr!("Role"), tr!("Last visit")].map(str::to_string)), &rows);
                let row_height = ui.min_rect().height() / (rows.len() + 1) as f32;
                for (i, user) in users.iter().enumerate() {
                    let rect = Rect::from_min_size(top + egui::vec2(0.0, row_height * (i + 1) as f32), egui::vec2(width, row_height));
                    let response = ui.interact(rect, ui.id().with(("user", user.id)), Sense::click());
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, self.selected == i, &user.name));
                    if response.clicked() {
                        self.selected = i;
                    }
                    if self.selected == i {
                        ui.painter().set(under, Shape::rect_filled(rect, 0.0, theme::SEL_BG));
                    }
                }
            });
            dialog::hint(ui, tr!("A disabled account keeps its name in the history."));
            if let Some(error) = self.error.as_ref().filter(|_| self.form.is_none()) {
                dialog::error_line(ui, error);
            }
        });
        let Some(user) = users.get(self.selected) else { return };
        let is_last_owner = is_last_owner(users, user);
        let reason = tr!("the last owner must stay one: give this role to someone else first");
        dialog::footer(ui, |ui| {
            let is_free = self.change.is_none();
            let (label, kind) = if user.disabled { (tr!("Enable"), ButtonKind::Plain) } else { (tr!("Disable"), ButtonKind::Danger) };
            let mut disable = dialog::button(ui, label, kind, is_free && !is_last_owner);
            if is_last_owner {
                disable = disable.on_disabled_hover_text(reason);
            }
            if disable.clicked() {
                let (id, disabled) = (user.id, !user.disabled);
                self.start(world, ui.ctx(), move |world| edit(world, |edit| edit.set_disabled(id, disabled)));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if dialog::button(ui, tr!("Add…"), ButtonKind::Plain, is_free).clicked() {
                    self.form = Some(Form { role: Role::Editor as usize, ..Default::default() });
                }
                ui.add_space(8.0);
                dialog::label(ui, tr!("Role"));
                let mut role = user.role;
                let list = ui.add_enabled_ui(is_free && !is_last_owner, |ui| role_list(ui, &mut role)).response;
                if is_last_owner {
                    list.on_disabled_hover_text(reason);
                }
                if role != user.role {
                    let id = user.id;
                    self.start(world, ui.ctx(), move |world| edit(world, |edit| edit.set_role(id, role)));
                }
                if dialog::button(ui, tr!("New Password…"), ButtonKind::Plain, is_free).clicked() {
                    self.form = Some(Form { user: Some(user.clone()), ..Default::default() });
                }
            });
        });
    }

    fn form(&mut self, ctx: &Context, world: &Arc<World>) {
        let Some(mut form) = self.form.take() else { return };
        let title = form.user.as_ref().map_or_else(|| tr!("New User").to_string(), |user| tr!("New Password for {name}", name = user.name));
        let is_free = self.change.is_none();
        let (choice, x_clicked) = dialog::modal(ctx, "user_form", 360.0, DialogHeader::new(&title), |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("user_form").num_columns(2).min_col_width(78.0).spacing([12.0, 10.0]).show(ui, |ui| {
                    if form.user.is_none() {
                        dialog::label(ui, tr!("Name"));
                        ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY));
                        ui.end_row();
                        dialog::label(ui, tr!("Role"));
                        let mut role = Role::ALL[form.role];
                        role_list(ui, &mut role);
                        form.role = role as usize;
                        ui.end_row();
                    }
                    dialog::label(ui, tr!("Password"));
                    ui.add(egui::TextEdit::singleline(&mut form.password).password(!form.is_shown).desired_width(f32::INFINITY));
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut form.is_shown, tr!("Show the password"));
                    ui.end_row();
                });
                dialog::hint(ui, if form.user.is_some() { tr!("Programs already logged in will have to log in again.").into() } else { tr!("at least {count} characters", count = server::MIN_PASSWORD) });
                if let Some(error) = &self.error {
                    dialog::error_line(ui, error);
                }
            });
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                let confirmed = dialog::button(ui, if form.user.is_some() { tr!("Set the Password") } else { tr!("Add") }, ButtonKind::Primary, is_free).clicked();
                (cancelled, confirmed)
            })
        });
        let (cancelled, confirmed) = choice;
        if cancelled || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.error = None;
            return;
        }
        if confirmed || is_free && ctx.input(|input| input.key_pressed(Key::Enter)) {
            let (user, name, role, password) = (form.user.as_ref().map(|user| user.id), form.name.clone(), Role::ALL[form.role], form.password.clone());
            self.start(world, ctx, move |world| {
                match user {
                    Some(user) => server::set_password(world, user, &password),
                    None => server::add_user(world, &name, role, &password),
                }
                .map_err(|e| e.to_string())
            });
        }
        self.form = Some(form);
    }
}

fn role_list(ui: &mut Ui, role: &mut Role) {
    egui::ComboBox::from_id_salt("role").width(90.0).selected_text(role_name(*role)).show_ui(ui, |ui| {
        for choice in Role::ALL {
            ui.selectable_value(role, choice, role_name(choice));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_owner_is_known() {
        let user = |id, role, disabled| User { id, name: String::new(), role, password: None, disabled, created: 0, last_visit: Some(0) };
        let users = [user(1, Role::Owner, false), user(2, Role::Owner, true), user(3, Role::Editor, false)];
        assert_eq!(users.iter().map(|user| is_last_owner(&users, user)).collect::<Vec<_>>(), [true, false, false]);
        assert!(!is_last_owner(&[users[0].clone(), user(4, Role::Owner, false)], &users[0]));
        assert_eq!((cells(&users[1], 5)[1].text.as_str(), cells(&users[0], 5)[2].text.as_str()), ("Owner, disabled", "Now"));
    }
}
