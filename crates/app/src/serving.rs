//! The server of the open world: starting and stopping it, its dialog, who is connected.

use crate::action::Action;
use crate::addresses::Keys;
use crate::app::App;
use crate::claim;
use crate::closing::{self, WhenClosed};
use crate::connect::{self, ConnectDialog};
use crate::job::Task;
use crate::network::{without_password, Network};
use crate::reading::Reading;
use crate::timeline::time_text;
use crate::tool::Tool;
use egui::{Context, Key, Ui};
use i18n::tr;
use server::{Deed, Extras, Limits, Options, Reach, Server, StartError, Visitor};
use session::line::Reason;
use session::{News, Shared};
use std::path::PathBuf;
use std::thread::JoinHandle;
use store::Millis;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;

/// Someone unseen for longer is gone: editors only speak to the server when they download or upload.
const CONNECTED: Millis = 15 * 60 * 1000;
const USUAL_PORT: u16 = 8080;

pub const TOOL: Tool = Tool {
    actions: &[Action::ServerSettings, Action::ToggleServer, Action::OpenToNetwork, Action::ConnectEditor],
    run: |app, ctx, action| match action {
        Action::ServerSettings => app.tools.serving.is_dialog_open = true,
        Action::ToggleServer if app.tools.serving.is_on() => app.tools.serving.stop(),
        Action::ToggleServer => app.start_server(ctx),
        Action::OpenToNetwork => {
            let (is_open, reading) = (app.is_open_to_network(), app.chosen_reach().1);
            app.choose_reach(ctx, if is_open { Reach::ThisComputer } else { Reach::Network }, reading);
            // chosen, unless a password is missing
            if app.chosen_reach().0.is_open() {
                app.start_server(ctx);
            }
        }
        _ => app.open_connect_dialog(),
    },
    frame: |app, ctx| app.serving_frame(ctx),
    on_world: |app, ctx| {
        app.tools.serving.connect = None;
        app.tools.serving.network.forget_questions();
        let comes_back = app.world.is_some() && std::mem::take(&mut app.tools.serving.comes_back);
        if comes_back || app.world.is_some() && app.tools.serving.starts_with_world {
            app.start_server(ctx);
        }
    },
    // a new password takes away what the other landleft of this user come in with
    on_news: |app, news| app.tools.serving.must_invite |= *news == News::ReadAgain(Shared::Accounts),
    is_busy: |app| app.tools.serving.starting.is_running(),
    preferences: |app, ui| {
        dialog::label(ui, tr!("Server"));
        ui.checkbox(&mut app.tools.serving.starts_with_world, tr!("Start it with the world"));
        ui.end_row();
        app.closing_preference(ui);
    },
    restore: |app, storage| {
        app.tools.serving.port = storage.get_string("server_port").and_then(|port| port.parse().ok()).unwrap_or(USUAL_PORT);
        app.tools.serving.starts_with_world = storage.get_string("server_at_start").as_deref() == Some("on");
        app.tools.serving.network = Network::from_setting(&storage.get_string("server_network").unwrap_or_default());
        app.tools.serving.personal_keys = Keys::from_setting(&storage.get_string("server_addresses").unwrap_or_default());
        app.tools.serving.closing.when_closed = WhenClosed::from_setting(&storage.get_string("server_when_closed").unwrap_or_default());
    },
    save: |app, storage| {
        storage.set_string("server_port", app.tools.serving.port.to_string());
        storage.set_string("server_at_start", if app.tools.serving.starts_with_world { "on" } else { "off" }.into());
        storage.set_string("server_network", app.tools.serving.network.to_setting());
        storage.set_string("server_addresses", app.tools.serving.personal_keys.to_setting());
        storage.set_string("server_when_closed", app.tools.serving.closing.when_closed.to_setting());
    },
    ..Tool::NONE
};

enum Started {
    Running(Server),
    /// For this computer only, though it was to be open to the network: an owner has no password.
    NotOpened(Server),
    PortUsed { port: u16, next: Option<u16> },
}

/// What was asked for while people are connected.
pub enum Leaving {
    CloseWindow,
    CloseWorld,
    OpenAnother(Task, PathBuf),
    /// At this address.
    Join(String),
}

