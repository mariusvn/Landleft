//! Users: who may read and change the world; and what opens the Activity Log.

use crate::action::Action;
use crate::app::App;
use crate::reading::Reading;
use crate::tool::Tool;
use egui::{pos2, vec2, Align2, Checkbox, Context, FontId, Key, Rect, Sense, Shape, Ui};
use i18n::tr;
use session::{Asked, ChangeAccount, Local, News, ReadAccounts, Shared};
use std::time::{Duration, Instant};
use store::{Right, Rights, Role, User};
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
    on_news: |app, news| {
        if *news == News::ReadAgain(Shared::Accounts) {
            app.tools.users.read_at = None;
        }
    },
    is_busy: |app| app.tools.users.is_changing() || app.tools.users.reading.is_running(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub is_log_open: bool,
    /// In the order they were added.
    users: Vec<User>,
    reading: Asked<Vec<User>>,
    /// When it last began. None: to be done at once.
    read_at: Option<Instant>,
    /// In `users`.
    selected: usize,
    form: Option<Form>,
    /// A password takes time to hash. Then the account is changed.
    hashing: Reading<Result<ChangeAccount, String>>,
    change: Asked<Vec<User>>,
    error: Option<String>,
}

/// A new account, or a new password for this user.
#[derive(Default)]
struct Form {
    /// Id and name.
    user: Option<(i64, String)>,
    name: String,
    is_owner: bool,
    /// Of a member.
    rights: Rights,
    password: String,
    is_shown: bool,
}

fn role_name(is_owner: bool) -> &'static str {
    if is_owner { tr!("Owner") } else { tr!("Member") }
}

fn role_text(user: &User) -> String {
    let role = role_name(user.role == Role::Owner);
    if user.disabled { tr!("{role}, disabled", role = role) } else { role.into() }
}

/// What someone is and may do, on one line.
pub fn account_text(user: &User) -> String {
    let rights: Vec<&str> = Right::TICKS.into_iter().filter(|&right| user.rights.has(right)).map(session::right_name).collect();
    if user.disabled || user.role == Role::Owner {
        role_text(user)
    } else if rights.is_empty() {
        tr!("Member, only looks").into()
    } else {
        tr!("Member: {rights}", rights = rights.join(", "))
    }
}

pub fn what_it_allows(right: Right) -> &'static str {
    match right {
        Right::Map => tr!("Uploading from rosm and JOSM"),
        Right::Lore => tr!("Writing notes and documents"),
        Right::Styles => tr!("Changing the styles, the dictionary and the saved views"),
        Right::History => tr!("Undoing a changeset, going back to a restore point"),
        Right::Ownership => tr!("An owner may do everything"),
    }
}

/// Visits are only written down every few minutes.
const NOW: i64 = 10 * 60_000;
/// How often the list is read again while it is open: someone may come in the meantime.
const REFRESH: Duration = Duration::from_secs(5);
// widths; the last visit takes what is left
const NAME_COLUMN: f32 = 84.0;
const ROLE_COLUMN: f32 = 116.0;
const TICK_COLUMN: f32 = 46.0;

/// The ticks go over the empty ones.
fn cells(user: &User, now: store::Millis, is_there: bool) -> [Cell; 7] {
    let visit = match user.last_visit {
        _ if is_there => tr!("Now").to_string(),
        None => tr!("Never").to_string(),
        Some(at) if now - at < NOW => tr!("Now").to_string(),
        Some(at) => crate::timeline::short_date_text(at),
    };
    [user.name.as_str(), &role_text(user), "", "", "", "", &visit].map(|text| Cell { absent: user.disabled, ..Cell::plain(text) })
}

fn is_last_owner(users: &[User], user: &User) -> bool {
    let is_owner = |user: &User| user.role == Role::Owner && !user.disabled;
    is_owner(user) && users.iter().filter(|user| is_owner(user)).count() == 1
}

impl State {
    pub fn is_form_open(&self) -> bool {
        self.form.is_some()
    }

