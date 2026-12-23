//! Who can reach a world: this computer, my network, or the internet; what must hold before they can, and the address of each.

use crate::app::App;
use egui::{Context, Key, RichText, Ui};
use i18n::tr;
use server::{Door, Reach, ShutBecause};
use store::User;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::theme;

/// The worlds that were opened to the network, by `World::id`: opening one says nothing of the others.
#[derive(Default)]
pub struct Network {
    /// With how far, and whether they can be read without logging in.
    opened: Vec<(String, Reach, bool)>,
    /// To be opened this far, but this owner has no password.
    lacking: Option<(User, Reach)>,
    /// Once that password is set.
    waiting: Option<Reach>,
    /// Since the address to give changed, until it was seen.
    pub has_moved: bool,
}

impl Network {
    pub fn of(&self, world: &str) -> (Reach, bool) {
        self.opened.iter().find(|opened| opened.0 == world).map_or((Reach::ThisComputer, false), |opened| (opened.1, opened.2))
    }

    fn set(&mut self, world: &str, reach: Reach, open_reading: bool) {
        self.opened.retain(|opened| opened.0 != world);
        if reach.is_open() {
            self.opened.push((world.into(), reach, open_reading));
        }
    }

    pub fn close(&mut self, world: &str) {
        self.set(world, Reach::ThisComputer, false);
    }

    /// Nothing of the last world is asked any more.
    pub fn forget_questions(&mut self) {
        (self.lacking, self.waiting, self.has_moved) = (None, None, false);
    }

    pub fn to_setting(&self) -> String {
        let line = |(world, reach, open_reading): &(String, Reach, bool)| {
            format!("{world} {}{}", if *open_reading { "open" } else { "login" }, if *reach == Reach::Internet { " internet" } else { "" })
        };
        self.opened.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    pub fn from_setting(setting: &str) -> Network {
        let read = |line: &str| {
            let (world, how) = line.split_once(' ')?;
            let (reading, reach) = how.strip_suffix(" internet").map_or((how, Reach::Network), |reading| (reading, Reach::Internet));
            matches!(reading, "open" | "login").then(|| (world.to_string(), reach, reading == "open"))
        };
        Network { opened: setting.lines().filter_map(read).collect(), ..Default::default() }
    }
}

/// An owner who could not log in from another computer, and whose account anyone could believe to be free.
pub fn without_password(users: &[User]) -> Option<&User> {
    users.iter().find(|user| server::needs_no_password(user))
}

pub fn shut_text(because: &ShutBecause) -> String {
    match because {
        ShutBecause::NoNetwork => tr!("This computer has no network: nobody else can reach it").into(),
        ShutBecause::NoRouter => tr!("The router does not answer").into(),
        ShutBecause::NoPublicAddress => tr!("Your operator shares one internet address between several customers: nobody can come in that way. Some give you your own on request.").into(),
        ShutBecause::Refused(words) => tr!("The router refused: {answer}", answer = words),
    }
}

const REACHES: [Reach; 3] = [Reach::ThisComputer, Reach::Network, Reach::Internet];

fn reach_label(reach: Reach) -> &'static str {
    match reach {
        Reach::ThisComputer => tr!("This computer"),
        Reach::Network => tr!("My network"),
        Reach::Internet => tr!("The internet"),
    }
}

/// The three answers, the one chosen amber when others can come in.
fn reach_switch(ui: &mut Ui, reach: &mut Reach) -> bool {
    let mut chosen = *reach as usize;
    let labels = REACHES.map(reach_label);
    let shown = ui.scope(|ui| dialog::segmented(ui, &mut chosen, &labels));
    *reach = REACHES[chosen];
    if reach.is_open() {
        let text = |label: &str| ui.painter().layout_no_wrap(label.into(), egui::FontId::proportional(12.0), theme::WARN);
        // as `segmented` sets them out
        let width = |label: &str| text(label).size().x + 24.0;
        let left = shown.response.rect.left() + labels[..chosen].iter().map(|label| width(label)).sum::<f32>();
        let rect = egui::Rect::from_x_y_ranges(left..=left + width(labels[chosen]), shown.response.rect.y_range()).shrink(1.0);
        ui.painter().rect_filled(rect, 0.0, theme::FIELD);
        ui.painter().rect_filled(rect, 0.0, theme::WARN.gamma_multiply(0.25));
        let text = text(labels[chosen]);
        ui.painter().galley(rect.center() - text.size() / 2.0, text, theme::WARN);
    }
    shown.inner
}

impl App {
    /// Who may reach the open world, as it was last chosen, and whether they can read it without logging in.
    pub fn chosen_reach(&self) -> (Reach, bool) {
        self.world.as_ref().map_or((Reach::ThisComputer, false), |world| self.tools.serving.network.of(&world.id))
    }

    /// Others can come in now.
    pub fn is_open_to_network(&self) -> bool {
        self.tools.serving.is_on() && self.chosen_reach().0.is_open()
    }