pub struct State {
    /// Since when it runs.
    pub server: Option<(Server, Millis)>,
    starting: Reading<Result<Started, String>>,
    /// It finishes the requests in progress.
    stopping: Option<JoinHandle<()>>,
    must_invite: bool,
    inviting: Reading<()>,
    port: u16,
    starts_with_world: bool,
    /// The world only closes to be filled from a file: its server starts again with it.
    pub comes_back: bool,
    is_dialog_open: bool,
    /// The port that is used, and the next free one.
    port_used: Option<(u16, Option<u16>)>,
    pub leaving: Option<Leaving>,
    pub network: Network,
    pub personal_keys: Keys,
    pub closing: closing::State,
    pub connect: Option<ConnectDialog>,
}

impl Default for State {
    fn default() -> State {
        State {
            server: None,
            starting: Reading::default(),
            stopping: None,
            must_invite: false,
            inviting: Reading::default(),
            port: USUAL_PORT,
            starts_with_world: false,
            comes_back: false,
            is_dialog_open: false,
            port_used: None,
            leaving: None,
            network: Network::default(),
            personal_keys: Keys::default(),
            closing: closing::State::default(),
            connect: None,
        }
    }
}

impl State {
    /// Running, or about to.
    pub fn is_on(&self) -> bool {
        self.server.is_some() || self.starting.is_running()
    }

    /// For whoever closes its world: the server is to be dropped before.
    pub fn take_server(&mut self) -> Option<Server> {
        if let Some(Ok(Started::Running(server) | Started::NotOpened(server))) = std::mem::take(&mut self.starting).wait() {
            return Some(server);
        }
        self.server.take().map(|running| running.0)
    }

    pub fn stop(&mut self) {
        self.stop_with(Server::stop);
    }

    fn stop_with(&mut self, stop: fn(Server)) {
        let Some(server) = self.take_server() else { return };
        self.wait_for_stop();
        self.stopping = Some(std::thread::spawn(move || stop(server)));
    }

    pub fn wait_for_stop(&mut self) {
        if let Some(stopping) = self.stopping.take() {
            let _ = stopping.join();
        }
    }

    pub fn visitors(&self) -> Vec<Visitor> {
        self.server.as_ref().map(|running| running.0.visitors()).unwrap_or_default()
    }

    /// Programs seen lately, but for browsers that only look at the map, and for the other landleft: see `App::guest_names`.
    pub fn editors(&self) -> Vec<Visitor> {
        self.visitors().into_iter().filter(|visitor| visitor.program != "landleft" && visitor.last_deed != Deed::LookedAtMap && store::now() - visitor.at < CONNECTED).collect()
    }
}

/// "rosm, alice".
fn visitor_text(visitor: &Visitor) -> String {
    let program = if visitor.program.is_empty() { visitor.address.to_string() } else { visitor.program.clone() };
    visitor.user.as_ref().map_or(program.clone(), |user| format!("{program}, {user}"))
}

/// People, or their programs when they did not log in; each once.
fn names_of(editors: &[Visitor]) -> Vec<String> {
    let mut names: Vec<String> = editors.iter().map(|visitor| visitor.user.clone().unwrap_or_else(|| visitor_text(visitor))).collect();
    names.sort();
    names.dedup();
    names
}

fn listed(names: &[String]) -> String {
    match names {
        [first @ .., last] if !first.is_empty() => tr!("{names} and {name}", names = first.join(", "), name = last),
        _ => names.concat(),
    }
}

impl App {
    /// Where editors find the open world, on this computer or on that of its host; None while its server is off.
    pub fn server_address(&self) -> Option<String> {
        if let Some(afar) = self.world.as_ref().and_then(|world| world.afar.as_ref()) {
            return Some(afar.address.to_string());
        }
        self.tools.serving.server.as_ref().map(|(server, _)| server.internet_address().or_else(|| server.network_address()).unwrap_or_else(|| server.address()))
    }

