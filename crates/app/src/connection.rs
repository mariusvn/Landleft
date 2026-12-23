//! The line between a guest and the host: the light of the toolbar and what it opens, what is said when it breaks, who is there.
//!
//! A slow line stops nothing. An interruption stops the work at once: a dialog says so until the line is back, or the person chooses to look
//! and read meanwhile.

use crate::action::Action;
use crate::app::App;
use crate::join::{log_in, release_notes, waiting_for_browser, Attempt};
use crate::network::shut_text;
use crate::tool::Tool;
use egui::{pos2, vec2, Color32, Context, FontId, Key, Popup, PopupCloseBehavior, RichText, Sense, Stroke, StrokeKind, Ui, UserAttentionType, ViewportCommand};
use i18n::tr;
use server::{Door, Reach, ShutBecause};
use session::line::{Health, Reason};
use session::{Connection, LoginFailure, News, Over, Present, Refused, Remote};
use std::time::{Duration, Instant};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::{self, icon};
use ui::theme;

/// UI.md, 16.3.
const SLOW_ANSWER: Duration = Duration::from_millis(300);
const LONG_WAIT: Duration = Duration::from_secs(1);
/// A slow line is only worth a sentence after this long.
const LASTING: Duration = Duration::from_secs(10);
/// An interruption that lasts longer may not end by itself.
const LONG_ABSENCE: Duration = Duration::from_secs(60);
/// The host looks this often whether the others can still come in.
const DOOR_WATCH: Duration = Duration::from_secs(5);

const BAND: Color32 = Color32::from_rgb(0x26, 0x21, 0x18);
const BAND_LINE: Color32 = Color32::from_rgb(0x5a, 0x4a, 0x2a);
const LABEL_WIDTH: f32 = 94.0;

pub const TOOL: Tool = Tool {
    frame: |app, ctx| app.connection_frame(ctx),
    on_world: |app, _| app.tools.connection = State::default(),
    on_news: |app, news| {
        match news {
            News::People(people) => app.meet(people),
            News::StartAgain => app.tools.connection.has_started_again = true,
            _ => {}
        }
    },
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// None: the session has not said yet.
    people: Option<Vec<Present>>,
    light: Light,
    /// The dialog about the present interruption was closed, to look and read.
    is_read_only: bool,
    /// The line is back, but not yet all that waited for it.
    is_catching_up: bool,
    /// The host did not know this window any more: what waited may have been given back instead of sent.
    has_started_again: bool,
    slow_since: Option<Instant>,
    is_slowness_said: bool,
    /// The last sentence of the status bar about the line: it goes away once it is no longer true.
    said: Option<String>,
    logging_in: Option<Attempt<Result<String, LoginFailure>>>,
    login_failure: Option<String>,
    door: DoorWatch,
}

/// What the host knows of the way in.
#[derive(Default)]
struct DoorWatch {
    looked_at: Option<Instant>,
    /// Since the server started.
    was_open: bool,
    /// Why it closed.
    trouble: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Light {
    #[default]
    Fine,
    Slow,
    Reconnecting,
    Disconnected,
}

impl Light {
    fn of(connection: &Connection) -> Light {
        match connection {
            Connection::Connected(health) if is_slow(health) => Light::Slow,
            Connection::Connected(_) => Light::Fine,
            Connection::Joining | Connection::Interrupted { .. } => Light::Reconnecting,
            Connection::Over(_) => Light::Disconnected,
        }
    }

    fn is_lost(self) -> bool {
        matches!(self, Light::Reconnecting | Light::Disconnected)
    }

    fn colour(self) -> Color32 {
        match self {
            Light::Fine => theme::ICON,
            Light::Slow | Light::Reconnecting => theme::WARN,
            Light::Disconnected => theme::ERROR,
        }
    }
}

fn is_slow(health: &Health) -> bool {
    health.delay.is_some_and(|delay| delay > SLOW_ANSWER) || health.waiting_for > LONG_WAIT
}

/// Someone who is there, once, whatever the number of their windows.
#[derive(PartialEq, Debug)]
struct Someone<'a> {
    name: &'a str,
    is_host: bool,
    /// In all their windows.
    is_away: bool,
    windows: Vec<u64>,
}

