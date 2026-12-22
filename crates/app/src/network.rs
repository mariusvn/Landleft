//! Open to My Network: which worlds other computers may reach, and what must hold before they can.

use crate::app::App;
use egui::{Context, Key, Ui};
use i18n::tr;
use server::Reach;
use store::User;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::theme;

/// The worlds that were opened to the network, by `World::id`: opening one says nothing of the others.
#[derive(Default)]
pub struct Network {
    /// With whether they can be read without logging in.
    opened: Vec<(String, bool)>,
    /// To be opened, but this owner has no password.
    lacking: Option<User>,
    /// Once that password is set.
    is_waiting: bool,
}

impl Network {
    pub fn of(&self, world: &str) -> (Reach, bool) {
        self.opened.iter().find(|opened| opened.0 == world).map_or((Reach::ThisComputer, false), |opened| (Reach::Network, opened.1))
    }

    fn set(&mut self, world: &str, reach: Reach, open_reading: bool) {
        self.opened.retain(|opened| opened.0 != world);
        if reach == Reach::Network {
            self.opened.push((world.into(), open_reading));
        }
    }

    pub fn close(&mut self, world: &str) {
        self.set(world, Reach::ThisComputer, false);
    }

    /// Nothing of the last world is asked any more.
    pub fn forget_questions(&mut self) {
        (self.lacking, self.is_waiting) = (None, false);
    }

    pub fn to_setting(&self) -> String {
        self.opened.iter().map(|(world, open_reading)| format!("{world} {}", if *open_reading { "open" } else { "login" })).collect::<Vec<_>>().join("\n")
    }

    pub fn from_setting(setting: &str) -> Network {
        let read = |line: &str| {
            let (world, reading) = line.split_once(' ')?;
            matches!(reading, "open" | "login").then(|| (world.to_string(), reading == "open"))
        };
        Network { opened: setting.lines().filter_map(read).collect(), ..Default::default() }
    }
}

/// An owner who could not log in from another computer, and whose account anyone could believe to be free.
pub fn without_password(users: &[User]) -> Option<&User> {
    users.iter().find(|user| server::needs_no_password(user))
}

/// The two answers, amber when others can come in.
fn reach_switch(ui: &mut Ui, reach: &mut Reach) -> bool {
    let mut is_open = *reach == Reach::Network;
    let label = tr!("My network");
    let shown = ui.scope(|ui| dialog::segmented_switch(ui, &mut is_open, [tr!("This computer"), label]));
    *reach = if is_open { Reach::Network } else { Reach::ThisComputer };
    if is_open {
        let text = ui.painter().layout_no_wrap(label.into(), egui::FontId::proportional(12.0), theme::WARN);
        let mut rect = shown.response.rect;
        rect.set_left(rect.right() - text.size().x - 24.0);
        ui.painter().rect_filled(rect.shrink(1.0), 0.0, theme::FIELD);
        ui.painter().rect_filled(rect.shrink(1.0), 0.0, theme::WARN.gamma_multiply(0.25));
        ui.painter().galley(rect.center() - text.size() / 2.0, text, theme::WARN);
    }
    shown.inner
}

impl App {
    /// Who may reach the open world, as it was last chosen, and whether they can read it without logging in.
    pub fn chosen_reach(&self) -> (Reach, bool) {
        self.world.as_ref().map_or((Reach::ThisComputer, false), |world| self.tools.serving.network.of(world.world.id()))
    }

    /// Others can come in now.
    pub fn is_open_to_network(&self) -> bool {
        self.tools.serving.is_on() && self.chosen_reach().0 == Reach::Network
    }

