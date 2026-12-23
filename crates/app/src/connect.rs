//! Connect an Editor: one page per program, and a test that waits for its first request.

use crate::action::Action;
use crate::app::App;
use crate::reading::Reading;
use egui::{Context, Key, RichText, Ui};
use server::Reach;
use i18n::tr;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;
use store::Millis;
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::{self, icon};

/// Where rosm, and JOSM too, listen to the other programs of this computer.
pub const REMOTE_CONTROL_PORT: u16 = 8111;
/// After this long without a sign from rosm, the user is told what may be in the way.
const PATIENCE: Millis = 15_000;
const ROSM_ANSWERS_WITHIN: Duration = Duration::from_secs(2);
const VALUE_WIDTH: f32 = 340.0;

/// What rosm made of the request to connect.
#[derive(PartialEq, Debug)]
enum RosmAnswer {
    /// It asks its user.
    Asked,
    /// Nobody listens there.
    Silent,
    /// The program that listens instead.
    Other(String),
    /// Its words. An older rosm does not know the request.
    Refused(String),
}

pub struct ConnectDialog {
    /// rosm, JOSM, others.
    page: usize,
    /// A personal address speaks for one of them.
    users: Vec<(i64, String)>,
    chosen_user: usize,
    /// For this user.
    making_key: Reading<Result<(i64, String), String>>,
    contact: Reading<Result<RosmAnswer, String>>,
    rosm_answer: Option<RosmAnswer>,
    waiting_since: Option<Millis>,
    /// Who made the request that was waited for.
    arrived: Option<String>,
    error: Option<String>,
}

/// The answer of a program of this computer: its status and its text.
pub fn ask(port: u16, target: &str, patience: Duration) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(1))?;
    stream.set_read_timeout(Some(patience))?;
    // in one piece: rosm only reads the beginning, and what would come after could break the connection
    stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes())?;
    let mut answer = Vec::new();
    let read = stream.take(65_536).read_to_end(&mut answer);
    if answer.is_empty() {
        read?;
    }
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
    let status = head.split(' ').nth(1).and_then(|status| status.parse().ok()).ok_or(std::io::ErrorKind::InvalidData)?;
    Ok((status, body.trim().to_string()))
}

/// Asks rosm to work on the world served at this address. JOSM listens at the same port: first, who is there.
fn call_rosm(port: u16, address: &str, world_name: &str) -> RosmAnswer {
    let Ok((_, version)) = ask(port, "/version", ROSM_ANSWERS_WITHIN) else { return RosmAnswer::Silent };
    let program = version.split("\"application\"").nth(1).and_then(|rest| rest.split('"').nth(1)).unwrap_or_default();
    if !program.starts_with("rosm") {
        return RosmAnswer::Other(if program.is_empty() { tr!("Another program").into() } else { program.into() });
    }
    let encoded = |text: &str| form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    match ask(port, &format!("/landleft_connect?address={}&name={}", encoded(address), encoded(world_name)), ROSM_ANSWERS_WITHIN) {
        Ok((200, _)) => RosmAnswer::Asked,
        Ok((_, words)) => RosmAnswer::Refused(words),
        Err(_) => RosmAnswer::Silent,
    }
}

/// A row of a grid: a value to paste elsewhere, and the button that copies it.
pub fn value_to_copy(ui: &mut Ui, label: &str, value: &str) {
    dialog::label(ui, label);
    ui.horizontal(|ui| {
        let mut shown = value;
        ui.add(egui::TextEdit::singleline(&mut shown).font(egui::TextStyle::Monospace).desired_width(VALUE_WIDTH - 30.0));
        if icons::button(ui, 24.0, icon!("copy"), tr!("Copy"), true, false).clicked() {
            ui.ctx().copy_text(value.into());
        }
    });
    ui.end_row();
}

fn step(ui: &mut Ui, number: usize, text: &str) {
    ui.horizontal(|ui| {
        dialog::label(ui, format!("{number}."));
        ui.add(egui::Label::new(text).wrap());
    });
}