/// The host first, then in the order in which they came.
fn gather(people: &[Present]) -> Vec<Someone<'_>> {
    let mut gathered: Vec<(i64, Someone)> = Vec::new();
    for present in people {
        match gathered.iter_mut().find(|(user, _)| *user == present.user) {
            Some((_, someone)) => {
                someone.is_host |= present.is_host;
                someone.is_away &= present.is_away;
                someone.windows.push(present.window);
            }
            None => gathered.push((present.user, Someone { name: &present.name, is_host: present.is_host, is_away: present.is_away, windows: vec![present.window] })),
        }
    }
    gathered.sort_by_key(|(_, someone)| !someone.is_host);
    gathered.into_iter().map(|(_, someone)| someone).collect()
}

// ---------------- in words ----------------

/// What went wrong, and what to do.
pub struct Words {
    pub title: String,
    pub text: String,
    /// It is this landleft that is too old.
    pub is_outdated: bool,
}

impl Words {
    pub fn new(title: impl Into<String>, text: impl Into<String>) -> Words {
        Words { title: title.into(), text: text.into(), is_outdated: false }
    }
}

fn is_older(ours: &str, theirs: &str) -> bool {
    let numbers = |version: &str| version.split(['.', '-']).map_while(|number| number.parse::<u32>().ok()).collect::<Vec<_>>();
    numbers(ours) < numbers(theirs)
}

/// `host`: None while nobody knows who it is. `me`: the account of this window.
pub fn over_words(over: &Over, host: Option<&str>, me: &str) -> Words {
    let host = host.unwrap_or(tr!("the host"));
    match over {
        Over::Refused(Refused::OtherVersion(theirs)) => {
            let is_outdated = is_older(crate::VERSION, theirs);
            let title = if is_outdated { tr!("Update landleft on this computer first") } else { tr!("The host must update landleft first") };
            let text = tr!("This world is open in landleft {theirs}, and you have landleft {ours}. Both sides need the same version.", theirs = theirs, ours = crate::VERSION);
            Words { title: title.into(), text, is_outdated }
        }
        Over::Refused(Refused::RelayOnTheWay) => {
            Words::new(tr!("Something on the way blocks landleft"), tr!("This address only lets web pages through. Ask {host} for the direct address of the world.", host = host))
        }
        Over::Refused(Refused::NotLoggedIn) | Over::Told(Reason::LoggedOut) => {
            Words::new(tr!("You are logged out"), tr!("Your password has changed, or {host} ended this login. Log in again to go on.", host = host))
        }
        Over::Refused(Refused::OtherWorld) => Words::new(tr!("Another world is open there now"), tr!("Ask {host} to open this one again, then reconnect.", host = host)),
        Over::Refused(Refused::TooManyWindows) => {
            Words::new(tr!("This account already has too many windows open"), tr!("Close this world where you no longer use it, then try again."))
        }
        Over::Refused(Refused::NotThere(_)) => {
            Words::new(tr!("There is no world to join at this address"), tr!("What answers there is not landleft, or serves a world that cannot be joined."))
        }
        Over::Unreachable(_) => Words::new(tr!("Nobody answers at this address"), tr!("Look whether it is right, and ask {host} whether the world is open and its server started.", host = host)),
        Over::Told(Reason::Disabled) => Words::new(
            tr!("Your account was disabled"),
            tr!("{host} has disabled the account {name}: this world cannot be changed or read any more. Ask {host} to enable it.", host = host, name = me),
        ),
        Over::Told(Reason::Stopping | Reason::Leaving) => {
            Words::new(tr!("{host} has closed this world", host = host), tr!("Ask {host} to open it again, then reconnect.", host = host))
        }
        Over::Told(Reason::TooFarBehind | Reason::Misunderstood) => {
            Words::new(tr!("The two landleft no longer understood each other"), tr!("Reconnect to go on from the version of {host}.", host = host))
        }
    }
}

/// "Bréval, on the computer of mvan"; also among the recent worlds.
pub fn place_text(world: &str, host: &str) -> String {
    tr!("{world}, on the computer of {host}", world = world, host = host)
}

fn changes_text(count: usize) -> String {
    match count {
        0 => tr!("Nothing").into(),
        1 => tr!("1 change").into(),
        count => tr!("{count} changes", count = count),
    }
}

