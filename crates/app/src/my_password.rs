//! Change My Password: everyone does it for themselves, see `session::new_password`.

use crate::action::Action;
use crate::app::App;
use crate::logins::place_of;
use crate::tool::Tool;
use egui::{Context, Key, Response, Ui};
use i18n::tr;
use session::{Asked, Refusal, Session};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;

pub const TOOL: Tool = Tool {
    actions: &[Action::ChangePassword],
    run: |app, _, _| {
        if let Some(world) = &app.world {
            app.tools.my_password.form = Some(Form { asking: world.session.has_password(), needs_focus: true, ..Default::default() });
        }
    },
    frame: show,
    // a change that has begun ends by itself
    on_world: |app, _| app.tools.my_password = State::default(),
    is_busy: |app| app.tools.my_password.form.as_ref().is_some_and(|form| form.asking.is_running() || form.change.is_running()),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    form: Option<Form>,
}

#[derive(Default)]
struct Form {
    /// None: not known yet. An owner may have none.
    has_password: Option<bool>,
    asking: Asked<bool>,
    old: String,
    new: String,
    again: String,
    is_shown: bool,
    /// The first field is still to be given the keyboard.
    needs_focus: bool,
    change: Asked<Option<String>>,
    error: Option<String>,
}

fn show(app: &mut App, ctx: &Context) {
    let Some(session) = app.world.as_ref().map(|world| &world.session) else { return };
    let Some(mut form) = app.tools.my_password.form.take() else { return };
    match form.asking.finished() {
        Some(Ok(has_password)) => form.has_password = Some(has_password),
        Some(Err(e)) => {
            app.status = Some((e.to_string(), true));
            return;
        }
        None => {}
    }
    match form.change.finished() {
        Some(Ok(token)) => {
            // to join again with
            let place = app.world.as_ref().and_then(|world| Some(place_of(&world.afar.as_ref()?.address.to_string(), &world.id)));
            if let Some((place, token)) = place.zip(token) {
                app.tools.join.logins.replace_token(&place, token);
            }
            app.status = Some((tr!("Your password is changed").into(), false));
            return;
        }
        Some(Err(e)) => {
            form.needs_focus = matches!(e, Refusal::WrongPassword(_));
            form.error = Some(e.to_string());
            // one may have been set in the meantime
            form.asking = session.has_password();
        }
        None => {}
    }
    // a frame or two later than asked for
    let is_closed = form.has_password.is_some_and(|has_password| form.draw(ctx, session, has_password));
    if !is_closed {
        app.tools.my_password.form = Some(form);
    }
}

fn field(ui: &mut Ui, label: &str, password: &mut String, is_shown: bool, hint: String) -> Response {
    dialog::label(ui, label);
    let field = ui.add(egui::TextEdit::singleline(password).password(!is_shown).hint_text(hint).desired_width(f32::INFINITY));
    ui.end_row();
    field
}

impl Form {
    /// Whether it is to be closed.
    fn draw(&mut self, ctx: &Context, session: &Session, has_password: bool) -> bool {
        let is_free = !self.change.is_running();
        let header = DialogHeader::new(tr!("Change My Password")).icon(icon!("lock"), dialog::ICON_BLUE);
        let ((cancelled, confirmed), x_clicked) = dialog::modal(ctx, "my_password", 360.0, header, |ui| {
            dialog::body(ui, |ui| {
                if !has_password {
                    dialog::hint(ui, tr!("You have no password yet: choose one."));
                    ui.add_space(6.0);
                }
                egui::Grid::new("my_password").num_columns(2).min_col_width(104.0).spacing([10.0, 8.0]).show(ui, |ui| {
                    let old = has_password.then(|| field(ui, tr!("Old password"), &mut self.old, self.is_shown, String::new()));
                    let new = field(ui, tr!("New password"), &mut self.new, self.is_shown, tr!("at least {count} characters", count = server::MIN_PASSWORD));
                    field(ui, tr!("The same again"), &mut self.again, self.is_shown, String::new());
                    if std::mem::take(&mut self.needs_focus) {
                        old.unwrap_or(new).request_focus();
                    }
                    ui.label("");
                    ui.checkbox(&mut self.is_shown, tr!("Show the passwords"));
                    ui.end_row();
                });
                ui.add_space(6.0);
                dialog::hint(ui, tr!("rosm, JOSM and the other programs where you are logged in will ask you to log in again. This window stays."));
                if let Some(error) = &self.error {
                    dialog::error_line(ui, error);
                }
            });
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, is_free).clicked();
                let confirmed = dialog::button(ui, tr!("Change It"), ButtonKind::Primary, is_free).clicked();
                (cancelled, confirmed)
            })
        });
        // once sent, it cannot be taken back: what became of it is shown
        if !is_free {
            return false;
        }
        if cancelled || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            return true;
        }
        if confirmed || ctx.input(|input| input.key_pressed(Key::Enter)) {
            if self.new == self.again {
                self.error = None;
                self.change = session.change_password(self.old.clone(), self.new.clone());
            } else {
                self.error = Some(tr!("the two passwords are different").into());
            }
        }
        false
    }
}