fn values(ui: &mut Ui, id: &str, rows: &[(&str, String)]) {
    ui.indent(id, |ui| {
        egui::Grid::new(id).num_columns(2).min_col_width(70.0).spacing([12.0, 6.0]).show(ui, |ui| rows.iter().for_each(|(label, value)| value_to_copy(ui, label, value)));
    });
}

impl ConnectDialog {
    fn wait_for_request(&mut self) {
        (self.waiting_since, self.arrived) = (Some(store::now()), None);
    }

    /// Whether a request of this program is the one waited for on this page.
    fn is_awaited(&self, program: &str) -> bool {
        match self.page {
            0 => program == "rosm",
            1 => program == "JOSM",
            _ => !matches!(program, "rosm" | "JOSM"),
        }
    }
}

impl App {
    pub fn open_connect_dialog(&mut self) {
        let Some(here) = self.world.as_ref().and_then(|world| world.here.as_ref()) else { return };
        let keys = &mut self.tools.serving.personal_keys;
        let mut read = || -> store::Result<Vec<store::User>> {
            let snapshot = here.world.read()?;
            let users = snapshot.users()?;
            for user in &users {
                // taken back since, with the password or by another landleft
                if let Some(key) = keys.of(here.world.id(), user.id)
                    && !server::is_key_of(&snapshot, key, user.id)?
                {
                    keys.forget(here.world.id(), user.id);
                }
            }
            Ok(users)
        };
        let (users, error) = read().map_or_else(|e| (vec![], Some(e.to_string())), |users| (users, None));
        self.tools.serving.connect = Some(ConnectDialog {
            page: 0,
            users: users.into_iter().filter(|user| !user.disabled).map(|user| (user.id, user.name)).collect(),
            chosen_user: 0,
            making_key: Reading::default(),
            contact: Reading::default(),
            rosm_answer: None,
            waiting_since: None,
            arrived: None,
            error,
        });
    }
}

pub fn show(app: &mut App, ctx: &Context) {
    let Some(mut connecting) = app.tools.serving.connect.take() else { return };
    follow(app, ctx, &mut connecting);
    let header = DialogHeader::new(tr!("Connect an Editor")).icon(icon!("plugin"), dialog::ICON_BLUE);
    let (closes, x_clicked) = dialog::modal(ctx, "connect", 540.0, header, |ui| {
        dialog::body(ui, |ui| {
            let address = if app.is_guest() { app.server_address() } else { app.tools.serving.server.as_ref().map(|(server, _)| server.address()) };
            let Some(address) = address else {
                ui.label(tr!("Editors connect to the server of this world, which is off."));
                let is_starting = app.tools.serving.is_on();
                if dialog::button(ui, if is_starting { tr!("Starting…") } else { tr!("Start the Server") }, ButtonKind::Primary, !is_starting).clicked() {
                    app.start_server(ctx);
                }
                return;
            };
            if dialog::segmented(ui, &mut connecting.page, &["rosm", "JOSM", tr!("Other programs")]) {
                (connecting.waiting_since, connecting.arrived) = (None, None);
            }
            ui.add_space(4.0);
            app.moved_notice(ui);
            // these two may be on another computer, once the server is open to the network
            let shared = app.server_address().unwrap_or(address.clone());
            match connecting.page {
                0 => rosm_page(app, ui, &mut connecting, &address, &shared),
                1 => josm_page(app, ui, &mut connecting, &shared),
                _ => other_page(app, ui, &mut connecting, &shared),
            }
            if let Some(error) = &connecting.error {
                dialog::error_line(ui, error);
            }
        });
        dialog::footer(ui, |ui| footer(ui, &mut connecting, app.tools.serving.server.is_some()))
    });
    let is_left = app.pending.contains(&Action::Users);
    if !(closes || x_clicked || is_left || ctx.input(|input| input.key_pressed(Key::Escape))) {
        app.tools.serving.connect = Some(connecting);
    } else {
        app.tools.serving.network.has_moved = false;
    }
}