fn delay_text(delay: Option<Duration>) -> String {
    delay.map_or("—".into(), |delay| tr!("{count} ms", count = delay.as_millis().max(1)))
}

/// To the next second: a count down that ends with "in 0 seconds" would look stuck.
fn seconds(time: Duration) -> u64 {
    time.as_millis().div_ceil(1000) as u64
}

fn next_try_text(next_try: Duration) -> String {
    match seconds(next_try) {
        0 => tr!("now").into(),
        1 => tr!("in 1 second").into(),
        count => tr!("in {count} seconds", count = count),
    }
}

// ---------------- drawing ----------------

fn section(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        add(ui);
    });
}

fn fact(ui: &mut Ui, label: &str, value: &str, colour: Color32) {
    ui.horizontal(|ui| {
        let left = ui.cursor().left();
        dialog::label(ui, label);
        ui.add_space((left + LABEL_WIDTH + 10.0 - ui.cursor().left()).max(0.0));
        ui.label(RichText::new(value).color(colour));
    });
}

fn person_row(ui: &mut Ui, name: &str, note: &str, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    icons::paint(ui, icon!("user"), pos2(rect.left() + 7.0, rect.center().y), 14.0, theme::ICON);
    let note = ui.painter().text(rect.right_center(), egui::Align2::RIGHT_CENTER, note, FontId::proportional(12.0), colour);
    ui::panels::fit_text(ui, pos2(rect.left() + 20.0, rect.center().y), name, FontId::proportional(12.0), theme::TEXT, note.left() - rect.left() - 28.0);
}

fn separator(ui: &mut Ui) {
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y + 0.5, Stroke::new(1.0_f32, theme::BORDER));
}

/// A line over the map, and its button.
fn band(ui: &mut Ui, text: &str, button: &str) -> bool {
    let frame = egui::Frame::new().fill(BAND).inner_margin(egui::Margin { left: 10, right: 4, top: 0, bottom: 0 });
    let shown = egui::Panel::top("connection_band").exact_size(28.0).show_separator_line(false).frame(frame).show_inside(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let is_clicked = dialog::button(ui, button, ButtonKind::Plain, true).clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let (icon, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                icons::paint(ui, icon!("warning"), icon.center(), 14.0, theme::WARN);
                ui.add(egui::Label::new(RichText::new(text).color(theme::WARN)).truncate());
            });
            is_clicked
        })
        .inner
    });
    let rect = shown.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, BAND_LINE));
    shown.inner
}

impl App {
    fn line(&self) -> Option<&Remote> {
        self.world.as_ref()?.session.afar()
    }

    /// The world is on another computer.
    pub fn is_guest(&self) -> bool {
        self.line().is_some()
    }

    pub fn host(&self) -> &str {
        self.world.as_ref().and_then(|world| world.afar.as_ref()).map_or("", |afar| &afar.host)
    }

    fn my_name(&self) -> String {
        self.line().and_then(Remote::myself).map(|myself| myself.name).unwrap_or_default()
    }