    pub fn start_server(&mut self, ctx: &Context) {
        let Some(here) = self.world.as_ref().and_then(|world| world.here.as_ref()).filter(|_| !self.tools.serving.is_on()) else { return };
        let (asked, open_reading) = self.chosen_reach();
        let (world, tiles, guests, port, stopping) = (here.world.clone(), here.tiles.clone(), here.guests.clone(), self.tools.serving.port, self.tools.serving.stopping.take());
        // a check of the window opens nothing: neither the firewall nor the router is asked
        let is_kept_local = self.is_automated();
        self.tools.serving.starting = Reading::start(ctx, move || {
            // it may still hold the port
            if let Some(stopping) = stopping {
                let _ = stopping.join();
            }
            let (settings, users) = world.read().and_then(|snapshot| Ok((snapshot.settings()?, snapshot.users()?))).map_err(|e| e.to_string())?;
            let is_refused = asked.is_open() && without_password(&users).is_some();
            let reach = if is_refused { Reach::ThisComputer } else { asked };
            let options = Options { port, reach, open_reading: open_reading && reach.is_open(), limits: Limits::of(&settings) };
            match Server::start_with(world.clone(), options, Extras { tiles: Some(tiles), guests: Some(guests.clone()), is_kept_local, ..Default::default() }) {
                Ok(server) => {
                    claim::invite(&world, &server.address());
                    Ok(if is_refused { Started::NotOpened(server) } else { Started::Running(server) })
                }
                Err(e) => {
                    // after `restart_server`, their seats wait for them
                    guests.close(Reason::Stopping);
                    match e {
                        StartError::PortInUse(port) => Ok(Started::PortUsed { port, next: server::next_free_port(options) }),
                        e => Err(e.to_string()),
                    }
                }
            }
        });
    }

    /// For what only counts when it starts.
    pub fn restart_server(&mut self, ctx: &Context) {
        if self.tools.serving.is_on() {
            // the guests come back by themselves
            self.tools.serving.stop_with(Server::stop_for_now);
            self.start_server(ctx);
        }
    }

    /// With an editor, or with another landleft.
    pub fn is_someone_connected(&self) -> bool {
        self.tools.serving.is_on() && !(self.tools.serving.editors().is_empty() && self.guest_names().is_empty())
    }

    /// Whether nobody is connected, and nothing that was written here is still to be saved; else asks first, and does it later.
    pub fn may_leave(&mut self, leaving: Leaving) -> Result<(), ()> {
        if !self.is_someone_connected() {
            return self.wait_for_words(leaving);
        }
        self.tools.serving.leaving = Some(leaving);
        Err(())
    }

    /// The server's cell of the status bar.
    pub fn server_cell_text(&self) -> String {
        let serving = &self.tools.serving;
        match (&serving.server, serving.editors().len() + self.guest_names().len()) {
            (None, _) if serving.starting.is_running() => tr!("Starting…").into(),
            (None, _) => tr!("Server stopped").into(),
            (_, count) => tr!("Running · {count} connected", count = count),
        }
    }

    fn serving_frame(&mut self, ctx: &Context) {
        match self.tools.serving.starting.finished() {
            Some(Ok(Started::Running(server))) => self.tools.serving.server = Some((server, store::now())),
            Some(Ok(Started::NotOpened(server))) => {
                self.tools.serving.server = Some((server, store::now()));
                if let Some(world) = &self.world {
                    self.tools.serving.network.close(&world.id);
                }
                self.status = Some((tr!("An owner has no password: only this computer can reach the server").into(), true));
            }
            Some(Ok(Started::PortUsed { port, next })) => self.tools.serving.port_used = Some((port, next)),
            Some(Err(e)) => self.status = Some((tr!("The server cannot start: {error}", error = e), true)),
            None => {}
        }
        self.invite_again(ctx);
        self.follow_closing(ctx);
        self.network_frame(ctx);
        self.server_dialog(ctx);
        connect::show(self, ctx);
        self.port_dialog(ctx);
        self.leaving_dialog(ctx);
    }

    fn invite_again(&mut self, ctx: &Context) {
        let serving = &mut self.tools.serving;
        let _ = serving.inviting.finished();
        if serving.inviting.is_running() || !std::mem::take(&mut serving.must_invite) {
            return;
        }
        if let (Some((server, _)), Some(here)) = (&serving.server, self.world.as_ref().and_then(|world| world.here.as_ref())) {
            let (world, address) = (here.world.clone(), server.address());
            serving.inviting = Reading::start(ctx, move || claim::invite(&world, &address));
        }
    }