fn follow(app: &mut App, ctx: &Context, connecting: &mut ConnectDialog) {
    match connecting.contact.finished() {
        Some(Ok(answer)) => {
            // only the host sees who comes
            if answer == RosmAnswer::Asked && !app.is_guest() {
                connecting.wait_for_request();
            }
            connecting.rosm_answer = Some(answer);
        }
        Some(Err(e)) => connecting.error = Some(e),
        None => {}
    }
    match connecting.making_key.finished() {
        Some(Ok((user, key))) => {
            if let Some(world) = &app.world {
                app.tools.serving.personal_keys.keep(&world.id, user, key);
            }
        }
        Some(Err(e)) => connecting.error = Some(e),
        None => {}
    }
    let Some(since) = connecting.waiting_since else { return };
    ctx.request_repaint_after(Duration::from_millis(500));
    if let Some(visitor) = app.tools.serving.visitors().into_iter().find(|visitor| visitor.at >= since && connecting.is_awaited(&visitor.program)) {
        connecting.waiting_since = None;
        connecting.arrived = Some(match visitor.user {
            Some(user) => tr!("{program} is connected, as {name}", program = visitor.program, name = user),
            None => tr!("{program} is connected", program = visitor.program),
        });
    }
}

fn footer(ui: &mut Ui, connecting: &mut ConnectDialog, is_running: bool) -> bool {
    let closes = dialog::button(ui, tr!("Close"), ButtonKind::Plain, true).clicked();
    if !is_running {
        return closes;
    }
    if connecting.waiting_since.is_some() {
        if dialog::button(ui, tr!("Stop Waiting"), ButtonKind::Plain, true).clicked() {
            connecting.waiting_since = None;
        }
    } else if connecting.page > 0 && dialog::button(ui, tr!("Test"), ButtonKind::Plain, true).clicked() {
        connecting.wait_for_request();
    }
    let program = ["rosm", "JOSM", tr!("the program")][connecting.page];
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        if let Some(arrived) = &connecting.arrived {
            ui.label(RichText::new(arrived).color(dialog::OK));
        } else if connecting.waiting_since.is_some() {
            dialog::hint(ui, tr!("Waiting for the first request from {program}…", program = program));
        }
    });
    closes
}

fn rosm_page(app: &App, ui: &mut Ui, connecting: &mut ConnectDialog, address: &str, shared: &str) {
    ui.label(tr!("rosm asks before it changes server, and its layers stay open."));
    let is_calling = connecting.contact.is_running();
    if dialog::button(ui, tr!("Connect rosm"), ButtonKind::Primary, !is_calling).clicked() {
        let (address, world_name) = (address.to_string(), app.world.as_ref().map_or(String::new(), |world| world.name.clone()));
        (connecting.rosm_answer, connecting.arrived, connecting.waiting_since) = (None, None, None);
        connecting.contact = Reading::start(ui.ctx(), move || Ok(call_rosm(REMOTE_CONTROL_PORT, &address, &world_name)));
    }
    if is_calling {
        dialog::hint(ui, tr!("Calling rosm…"));
    }
    if app.chosen_reach().0.is_open() {
        ui.label(tr!("For a rosm on another computer: Preferences, Connection, Private server, then this address."));
        values(ui, "rosm_address", &[(tr!("Address"), shared.to_string())]);
    }
    let Some(answer) = connecting.rosm_answer.as_ref().filter(|_| connecting.arrived.is_none()) else { return };
    let (title, advice) = match answer {
        RosmAnswer::Asked if connecting.waiting_since.is_some_and(|since| store::now() - since > PATIENCE) => (
            tr!("rosm has not connected yet").to_string(),
            tr!("If it shows no question, or if its button does nothing, close the other dialogs that are open in rosm and connect again. If it already works on this world, there is nothing to do.").to_string(),
        ),
        RosmAnswer::Asked => {
            ui.label(tr!("rosm received the request: answer the question in its window."));
            return;
        }
        RosmAnswer::Silent => (
            tr!("rosm does not answer").to_string(),
            tr!("Open it, turn on Remote control in its preferences, then connect again.").to_string(),
        ),
        RosmAnswer::Other(program) => (
            tr!("{program} answers in place of rosm", program = program),
            tr!("Both listen at port {port}. Close it, or turn off its remote control, then restart rosm.", port = REMOTE_CONTROL_PORT),
        ),
        RosmAnswer::Refused(words) => (tr!("rosm refused").to_string(), tr!("It may be too old to know landleft. Its answer: {answer}", answer = words)),
    };
    dialog::alert(ui, false, &title, |ui| ui.add(egui::Label::new(advice).wrap()));
}