    /// Why a guest can change nothing for now.
    pub fn line_refusal(&self) -> Option<&'static str> {
        (self.is_guest() && self.tools.connection.light.is_lost()).then(|| tr!("The connection to the host is lost"))
    }

    /// What was typed or done here and has not reached the host.
    fn unsent(&self) -> usize {
        match self.line().map(Remote::connection) {
            // on their way
            Some(Connection::Connected(health)) if health.waiting_for <= LONG_WAIT => 0,
            _ => self.live.unsafe_changes() + self.unanswered_changes(),
        }
    }

    // ---------------- who is there ----------------

    fn meet(&mut self, people: &[Present]) {
        let before = self.tools.connection.people.replace(people.to_vec());
        let Some(before) = before else { return };
        let is_there = |people: &[Present], user: i64| people.iter().any(|present| present.user == user);
        let left = before.iter().find(|present| !is_there(people, present.user));
        let came = people.iter().find(|present| !is_there(&before, present.user));
        if let Some(present) = came {
            self.status = Some((tr!("{name} has joined", name = present.name), false));
        } else if let Some(present) = left {
            self.status = Some((tr!("{name} has left", name = present.name), false));
        }
    }

    /// Everybody but this window's person.
    fn others(&self) -> Vec<Someone<'_>> {
        let me = self.my_name();
        let is_me = |someone: &Someone| if self.is_guest() { someone.name == me } else { someone.is_host };
        gather(self.tools.connection.people.as_deref().unwrap_or_default()).into_iter().filter(|someone| !is_me(someone)).collect()
    }

    /// Who has joined the world of this window.
    pub fn guest_names(&self) -> Vec<String> {
        if self.is_guest() { Vec::new() } else { self.others().iter().map(|guest| guest.name.to_string()).collect() }
    }

    /// `store::User::id` of those who have this world open.
    pub fn users_there(&self) -> Vec<i64> {
        self.tools.connection.people.iter().flatten().filter(|present| !present.is_away).map(|present| present.user).collect()
    }

    // ---------------- the light ----------------

    pub fn connection_light(&mut self, ui: &mut Ui) {
        let is_guest = self.is_guest();
        if !is_guest && !self.is_open_to_network() && self.guest_names().is_empty() {
            return;
        }
        let light = self.tools.connection.light;
        let others = self.others().iter().filter(|someone| !someone.is_away).count();
        let text = match light {
            Light::Fine => others.to_string(),
            Light::Slow => tr!("Slow").into(),
            Light::Reconnecting => tr!("Reconnecting…").into(),
            Light::Disconnected => tr!("Disconnected").into(),
        };
        let words = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(12.0), if light == Light::Fine { theme::MENU_TEXT } else { light.colour() });
        let (rect, response) = ui.allocate_exact_size(vec2(8.0 + 16.0 + 6.0 + words.size().x + 8.0, 28.0), Sense::click());
        let popup = Popup::from_toggle_button_response(&response).close_behavior(PopupCloseBehavior::CloseOnClickOutside).frame(dialog::frame()).width(300.0);
        if popup.is_open() || response.hovered() || response.has_focus() {
            let line = if response.has_focus() { theme::FOCUS } else { theme::HOVER_BORDER };
            ui.painter().rect(rect, 3.0, theme::HOVER, Stroke::new(1.0_f32, line), StrokeKind::Inside);
        }
        icons::paint(ui, icon!("user"), pos2(rect.left() + 16.0, rect.center().y), 16.0, light.colour());
        ui.painter().galley(pos2(rect.left() + 30.0, rect.center().y - words.size().y / 2.0), words, light.colour());
        let tooltip = if light == Light::Fine { tr!("Who else is there") } else { tr!("How the connection is") };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{tooltip}: {text}")));
        popup.show(|ui| {
            ui.set_width(300.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            if is_guest { self.guest_popup(ui) } else { self.host_popup(ui) }
        });
        if !Popup::is_any_open(ui.ctx()) {
            response.on_hover_text(tooltip);
        }
    }

    fn guest_popup(&mut self, ui: &mut Ui) {
        let Some(connection) = self.line().map(Remote::connection) else { return };
        ui.ctx().request_repaint_after(LONG_WAIT / 2);
        let (light, unsent) = (self.tools.connection.light, self.unsent());
        section(ui, |ui| {
            let world = self.world.as_ref().map_or("", |world| &world.name);
            ui.add(egui::Label::new(RichText::new(place_text(world, self.host())).font(theme::semibold(12.0)).color(theme::SEL_TEXT)).wrap());
            match &connection {
                Connection::Connected(health) => fact(ui, tr!("Delay"), &delay_text(health.delay), if health.delay.is_some_and(|delay| delay > SLOW_ANSWER) { theme::WARN } else { theme::TEXT }),
                Connection::Joining => fact(ui, tr!("Next try"), tr!("now"), theme::TEXT),
                Connection::Interrupted { lasting, next_try } => {
                    fact(ui, tr!("Last answer"), &tr!("{count} seconds ago", count = seconds(*lasting)), theme::TEXT);
                    fact(ui, tr!("Next try"), &next_try_text(*next_try), theme::TEXT);
                }
                Connection::Over(over) => {
                    let words = over_words(over, Some(self.host()), &self.my_name());
                    ui.add(egui::Label::new(format!("{}. {}", words.title, words.text)).wrap());
                }
            }
            fact(ui, tr!("To be sent"), &changes_text(unsent), if unsent > 0 { theme::WARN } else { theme::TEXT });
        });
        if !light.is_lost() {
            separator(ui);
            section(ui, |ui| {
                let me = self.my_name();
                for someone in gather(self.tools.connection.people.as_deref().unwrap_or_default()) {
                    let note = if someone.name == me {
                        tr!("you")
                    } else if someone.is_away {
                        tr!("away")
                    } else if someone.is_host {
                        tr!("host")
                    } else {
                        ""
                    };
                    person_row(ui, someone.name, note, dialog::HINT);
                }
            });
        }
        dialog::footer(ui, |ui| {
            if dialog::button(ui, if unsent > 0 { tr!("Leave…") } else { tr!("Leave") }, ButtonKind::Plain, true).clicked() {
                self.pending.push(Action::CloseWorld);
                Popup::close_all(ui.ctx());
            }
            // a line that is only slow is there: another one would not be faster
            if light.is_lost() {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if dialog::button(ui, tr!("Reconnect Now"), ButtonKind::Plain, true).clicked() {
                        self.reconnect();
                        Popup::close_all(ui.ctx());
                    }
                });
            }
        });
    }

    fn host_popup(&mut self, ui: &mut Ui) {
        ui.ctx().request_repaint_after(LONG_WAIT);
        section(ui, |ui| {
            let world = self.world.as_ref().map_or("", |world| &world.name);
            let title = match self.chosen_reach().0 {
                Reach::Internet => tr!("{world} is open to the internet", world = world),
                Reach::Network => tr!("{world} is open to your network", world = world),
                Reach::ThisComputer => tr!("{world} is open to this computer", world = world),
            };
            ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(12.0)).color(theme::SEL_TEXT)).wrap());
            let address = self.server_address().unwrap_or_else(|| "—".into());
            fact(ui, tr!("Address"), &address, theme::TEXT);
        });
        separator(ui);
        section(ui, |ui| {
            let lines = self.world.as_ref().and_then(|world| world.here.as_ref()).map(|here| here.guests.lines()).unwrap_or_default();
            let guests = self.others();
            if guests.is_empty() {
                dialog::hint(ui, tr!("Nobody else is there."));
            }
            for guest in guests {
                // the slowest of their windows
                let healths = lines.iter().filter(|line| guest.windows.contains(&line.0)).filter_map(|line| line.1);
                match healths.max_by_key(|health| (is_slow(health), health.delay)) {
                    Some(health) if is_slow(&health) => person_row(ui, guest.name, &tr!("{delay}, slow", delay = delay_text(health.delay)), theme::WARN),
                    Some(health) => person_row(ui, guest.name, &delay_text(health.delay), dialog::HINT),
                    None => person_row(ui, guest.name, tr!("away"), theme::WARN),
                }
            }
        });
        let before = self.pending.len();
        dialog::footer(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                self.footer_button(ui, Action::ServerSettings);
                self.footer_button(ui, Action::Users);
            });
        });
        if self.pending.len() > before {
            Popup::close_all(ui.ctx());
        }
    }

    /// Tries now, or explains again why trying would change nothing.
    fn reconnect(&mut self) {
        if let Some(remote) = self.line() {
            match remote.connection() {
                Connection::Over(Over::Refused(Refused::NotLoggedIn) | Over::Told(Reason::LoggedOut)) => self.tools.connection.is_read_only = false,
                _ => remote.reconnect(None),
            }
        }
    }

    // ---------------- interruptions ----------------

    /// To be called even while the window is not drawn.
    pub fn follow_connection(&mut self, ctx: &Context) {
        let Some(connection) = self.line().map(Remote::connection) else { return self.follow_door(ctx) };
        let (light, now) = (Light::of(&connection), Instant::now());
        let has_unsent = self.live.unsafe_changes() + self.unanswered_changes() > 0 || matches!(&connection, Connection::Connected(health) if !health.waiting_for.is_zero());
        let host = self.host().to_string();
        let state = &mut self.tools.connection;
        let before = std::mem::replace(&mut state.light, light);
        let mut sentence: Option<String> = None;
        // what the status bar says of the line is no longer true
        let mut is_past = light.is_lost() && !before.is_lost();
        if is_past {
            state.is_catching_up = true;
            state.is_read_only = false;
            if ctx.input(|input| input.viewport().focused) == Some(false) {
                ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
            }
        }
        if light == Light::Disconnected && before != Light::Disconnected {
            // it no longer comes back by itself: there is something to do
            state.is_read_only = false;
            state.login_failure = None;
        }
        if state.is_catching_up && !light.is_lost() && !before.is_lost() && !has_unsent {
            state.is_catching_up = false;
            let has_started_again = std::mem::take(&mut state.has_started_again);
            sentence = Some(if has_started_again { tr!("Connected again.") } else { tr!("Connected again, everything was sent.") }.into());
        }
        if light == Light::Slow {
            let since = *state.slow_since.get_or_insert(now);
            if now - since > LASTING && !std::mem::replace(&mut state.is_slowness_said, true) {
                sentence = Some(tr!("The connection to {host} is slow. Changes may take a moment to reach the others.", host = host));
            }
        } else {
            state.slow_since = None;
            is_past |= std::mem::take(&mut state.is_slowness_said);
        }
        if is_past
            && let Some(said) = state.said.take()
            && self.status.as_ref().is_some_and(|status| status.0 == said)
        {
            self.status = None;
        }
        if let Some(sentence) = sentence {
            state.said = Some(sentence.clone());
            self.status = Some((sentence, false));
        }
        // the seconds that are shown, and a line that becomes slow: nothing else wakes the window for them
        ctx.request_repaint_after(if light.is_lost() { LONG_WAIT / 4 } else { LONG_WAIT });
    }

    /// For the host: whether those who could come in still can.
    fn follow_door(&mut self, ctx: &Context) {
        // none for a moment when what it is open to changes: it starts again
        let Some((server, _)) = self.tools.serving.server.as_ref().filter(|_| self.is_open_to_network()) else {
            self.tools.connection.door = DoorWatch::default();
            return;
        };
        let reach = self.chosen_reach().0;
        let watch = &mut self.tools.connection.door;
        ctx.request_repaint_after(DOOR_WATCH);
        if watch.looked_at.is_some_and(|at| at.elapsed() < DOOR_WATCH) {
            return;
        }
        watch.looked_at = Some(Instant::now());
        let trouble = if server.network_address().is_none() {
            Some(tr!("Nobody can reach this world any more: this computer has no network.").to_string())
        } else if reach == Reach::Internet {
            match server.door() {
                Some(Door::Opening) => return,
                Some(Door::Shut(ShutBecause::NoNetwork)) => Some(tr!("Nobody can reach this world any more: this computer has no network.").into()),
                Some(Door::Shut(because)) => Some(tr!("Nobody can reach this world from the internet any more. {reason}.", reason = shut_text(&because).trim_end_matches('.'))),
                Some(Door::Open(_)) | None => None,
            }
        } else {
            None
        };
        watch.was_open |= trouble.is_none();
        // one that never opened is explained where it is asked for
        watch.trouble = trouble.filter(|_| watch.was_open);
    }

    /// Over the map: why nothing can be changed, or why nobody comes.
    pub fn connection_band(&mut self, ui: &mut Ui) {
        if !self.is_guest() {
            if let Some(trouble) = self.tools.connection.door.trouble.clone()
                && band(ui, &trouble, ui::keymap::Action::label(Action::ServerSettings))
            {
                self.pending.push(Action::ServerSettings);
            }
            return;
        }
        if !(self.tools.connection.light.is_lost() && self.tools.connection.is_read_only) {
            return;
        }
        let text = match self.unsent() {
            0 => tr!("Read only: the connection to {host} is lost.", host = self.host()),
            1 => tr!("Read only: the connection to {host} is lost. 1 change waits to be sent.", host = self.host()),
            count => tr!("Read only: the connection to {host} is lost. {count} changes wait to be sent.", host = self.host(), count = count),
        };
        if band(ui, &text, tr!("Reconnect Now")) {
            self.reconnect();
        }
    }

    fn connection_frame(&mut self, ctx: &Context) {
        self.follow_login(ctx);
        let state = &self.tools.connection;
        // another dialog may be about leaving
        if state.is_read_only || !state.light.is_lost() || self.tools.join.is_open() || self.tools.unsent.is_leaving() {
            return;
        }
        match self.line().map(Remote::connection) {
            Some(Connection::Over(over)) => self.over_dialog(ctx, &over),
            Some(Connection::Interrupted { lasting, next_try }) => self.interruption_dialog(ctx, lasting, next_try),
            Some(Connection::Joining) => self.interruption_dialog(ctx, Duration::ZERO, Duration::ZERO),
            Some(Connection::Connected(_)) | None => {}
        }
    }

    fn follow_login(&mut self, ctx: &Context) {
        let Some(attempt) = &mut self.tools.connection.logging_in else { return };
        let result = attempt.follow(ctx);
        if result.is_none() && attempt.is_running() {
            return;
        }
        self.tools.connection.logging_in = None;
        match result {
            Some(Ok(token)) => {
                if let Some((world, afar)) = self.world.as_ref().and_then(|world| Some((world, world.afar.as_ref()?))) {
                    let place = crate::logins::place_of(&afar.address.to_string(), &world.id);
                    self.tools.join.logins.replace_token(&place, token.clone());
                }
                if let Some(remote) = self.line() {
                    remote.reconnect(Some(token));
                }
            }
            Some(Err(LoginFailure::Cancelled)) => {}
            Some(Err(e)) => self.tools.connection.login_failure = Some(e.to_string()),
            None => self.tools.connection.login_failure = Some(tr!("an unexpected error").into()),
        }
    }

    fn interruption_dialog(&mut self, ctx: &Context, lasting: Duration, next_try: Duration) {
        let unsent = self.unsent();
        let title = tr!("Connection to {host} lost", host = self.host());
        let (answer, x_clicked) = dialog::modal(ctx, "interruption", 460.0, DialogHeader::new(&title).icon(icon!("warning"), theme::WARN), |ui| {
            dialog::body(ui, |ui| {
                ui.label(match seconds(next_try) {
                    0 => tr!("landleft is trying again…").into(),
                    1 => tr!("landleft is trying again… Next try in 1 second.").into(),
                    count => tr!("landleft is trying again… Next try in {count} seconds.", count = count),
                });
                ui.add(
                    egui::Label::new(match unsent {
                        0 => tr!("Nothing you wrote is lost.").into(),
                        1 => tr!("Nothing you wrote is lost: 1 change will be sent as soon as the connection is back.").into(),
                        count => tr!("Nothing you wrote is lost: {count} changes will be sent as soon as the connection is back.", count = count),
                    })
                    .wrap(),
                );
                if lasting > LONG_ABSENCE {
                    dialog::hint(ui, tr!("If {host} has a new address, leave and join there.", host = self.host()));
                }
            });
            dialog::footer(ui, |ui| {
                let again = dialog::button(ui, tr!("Reconnect Now"), ButtonKind::Primary, true).clicked().then_some(Answer::Again);
                let read = dialog::button(ui, tr!("Read Only"), ButtonKind::Plain, true).clicked().then_some(Answer::Read);
                let leave = ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    dialog::button(ui, if unsent > 0 { tr!("Leave…") } else { tr!("Leave") }, ButtonKind::Danger, true).clicked().then_some(Answer::Leave)
                });
                again.or(read).or(leave.inner)
            })
        });
        self.answer(ctx, answer, x_clicked);
    }

    /// It does not come back by itself.
    fn over_dialog(&mut self, ctx: &Context, over: &Over) {
        let words = over_words(over, Some(self.host()), &self.my_name());
        let unsent = self.unsent();
        let must_log_in = matches!(over, Over::Refused(Refused::NotLoggedIn) | Over::Told(Reason::LoggedOut));
        let page = self.tools.connection.logging_in.as_ref().map(Attempt::page);
        let failure = self.tools.connection.login_failure.clone();
        let (answer, x_clicked) = dialog::modal(ctx, "disconnected", 460.0, DialogHeader::new(&words.title).icon(icon!("error"), dialog::ICON_RED), |ui| {
            dialog::body(ui, |ui| {
                ui.add(egui::Label::new(&words.text).wrap());
                match unsent {
                    0 => {}
                    1 => drop(dialog::hint(ui, tr!("1 change was not sent. You will see it before you leave."))),
                    count => drop(dialog::hint(ui, tr!("{count} changes were not sent. You will see them before you leave.", count = count))),
                }
                if let Some(Some(page)) = page.clone() {
                    waiting_for_browser(ui, page);
                }
                if let Some(failure) = &failure {
                    dialog::error_line(ui, failure);
                }
            });
            dialog::footer(ui, |ui| {
                // the other button would change nothing by itself
                let is_hopeless = matches!(over, Over::Told(Reason::Disabled) | Over::Refused(Refused::OtherVersion(_)));
                let (leave_kind, again_kind) = if is_hopeless { (ButtonKind::Primary, ButtonKind::Plain) } else { (ButtonKind::Plain, ButtonKind::Primary) };
                let leave = dialog::button(ui, if unsent > 0 { tr!("Leave…") } else { tr!("Leave") }, leave_kind, true).clicked().then_some(Answer::Leave);
                let again = if must_log_in {
                    dialog::button(ui, tr!("Log In Again"), ButtonKind::Primary, page.is_none()).clicked().then_some(Answer::LogIn)
                } else {
                    dialog::button(ui, tr!("Try Again"), again_kind, true).clicked().then_some(Answer::Again)
                };
                // what was read stays there to be read, but not after the account was disabled
                let can_read = !matches!(over, Over::Told(Reason::Disabled));
                let read = (can_read && dialog::button(ui, tr!("Read Only"), ButtonKind::Plain, true).clicked()).then_some(Answer::Read);
                if words.is_outdated {
                    release_notes(ui);
                }
                leave.or(again).or(read)
            })
        });
        self.answer(ctx, answer, x_clicked);
    }

    /// Closing the dialog is not leaving: there is something to read under it.
    fn answer(&mut self, ctx: &Context, answer: Option<Answer>, x_clicked: bool) {
        match answer {
            Some(Answer::Again) => {
                if let Some(remote) = self.line() {
                    remote.reconnect(None);
                }
            }
            Some(Answer::LogIn) => {
                let Some(address) = self.world.as_ref().and_then(|world| world.afar.as_ref()).map(|afar| afar.address.clone()) else { return };
                self.tools.connection.login_failure = None;
                self.tools.connection.logging_in = Some(Attempt::start(ctx, move |asking| log_in(&address, asking)));
            }
            Some(Answer::Leave) => self.pending.push(Action::CloseWorld),
            Some(Answer::Read) => self.tools.connection.is_read_only = true,
            None => self.tools.connection.is_read_only |= x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)),
        }
    }
}