    /// Asks for a password first if an owner has none.
    pub fn choose_reach(&mut self, ctx: &Context, reach: Reach, open_reading: bool) {
        let Some(world) = &self.world else { return };
        if reach == Reach::Network {
            match world.world.read().and_then(|snapshot| snapshot.users()) {
                Ok(users) => self.tools.serving.network.lacking = without_password(&users).cloned(),
                Err(e) => {
                    self.status = Some((e.to_string(), true));
                    return;
                }
            }
            if self.tools.serving.network.lacking.is_some() {
                return;
            }
        }
        self.tools.serving.network.set(world.world.id(), reach, open_reading);
        self.restart_server(ctx);
    }

    /// Rows of the Server dialog.
    pub fn network_rows(&mut self, ui: &mut Ui) {
        let (mut reach, mut open_reading) = self.chosen_reach();
        dialog::label(ui, tr!("Who can reach it"));
        if reach_switch(ui, &mut reach) {
            self.choose_reach(ui.ctx(), reach, open_reading);
        }
        ui.end_row();
        if reach == Reach::Network && self.chosen_reach().0 == Reach::Network {
            ui.label("");
            ui.vertical(|ui| {
                if ui.checkbox(&mut open_reading, tr!("The map can be seen without logging in")).changed() {
                    self.choose_reach(ui.ctx(), reach, open_reading);
                }
                let has_no_network = self.tools.serving.server.as_ref().is_some_and(|(server, _)| server.network_address().is_none());
                if has_no_network && !self.tools.serving.is_starting() {
                    ui.colored_label(theme::WARN, tr!("This computer has no network: nobody else can reach it"));
                }
            });
            ui.end_row();
        }
    }

    pub fn network_frame(&mut self, ctx: &Context) {
        if self.tools.serving.network.is_waiting && !self.tools.users.is_form_open() {
            self.tools.serving.network.is_waiting = false;
            // unless it was given up
            let users = self.world.as_ref().and_then(|world| world.world.read().and_then(|snapshot| snapshot.users()).ok());
            if users.is_some_and(|users| without_password(&users).is_none()) {
                self.choose_reach(ctx, Reach::Network, false);
            }
        }
        let Some(owner) = self.tools.serving.network.lacking.clone() else { return };
        let (choice, x_clicked) = dialog::modal(ctx, "network_password", 420.0, DialogHeader::new(tr!("A password is needed first")), |ui| {
            dialog::body(ui, |ui| {
                ui.label(tr!("{name} owns this world and has no password. Before other computers can reach it, choose one.", name = owner.name));
                dialog::hint(ui, tr!("Programs on this computer will ask for it too."));
            });
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked().then_some(false);
                cancelled.or(dialog::button(ui, tr!("Set a Password…"), ButtonKind::Primary, true).clicked().then_some(true))
            })
        });
        if choice == Some(true) {
            self.ask_password(&owner);
            self.tools.serving.network.is_waiting = true;
        }
        if choice.is_some() || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.serving.network.lacking = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Role;

    #[test]
    fn each_world_is_opened_by_itself() {
        let mut network = Network::default();
        assert_eq!(network.of("a"), (Reach::ThisComputer, false));
        network.set("a", Reach::Network, false);
        network.set("b", Reach::Network, true);
        network.set("a", Reach::Network, false);
        let mut read = Network::from_setting(&(network.to_setting() + "\nc\nd maybe\n"));
        assert_eq!((read.opened.len(), read.of("a"), read.of("b"), read.of("d")), (2, (Reach::Network, false), (Reach::Network, true), (Reach::ThisComputer, false)));
        read.close("b");
        assert_eq!(read.of("b"), (Reach::ThisComputer, false));
    }

    #[test]
    fn an_owner_without_a_password_keeps_the_door_closed() {
        let user = |role, password: Option<&str>, disabled| User { id: 1, name: String::new(), role, password: password.map(str::to_string), disabled, created: 0, last_visit: None };
        assert!(without_password(&[user(Role::Owner, Some("hash"), false), user(Role::Owner, None, false)]).is_some());
        // they cannot log in at all
        assert!(without_password(&[user(Role::Owner, Some("hash"), false), user(Role::Owner, None, true), user(Role::Editor, None, false)]).is_none());
    }
}