/// Whose address it is, and the address once it is made.
fn personal_address(app: &mut App, ui: &mut Ui, connecting: &mut ConnectDialog, address: &str) -> Option<String> {
    let world = app.world.as_ref()?.here.as_ref()?.world.clone();
    let (user, name) = connecting.users.get(connecting.chosen_user)?.clone();
    let key = app.tools.serving.personal_keys.of(world.id(), user).map(str::to_string);
    ui.indent("personal", |ui| {
        ui.horizontal(|ui| {
            dialog::label(ui, tr!("For"));
            let name_of = |index: usize| connecting.users[index].1.as_str();
            let mut chosen = connecting.chosen_user;
            egui::ComboBox::from_id_salt("user").selected_text(name.as_str()).show_index(ui, &mut chosen, connecting.users.len(), name_of);
            connecting.chosen_user = chosen;
            let is_ready = !connecting.making_key.is_running();
            let button = match &key {
                None => dialog::button(ui, tr!("Make a Personal Address"), ButtonKind::Primary, is_ready),
                Some(_) => dialog::button(ui, tr!("Make a New One"), ButtonKind::Plain, is_ready).on_hover_text(tr!("The present address stops working")),
            };
            if button.clicked() {
                let old = key.clone();
                connecting.making_key = Reading::start(ui.ctx(), move || {
                    let new = server::create_key(&world, user).map_err(|e| e.to_string())?;
                    if let Some(old) = old {
                        server::take_back_key(&world, &old).map_err(|e| e.to_string())?;
                    }
                    Ok((user, new))
                });
            }
            app.footer_button(ui, Action::Users);
        });
        dialog::hint(ui, tr!("Whoever has this address acts in the name of {name}: only give it to them.", name = name));
    });
    key.map(|key| format!("{address}/k/{key}"))
}

fn josm_page(app: &mut App, ui: &mut Ui, connecting: &mut ConnectDialog, address: &str) {
    step(ui, 1, tr!("In JOSM, open Preferences and tick Expert Mode, bottom left."));
    step(ui, 2, tr!("Under OSM Server, untick the default address and paste this one."));
    values(ui, "josm_address", &[(tr!("Address"), format!("{address}/api"))]);
    if let Some(nearer) = app.nearer_addresses() {
        ui.indent("josm_nearer", |ui| dialog::hint(ui, nearer));
    }
    step(ui, 3, tr!("Just below, choose OAuth 2.0 and authorize JOSM: a page opens in your browser, where you say who you are."));
    ui.indent("josm_port", |ui| dialog::hint(ui, tr!("OAuth needs rosm closed: both listen at the same port.")));
    step(ui, 4, tr!("Add the world's own tags under Tagging Presets, and its map under Imagery, as a TMS source."));
    // JOSM never logs in for these
    let readable = match app.chosen_reach() {
        _ if app.is_guest() => {
            ui.indent("josm_guest", |ui| dialog::hint(ui, tr!("JOSM does not log in for these two: ask the host for a personal address.")));
            return;
        }
        (Reach::Internet, false) => {
            ui.indent("josm_no_key", |ui| dialog::hint(ui, tr!("JOSM does not log in for these two: over the internet, they only work if the map can be seen without logging in, which the Server dialog allows.")));
            None
        }
        (reach, false) if reach.is_open() => {
            ui.indent("josm_key", |ui| dialog::hint(ui, tr!("JOSM does not log in for these two: they need a personal address.")));
            personal_address(app, ui, connecting, address)
        }
        _ => Some(address.to_string()),
    };
    if let Some(readable) = readable {
        values(ui, "josm_tiles", &[(tr!("Presets"), format!("{readable}/presets.xml")), (tr!("Tiles"), format!("{readable}/{{zoom}}/{{x}}/{{y}}.png"))]);
    }
    step(ui, 5, tr!("Click Test here, then download an area of this world in JOSM."));
}