    fn is_changing(&self) -> bool {
        self.hashing.is_running() || self.change.is_running()
    }

    fn start(&mut self, session: &Local, change: ChangeAccount) {
        self.error = None;
        // a list that was asked for before would show the account as it was
        self.reading = Asked::default();
        self.change = session.change(change);
    }

    /// `rights`: None for an owner. Shown at once, and read again if it is refused.
    fn set_rights(&mut self, session: &Local, user: i64, rights: Option<Rights>) {
        if let Some(shown) = self.users.iter_mut().find(|shown| shown.id == user) {
            (shown.role, shown.rights) = rights.map_or((Role::Owner, Rights::ALL), |rights| (rights.role(), rights));
        }
        self.start(session, ChangeAccount::SetRights { user, rights });
    }
}

impl App {
    /// To set a first password, for instance before others can reach the server.
    pub fn ask_password(&mut self, user: &User) {
        self.tools.users.form = Some(Form { user: Some((user.id, user.name.clone())), ..Default::default() });
    }

    fn users_window(&mut self, ctx: &Context) {
        let there = self.users_there();
        let Some(session) = self.world.as_ref().and_then(|world| world.session.here()) else { return };
        let state = &mut self.tools.users;
        match state.hashing.finished() {
            Some(Ok(change)) => state.start(session, change),
            Some(Err(e)) => state.error = Some(e),
            None => {}
        }
        match state.change.finished() {
            Some(Ok(users)) => (state.users, state.form) = (users, None),
            Some(Err(e)) => (state.error, state.read_at) = (Some(e.to_string()), None),
            None => {}
        }
        match state.reading.finished() {
            Some(Ok(users)) => state.users = users,
            Some(Err(e)) => state.error = Some(e.to_string()),
            None => {}
        }
        if state.open {
            ctx.request_repaint_after(REFRESH);
            if !state.is_changing() && !state.reading.is_running() && state.read_at.is_none_or(|at| at.elapsed() >= REFRESH) {
                (state.reading, state.read_at) = (session.ask(ReadAccounts), Some(Instant::now()));
            }
        }
        // the first time, once there is something to show: a frame or two later
        if state.open && !(state.users.is_empty() && state.error.is_none()) {
            let header = DialogHeader::new(tr!("Users")).icon(icon!("user"), dialog::ICON_BLUE);
            let users = state.users.clone();
            let (_, x_clicked) = dialog::modal(ctx, "users", 540.0, header, |ui| state.list(ui, session, &users, &there));
            if x_clicked || state.form.is_none() && ctx.input(|input| input.key_pressed(Key::Escape)) {
                (state.open, state.error, state.read_at) = (false, None, None);
            }
        }
        if state.form.is_some() {
            state.form(ctx);
        }
    }
}