enum Answer {
    Again,
    LogIn,
    Read,
    Leave,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_says_what_ui_md_says() {
        let connected = |delay: u64, waiting_for: u64| Connection::Connected(Health { delay: Some(Duration::from_millis(delay)), silent_for: Duration::from_secs(2), waiting_for: Duration::from_millis(waiting_for) });
        for (connection, light) in [
            (Connection::Connected(Health { delay: None, silent_for: Duration::ZERO, waiting_for: Duration::ZERO }), Light::Fine),
            (connected(300, 1000), Light::Fine),
            (connected(301, 0), Light::Slow),
            (connected(20, 1001), Light::Slow),
            (Connection::Interrupted { lasting: Duration::ZERO, next_try: Duration::ZERO }, Light::Reconnecting),
            (Connection::Over(Over::Told(Reason::Stopping)), Light::Disconnected),
        ] {
            assert_eq!(Light::of(&connection), light, "{connection:?}");
        }
    }

    #[test]
    fn somebody_with_two_windows_is_there_once() {
        let present = |window, user, name: &str, is_host, is_away| Present { window, user, name: name.into(), is_host, is_away };
        let people = [present(1, 2, "alice", false, true), present(2, 1, "mvan", true, false), present(3, 2, "alice", false, false), present(4, 3, "iris", false, true)];
        let gathered = gather(&people);
        assert_eq!(gathered.iter().map(|someone| (someone.name, someone.is_away)).collect::<Vec<_>>(), [("mvan", false), ("alice", false), ("iris", true)]);
        assert_eq!(gathered[1].windows, [1, 3]);
    }

    #[test]
    fn the_older_landleft_is_the_one_to_update() {
        assert!(is_older("0.2.0", "0.10.0") && is_older("0.2", "0.2.1") && !is_older("0.3.0", "0.2.9") && !is_older("0.3.0", "0.3.0"));
    }
}