    fn server_dialog(&mut self, ctx: &Context) {
        if !self.tools.serving.is_dialog_open {
            return;
        }
        let header = DialogHeader::new(tr!("Server")).icon(icon!("cloud-sync"), dialog::ICON_BLUE);
        let (_, x_clicked) = dialog::modal(ctx, "server", 510.0, header, |ui| {
            dialog::body(ui, |ui| {
                egui::Grid::new("server").num_columns(2).min_col_width(104.0).spacing([16.0, 8.0]).show(ui, |ui| self.server_rows(ui));
                self.moved_notice(ui);
                ui.add_space(4.0);
                let visitors = self.tools.serving.visitors();
                if visitors.is_empty() {
                    dialog::hint(ui, tr!("Nobody has used the server since it started."));
                } else {
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        dialog::list_box(ui, |ui| {
                            for (i, visitor) in visitors.iter().enumerate() {
                                dialog::row(ui, i == 0, None, &visitor_text(visitor), false, &format!("{}, {}", visitor.last_deed, time_text(visitor.at)));
                            }
                        })
                    });
                }
            });
            dialog::footer(ui, |ui| {
                self.footer_button(ui, Action::ConnectEditor);
                dialog::spacer(ui, 200.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.footer_button(ui, Action::Users);
                    self.footer_button(ui, Action::ActivityLog);
                });
            });
        });
        // another dialog was asked for
        let is_left = self.pending.iter().any(|action| matches!(action, Action::ConnectEditor | Action::Users | Action::ActivityLog));
        if x_clicked || is_left || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.serving.is_dialog_open = false;
            // still to be read in the next one
            self.tools.serving.network.has_moved &= self.pending.contains(&Action::ConnectEditor);
        }
    }

    /// A button that asks for an action, under a dialog or a panel.
    pub fn footer_button(&mut self, ui: &mut Ui, action: Action) {
        use ui::keymap::Action as _;
        let unavailable = self.unavailable(action);
        if dialog::button(ui, action.label(), ButtonKind::Plain, unavailable.is_none()).on_disabled_hover_text(unavailable.unwrap_or_default()).clicked() {
            self.pending.push(action);
        }
    }

    fn server_rows(&mut self, ui: &mut Ui) {
        dialog::label(ui, tr!("State"));
        ui.horizontal(|ui| {
            let serving = &self.tools.serving;
            let state = match &serving.server {
                Some((_, since)) => tr!("Running since {time}", time = time_text(*since)),
                None if serving.starting.is_running() => tr!("Starting…").into(),
                None => tr!("Stopped").into(),
            };
            ui.label(state);
            let is_on = serving.is_on();
            let unavailable = self.unavailable(Action::ToggleServer);
            if dialog::button(ui, if is_on { tr!("Stop") } else { tr!("Start") }, ButtonKind::Plain, unavailable.is_none()).on_disabled_hover_text(unavailable.unwrap_or_default()).clicked() {
                self.pending.push(Action::ToggleServer);
            }
        });
        ui.end_row();
        if let Some(address) = self.server_address() {
            connect::value_to_copy(ui, tr!("Address"), &address);
            if let Some(nearer) = self.nearer_addresses() {
                ui.label("");
                dialog::hint(ui, nearer);
                ui.end_row();
            }
        } else {
            dialog::label(ui, tr!("Port"));
            ui.add_enabled(!self.tools.serving.starting.is_running(), egui::DragValue::new(&mut self.tools.serving.port).range(1..=u16::MAX).speed(0.2));
            ui.end_row();
        }
        self.network_rows(ui);
    }

    fn port_dialog(&mut self, ctx: &Context) {
        let Some((port, next)) = self.tools.serving.port_used else { return };
        let title = tr!("Port {port} is already used", port = port);
        let (choice, x_clicked) = dialog::modal(ctx, "port_used", 510.0, DialogHeader::new(&title), |ui| {
            dialog::body(ui, |ui| match next {
                Some(next) => {
                    ui.label(tr!("Another program on this computer answers there. landleft can use {port} instead.", port = next));
                    dialog::hint(ui, tr!("Editors already connected will need the new address: {address}", address = format!("http://127.0.0.1:{next}")));
                }
                None => {
                    ui.label(tr!("Another program on this computer answers there. Choose another port in the Server dialog."));
                }
            });
            dialog::footer(ui, |ui| {
                let leave = dialog::button(ui, tr!("Leave the Server Off"), ButtonKind::Plain, true).clicked().then_some(None);
                let use_next = next.filter(|next| dialog::button(ui, &tr!("Use {port}", port = next), ButtonKind::Primary, true).clicked());
                leave.or(use_next.map(Some))
            })
        });
        if let Some(Some(next)) = choice {
            self.tools.serving.port = next;
            self.start_server(ctx);
        }
        if choice.is_some() || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.tools.serving.port_used = None;
        }
    }

    fn leaving_dialog(&mut self, ctx: &Context) {
        if self.tools.serving.leaving.is_none() {
            return;
        }
        let mut names = names_of(&self.tools.serving.editors());
        names.extend(self.guest_names());
        names.sort();
        names.dedup();
        let title = match names.len() {
            0 => tr!("The server is running").into(),
            1 => tr!("Someone is connected").into(),
            count => tr!("{count} people are connected", count = count),
        };
        // only the window can be closed without the world
        let may_keep = matches!(self.tools.serving.leaving, Some(Leaving::CloseWindow)) && self.tools.serving.closing.may_hide();
        let (choice, x_clicked) = dialog::modal(ctx, "leaving", 510.0, DialogHeader::new(&title), |ui| {
            dialog::body(ui, |ui| {
                let world = self.world.as_ref().map_or("", |world| &world.name);
                ui.label(if names.is_empty() {
                    tr!("If it stops, nobody can reach {world} until landleft is opened again.", world = world)
                } else {
                    tr!("Working on {world}: {names}. If the server stops, their next upload will fail.", world = world, names = listed(&names))
                });
                if may_keep {
                    dialog::hint(ui, tr!("It can keep serving without its window, from the notification area."));
                    ui.checkbox(&mut self.tools.serving.closing.is_remembered, tr!("Remember my choice"));
                }
            });
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked().then_some(WhenClosed::Ask);
                let kept = (may_keep && dialog::button(ui, tr!("Keep Serving"), ButtonKind::Primary, true).clicked()).then_some(WhenClosed::Keep);
                let stop = |ui: &mut Ui| dialog::button(ui, tr!("Stop the Server"), ButtonKind::Danger, true).clicked().then_some(WhenClosed::Stop);
                let stopped = if may_keep { ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), stop).inner } else { stop(ui) };
                cancelled.or(kept).or(stopped)
            })
        });
        if choice.is_none() && !x_clicked && !ctx.input(|input| input.key_pressed(Key::Escape)) {
            return;
        }
        let Some(leaving) = self.tools.serving.leaving.take() else { return };
        let Some(choice @ (WhenClosed::Stop | WhenClosed::Keep)) = choice else { return };
        if may_keep && std::mem::take(&mut self.tools.serving.closing.is_remembered) {
            self.tools.serving.closing.when_closed = choice;
        }
        if choice == WhenClosed::Keep {
            // what went wrong is said in the status bar
            self.hide_window(ctx);
            return;
        }
        // to join another world, only once it is there
        if !matches!(leaving, Leaving::Join(_)) {
            self.tools.serving.stop();
        }
        self.leave(ctx, leaving);
    }

    /// Does what was asked for, once nothing keeps it from being done.
    pub fn leave(&mut self, ctx: &Context, leaving: Leaving) {
        match leaving {
            Leaving::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Leaving::CloseWorld => self.pending.push(Action::CloseWorld),
            Leaving::OpenAnother(task, path) => self.start(ctx, task, path),
            Leaving::Join(address) => {
                if self.wait_for_words(Leaving::Join(address.clone())).is_ok() {
                    self.look_for_world(ctx, &address, false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_named_once() {
        let visitor = |user: Option<&str>, program: &str| Visitor {
            user: user.map(str::to_string),
            program: program.into(),
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            last_deed: Deed::DownloadedArea,
            at: 0,
        };
        let names = names_of(&[visitor(Some("mvan"), "rosm"), visitor(Some("alice"), "JOSM"), visitor(Some("mvan"), "JOSM"), visitor(None, "rosm"), visitor(None, "")]);
        assert_eq!(names, ["127.0.0.1", "alice", "mvan", "rosm"]);
        assert_eq!((listed(&names[..1]), listed(&names[1..])), ("127.0.0.1".into(), "alice, mvan and rosm".into()));
    }
}