impl State {
    fn list(&mut self, ui: &mut Ui, session: &Local, users: &[User], there: &[i64]) {
        self.selected = self.selected.min(users.len().saturating_sub(1));
        let is_free = !self.is_changing();
        let mut ticked = None;
        dialog::body(ui, |ui| {
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                let now = store::now();
                let rows: Vec<[Cell; 7]> = users.iter().map(|user| cells(user, now, there.contains(&user.id))).collect();
                let (top, width) = (ui.cursor().min, ui.available_width());
                let under = ui.painter().add(Shape::Noop);
                let font = FontId::proportional(12.0);
                let names = Right::TICKS.map(|right| ui.painter().layout_no_wrap(session::right_name(right).into(), font.clone(), theme::WEAK));
                let [map, lore, styles, history] = names.map(|name| TICK_COLUMN.max(name.size().x + 14.0));
                let columns = [NAME_COLUMN, ROLE_COLUMN, map, lore, styles, history];
                let fractions = [NAME_COLUMN, ROLE_COLUMN, map, lore, styles, history, width - columns.iter().sum::<f32>()].map(|column| column / width);
                dialog::table(ui, &fractions, Some(&[tr!("Name"), tr!("Role"), "", "", "", "", tr!("Last visit")].map(str::to_string)), &rows);
                let row_height = ui.min_rect().height() / (rows.len() + 1) as f32;
                for (i, user) in users.iter().enumerate() {
                    let rect = Rect::from_min_size(top + vec2(0.0, row_height * (i + 1) as f32), vec2(width, row_height));
                    let response = ui.interact(rect, ui.id().with(("user", user.id)), Sense::click());
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, self.selected == i, &user.name));
                    if response.clicked() {
                        self.selected = i;
                    }
                    if self.selected == i {
                        ui.painter().set(under, Shape::rect_filled(rect, 0.0, theme::SEL_BG));
                    }
                }
                for (column, right) in Right::TICKS.into_iter().enumerate() {
                    let middle = top.x + columns[..column + 2].iter().sum::<f32>() + columns[column + 2] / 2.0;
                    ui.painter().text(pos2(middle, top.y + row_height / 2.0), Align2::CENTER_CENTER, session::right_name(right), font.clone(), theme::WEAK);
                    for (i, user) in users.iter().enumerate() {
                        let place = Rect::from_center_size(pos2(middle, top.y + row_height * (i as f32 + 1.5)), vec2(ui.spacing().icon_width, ui.spacing().interact_size.y));
                        if let Some(rights) = tick(ui, place, user, right) {
                            (self.selected, ticked) = (i, Some((user.id, rights)));
                        }
                    }
                }
            });
            dialog::hint(ui, tr!("Map: upload from rosm and JOSM. Lore: write notes and documents. Styles: styles, dictionary, saved views. History: undo a changeset, restore points. Without any, one only looks."));
            if let Some(error) = self.error.as_ref().filter(|_| self.form.is_none()) {
                dialog::error_line(ui, error);
            }
        });
        // also while the one before is being written: changes are made in order, and the last answer holds them all
        if let Some((user, rights)) = ticked {
            self.set_rights(session, user, Some(rights));
        }
        let Some(user) = users.get(self.selected) else { return };
        let is_last_owner = is_last_owner(users, user);
        let reason = tr!("the last owner must stay one: give this role to someone else first");
        dialog::footer(ui, |ui| {
            let (label, kind) = if user.disabled { (tr!("Enable"), ButtonKind::Plain) } else { (tr!("Disable"), ButtonKind::Danger) };
            let mut disable = dialog::button(ui, label, kind, is_free && !is_last_owner);
            disable = if is_last_owner { disable.on_disabled_hover_text(reason) } else { disable.on_hover_text(tr!("A disabled account keeps its name in the history.")) };
            if disable.clicked() {
                self.start(session, ChangeAccount::SetDisabled { user: user.id, is_disabled: !user.disabled });
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if dialog::button(ui, tr!("Add…"), ButtonKind::Plain, is_free).clicked() {
                    self.form = Some(Form { rights: Rights::NEW, ..Default::default() });
                }
                ui.add_space(8.0);
                dialog::label(ui, tr!("Role"));
                let was_owner = user.role == Role::Owner;
                let mut is_owner = was_owner;
                let list = ui.add_enabled_ui(is_free && !is_last_owner, |ui| role_list(ui, &mut is_owner)).response;
                if is_last_owner {
                    list.on_disabled_hover_text(reason);
                }
                if is_owner != was_owner {
                    self.set_rights(session, user.id, (!is_owner).then_some(Rights::NEW));
                }
                if dialog::button(ui, tr!("New Password…"), ButtonKind::Plain, is_free).clicked() {
                    self.form = Some(Form { user: Some((user.id, user.name.clone())), ..Default::default() });
                }
            });
        });
    }

    fn form(&mut self, ctx: &Context) {
        let Some(mut form) = self.form.take() else { return };
        let title = form.user.as_ref().map_or_else(|| tr!("New User").to_string(), |user| tr!("New Password for {name}", name = user.1));
        let is_free = !self.is_changing();
        let (choice, x_clicked) = dialog::modal(ctx, "user_form", 400.0, DialogHeader::new(&title), |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("user_form").num_columns(2).min_col_width(78.0).spacing([12.0, 10.0]).show(ui, |ui| {
                    if form.user.is_none() {
                        dialog::label(ui, tr!("Name"));
                        ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY));
                        ui.end_row();
                        dialog::label(ui, tr!("Role"));
                        role_list(ui, &mut form.is_owner);
                        ui.end_row();
                        dialog::label(ui, tr!("Rights"));
                        ui.horizontal(|ui| ticks(ui, form.is_owner, &mut form.rights));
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
            let (user, name, rights, password) = (form.user.as_ref().map(|user| user.0), form.name.clone(), (!form.is_owner).then_some(form.rights), form.password.clone());
            self.error = None;
            let hash = move || -> Result<ChangeAccount, server::PasswordError> {
                Ok(match user {
                    Some(user) => ChangeAccount::SetPassword { user, password: server::hash_new_password(&password)? },
                    None => ChangeAccount::Add { name: server::check_name(&name)?.into(), rights, password: server::hash_new_password(&password)? },
                })
            };
            self.hashing = Reading::start(ctx, move || hash().map_err(|e| e.to_string())).left_alone();
        }
        self.form = Some(form);
    }
}