    /// Asks for a password first if an owner has none.
    pub fn choose_reach(&mut self, ctx: &Context, reach: Reach, open_reading: bool) {
        let Some((world, here)) = self.world.as_ref().and_then(|world| Some((world, world.here.as_ref()?))) else { return };
        if reach.is_open() {
            match here.world.read().and_then(|snapshot| snapshot.users()) {
                Ok(users) => self.tools.serving.network.lacking = without_password(&users).cloned().map(|user| (user, reach)),
                Err(e) => {
                    self.status = Some((e.to_string(), true));
                    return;
                }
            }
            if self.tools.serving.network.lacking.is_some() {
                return;
            }
        }
        let network = &mut self.tools.serving.network;
        let before = network.of(&world.id).0;
        network.has_moved |= before != reach;
        network.set(&world.id, reach, open_reading);
        if before.is_open() && !reach.is_open() && self.tools.serving.is_on() {
            // the guests cannot come back: they are told
            self.tools.serving.stop();
            self.start_server(ctx);
        } else {
            self.restart_server(ctx);
        }
    }

    /// Rows of the Server dialog.
    pub fn network_rows(&mut self, ui: &mut Ui) {
        let (mut reach, mut open_reading) = self.chosen_reach();
        dialog::label(ui, tr!("Who can reach it"));
        if reach_switch(ui, &mut reach) {
            self.choose_reach(ui.ctx(), reach, open_reading);
        }
        ui.end_row();
        if !(reach.is_open() && self.chosen_reach().0 == reach) {
            return;
        }
        ui.label("");
        ui.vertical(|ui| {
            if ui.checkbox(&mut open_reading, tr!("The map can be seen without logging in")).changed() {
                self.choose_reach(ui.ctx(), reach, open_reading);
            }
            let Some((server, _)) = self.tools.serving.server.as_ref() else { return };
            let warn = |ui: &mut Ui, text: &str| drop(ui.add(egui::Label::new(RichText::new(text).color(theme::WARN)).wrap()));
            if server.network_address().is_none() {
                return warn(ui, tr!("This computer has no network: nobody else can reach it"));
            }
            match server.door() {
                None | Some(Door::Open(_)) => {}
                Some(Door::Opening) => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                    dialog::hint(ui, tr!("Asking the router to let the internet in…"));
                }
                Some(Door::Shut(because)) => {
                    warn(ui, &shut_text(&because));
                    dialog::hint(ui, tr!("Only your network can reach the world for now."));
                    if because != ShutBecause::NoPublicAddress {
                        dialog::hint(ui, tr!("In the settings of the router, turn on UPnP, or send the TCP port {port} to this computer yourself.", port = server.port()));
                    }
                }
            }
        });
        ui.end_row();
    }

    /// The other addresses of the same server, for who is nearer than those it was opened to.
    pub fn nearer_addresses(&self) -> Option<String> {
        let (server, _) = self.tools.serving.server.as_ref()?;
        let (here, home) = (server.address(), server.network_address()?);
        Some(match server.internet_address() {
            Some(_) => tr!("At home: {home}\nOn this computer: {here}", home = home, here = here),
            None => tr!("On this computer: {here}", here = here),
        })
    }

    /// What to do once the address has changed, until it was read.
    pub fn moved_notice(&self, ui: &mut Ui) {
        let serving = &self.tools.serving;
        let (true, Some((server, _)), Some(address)) = (serving.network.has_moved, serving.server.as_ref(), self.server_address()) else { return };
        if server.door() == Some(Door::Opening) {
            return;
        }
        let text = if self.chosen_reach().0.is_open() {
            tr!("Editors on other computers must be given the new one: {address}. On this computer, {here} always works.", address = address, here = server.address())
        } else {
            tr!("Other computers can no longer reach this world. An editor on this computer that had another address needs this one: {address}", address = address)
        };
        dialog::alert(ui, false, tr!("The address has changed"), |ui| ui.add(egui::Label::new(text).wrap()));
    }

    pub fn network_frame(&mut self, ctx: &Context) {
        if !self.tools.users.is_form_open()
            && let Some(reach) = self.tools.serving.network.waiting.take()
        {
            // unless it was given up
            let users = self.world.as_ref().and_then(|world| world.here.as_ref()?.world.read().and_then(|snapshot| snapshot.users()).ok());
            if users.is_some_and(|users| without_password(&users).is_none()) {
                self.choose_reach(ctx, reach, false);
            }
        }
        let Some((owner, reach)) = self.tools.serving.network.lacking.clone() else { return };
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
            self.tools.serving.network.waiting = Some(reach);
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
        network.set("a", Reach::Internet, false);
        let mut read = Network::from_setting(&(network.to_setting() + "\nc\nd maybe\n"));
        assert_eq!((read.opened.len(), read.of("a"), read.of("b"), read.of("d")), (2, (Reach::Internet, false), (Reach::Network, true), (Reach::ThisComputer, false)));
        read.close("b");
        assert_eq!(read.of("b"), (Reach::ThisComputer, false));
    }

    #[test]
    fn an_owner_without_a_password_keeps_the_door_closed() {
        let user = |role, password: Option<&str>, disabled| User { id: 1, name: String::new(), role, rights: Default::default(), password: password.map(str::to_string), disabled, created: 0, last_visit: None };
        assert!(without_password(&[user(Role::Owner, Some("hash"), false), user(Role::Owner, None, false)]).is_some());
        // they cannot log in at all
        assert!(without_password(&[user(Role::Owner, Some("hash"), false), user(Role::Owner, None, true), user(Role::Editor, None, false)]).is_none());
    }
}