fn other_page(app: &mut App, ui: &mut Ui, connecting: &mut ConnectDialog, address: &str) {
    let (reach, open_reading) = app.chosen_reach();
    let usual_style = app.world.as_ref().and_then(|world| world.here.as_ref()).map_or(String::new(), |here| here.tiles.styles().swap_remove(0).0);
    let of_map = |address: &str| {
        [
            (tr!("Tiles"), format!("{address}/{{z}}/{{x}}/{{y}}.png")),
            (tr!("MapLibre style"), format!("{address}/tiles/{usual_style}/style.json")),
            (tr!("Vector tiles"), format!("{address}/tiles.json")),
            (tr!("Shortbread tiles"), format!("{address}/tiles/shortbread.json")),
            (tr!("Presets"), format!("{address}/presets.xml")),
            (tr!("Browser"), format!("{address}/")),
        ]
    };
    let drawn_elsewhere = tr!("The style and the vector tiles are for programs that draw the map by themselves: with all the tags, or in the Shortbread schema.");
    ui.label(tr!("Editors log in with OAuth 2.0:"));
    let mut addresses = vec![(tr!("Editors"), format!("{address}/api"))];
    if !app.is_guest() && (!reach.is_open() || open_reading) {
        addresses.extend(of_map(address));
    }
    let shows_map = addresses.len() > 1;
    values(ui, "other_address", &addresses);
    if shows_map {
        dialog::hint(ui, drawn_elsewhere);
    }
    if app.is_guest() {
        dialog::hint(ui, tr!("For programs that cannot log in, ask the host for a personal address."));
        return;
    }
    if let Some(nearer) = app.nearer_addresses() {
        dialog::hint(ui, nearer);
    }
    if reach == Reach::Internet {
        if !open_reading {
            dialog::hint(ui, tr!("The map in a browser and the tiles only work there if they can be seen without logging in, which the Server dialog allows."));
        }
        return;
    }
    ui.label(tr!("For programs that cannot log in, a personal address:"));
    if let Some(personal) = personal_address(app, ui, connecting, address) {
        let mut addresses = vec![(tr!("Editors"), format!("{personal}/api"))];
        addresses.extend(of_map(&personal));
        values(ui, "personal_address", &addresses);
        if !shows_map {
            dialog::hint(ui, drawn_elsewhere);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Answers one request with each of these; gives what was asked.
    fn listener(answers: Vec<(&'static str, &'static str)>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = std::thread::spawn(move || {
            let answer = |(status, body): (&str, &str)| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                line.split(' ').nth(1).unwrap().to_string()
            };
            answers.into_iter().map(answer).collect()
        });
        (port, asked)
    }

    #[test]
    fn says_what_rosm_made_of_the_request() {
        const ROSM: (&str, &str) = ("200 OK", r#"{"protocolversion": {"major": 1, "minor": 13}, "application": "rosm 0.5.0"}"#);
        let (port, asked) = listener(vec![ROSM, ("200 OK", "OK\r\n")]);
        assert_eq!(call_rosm(port, "http://127.0.0.1:8080", "Bréval & co"), RosmAnswer::Asked);
        assert_eq!(asked.join().unwrap(), ["/version", "/landleft_connect?address=http%3A%2F%2F127.0.0.1%3A8080&name=Br%C3%A9val+%26+co"]);
        let (port, _) = listener(vec![ROSM, ("400 Bad Request", "unknown command /landleft_connect\r\n")]);
        assert_eq!(call_rosm(port, "http://127.0.0.1:8080", ""), RosmAnswer::Refused("unknown command /landleft_connect".into()));
        let (port, _) = listener(vec![("200 OK", r#"{"protocolversion": {"major": 1, "minor": 11}, "application": "JOSM RemoteControl"}"#)]);
        assert_eq!(call_rosm(port, "http://127.0.0.1:8080", ""), RosmAnswer::Other("JOSM RemoteControl".into()));
        // a port that was just free
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        assert_eq!(call_rosm(port, "http://127.0.0.1:8080", ""), RosmAnswer::Silent);
    }
}