fn role_list(ui: &mut Ui, is_owner: &mut bool) {
    egui::ComboBox::from_id_salt("role").width(90.0).selected_text(role_name(*is_owner)).show_ui(ui, |ui| {
        for choice in [true, false] {
            ui.selectable_value(is_owner, choice, role_name(choice));
        }
    });
}

/// A right of somebody in the table. Gives all of theirs when it is changed.
fn tick(ui: &mut Ui, place: Rect, user: &User, right: Right) -> Option<Rights> {
    let is_owner = user.role == Role::Owner;
    let mut is_ticked = user.rights.has(right);
    let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt(("right", user.id, right.word())));
    let tick = cell.add_enabled(!is_owner && !user.disabled, Checkbox::without_text(&mut is_ticked));
    let name = format!("{}, {}", user.name, session::right_name(right));
    tick.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, !is_owner && !user.disabled, user.rights.has(right), &name));
    let tick = if is_owner { tick.on_disabled_hover_text(tr!("An owner may do everything")) } else { tick.on_hover_text(what_it_allows(right)) };
    tick.changed().then(|| user.rights.with(right, is_ticked))
}

/// For a new account. An owner has them all, whatever `rights` says.
fn ticks(ui: &mut Ui, is_owner: bool, rights: &mut Rights) {
    for right in Right::TICKS {
        let mut is_ticked = is_owner || rights.has(right);
        let tick = ui.add_enabled(!is_owner, Checkbox::new(&mut is_ticked, session::right_name(right)));
        if tick.on_hover_text(what_it_allows(right)).on_disabled_hover_text(what_it_allows(Right::Ownership)).changed() {
            *rights = rights.with(right, is_ticked);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_owner_is_known() {
        let user = |id, role, disabled| User { id, name: String::new(), role, rights: Rights::NEW, password: None, disabled, created: 0, last_visit: Some(0) };
        let users = [user(1, Role::Owner, false), user(2, Role::Owner, true), user(3, Role::Editor, false)];
        assert_eq!(users.iter().map(|user| is_last_owner(&users, user)).collect::<Vec<_>>(), [true, false, false]);
        assert!(!is_last_owner(&[users[0].clone(), user(4, Role::Owner, false)], &users[0]));
        assert_eq!((cells(&users[1], 5, false)[1].text.as_str(), cells(&users[0], 5, false)[6].text.as_str(), cells(&users[0], i64::MAX, true)[6].text.as_str()), ("Owner, disabled", "Now", "Now"));
        assert_eq!(account_text(&users[2]), "Member: Map, Lore");
    }
}
