//! Edit in rosm, or in JOSM: both answer on this computer to JOSM's remote control.

use crate::action::Action;
use crate::app::App;
use crate::reading::Reading;
use crate::tool::Tool;
use crate::view::{lat_lon, Spot};
use egui::{Context, Key, Ui};
use i18n::tr;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;
use store::Kind;
use ui::dialog::{self, ButtonKind, DialogHeader};

/// Where editors listen.
const REMOTE_CONTROL: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 8111);
/// Square degrees one download may hold: `server::Limits`.
const LARGEST_AREA: f64 = 0.25;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Editor {
    #[default]
    Rosm,
    Josm,
}

impl Editor {
    const ALL: [Editor; 2] = [Editor::Rosm, Editor::Josm];

    pub fn name(self) -> &'static str {
        match self {
            Editor::Rosm => "rosm",
            Editor::Josm => "JOSM",
        }
    }
}

pub const TOOL: Tool = Tool {
    actions: &[Action::EditInRosm],
    run: |app, ctx, _| app.edit_in(ctx, app.tools.editor.preferred, app.tools.object_panel.selected),
    frame,
    preferences,
    restore: |app, storage| {
        let saved = storage.get_string("editor").unwrap_or_default();
        app.tools.editor.preferred = Editor::ALL.into_iter().find(|editor| editor.name() == saved).unwrap_or_default();
    },
    save: |app, storage| storage.set_string("editor", app.tools.editor.preferred.name().into()),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    /// The one the action opens.
    pub preferred: Editor,
    /// Asked for while the server is stopped.
    waiting: Option<(Editor, Option<(Kind, i64)>)>,
    asking: Reading<Result<Editor, String>>,
}

fn preferences(app: &mut App, ui: &mut Ui) {
    dialog::label(ui, tr!("Editor to open"));
    let mut chosen = app.tools.editor.preferred as usize;
    if dialog::segmented(ui, &mut chosen, &Editor::ALL.map(Editor::name)) {
        app.tools.editor.preferred = Editor::ALL[chosen];
    }
    ui.end_row();
}

impl App {
    /// Opens an object, or else what the window shows, in an editor running on this computer.
    pub fn edit_in(&mut self, ctx: &Context, editor: Editor, object: Option<(Kind, i64)>) {
        if self.server_address().is_none() {
            self.tools.editor.waiting = Some((editor, object));
            return;
        }
        let Some(view) = self.world.as_ref().and_then(|world| world.view) else { return };
        let details = self.tools.object_panel.details.as_ref().filter(|details| object == Some((details.wanted.kind, details.wanted.id)));
        let corners = details.and_then(|details| details.outline.corners()).unwrap_or([view.to_spot(view.rect.min), view.to_spot(view.rect.max)]);
        let Some(target) = target(corners, object) else {
            self.status = Some((tr!("Zoom in first: an editor cannot load so much at once").into(), true));
            return;
        };
        self.status = Some((tr!("Opening in {editor}…", editor = editor.name()), false));
        self.tools.editor.asking = Reading::start(ctx, move || ask(REMOTE_CONTROL, editor, &target).map(|()| editor)).left_alone();
    }
}

fn frame(app: &mut App, ctx: &Context) {
    match app.tools.editor.asking.finished() {
        Some(Ok(editor)) => app.status = Some((tr!("Opened in {editor}", editor = editor.name()), false)),
        Some(Err(e)) => app.status = Some((e, true)),
        None => {}
    }
    let Some((editor, object)) = app.tools.editor.waiting else { return };
    if app.world.is_none() {
        app.tools.editor.waiting = None;
    } else if app.server_address().is_some() {
        app.tools.editor.waiting = None;
        app.edit_in(ctx, editor, object);
    } else {
        let (clicked, x_clicked) = dialog::modal(ctx, "server_for_editor", 380.0, DialogHeader::new(tr!("The server is stopped")), |ui| {
            dialog::body(ui, |ui| ui.label(tr!("{editor} loads this world from its server.", editor = editor.name())));
            dialog::footer(ui, |ui| {
                let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked();
                if dialog::button(ui, tr!("Start the Server"), ButtonKind::Primary, app.unavailable(Action::ToggleServer).is_none()).clicked() {
                    app.pending.push(Action::ToggleServer);
                }
                cancelled
            })
        });
        if clicked || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            app.tools.editor.waiting = None;
        }
    }
}

/// What to ask for: a rectangle with some room around it, and what to select in it. None when it is too large to be loaded.
fn target(corners: [Spot; 2], object: Option<(Kind, i64)>) -> Option<String> {
    let ((top, left), (bottom, right)) = (lat_lon(corners[0]), lat_lon(corners[1]));
    // a point has no size, and an area without any is refused
    let margin = if object.is_some() { 0.0005 + 0.05 * (top - bottom).max(right - left) } else { 0.0 };
    let (left, right, top, bottom) = ((left - margin).max(-180.0), (right + margin).min(180.0), (top + margin).min(90.0), (bottom - margin).max(-90.0));
    let select = object.map(|(kind, id)| format!("&select={}{id}", kind.name())).unwrap_or_default();
    ((right - left) * (top - bottom) <= LARGEST_AREA).then(|| format!("/load_and_zoom?left={left:.7}&right={right:.7}&top={top:.7}&bottom={bottom:.7}{select}"))
}

fn ask(at: SocketAddr, editor: Editor, target: &str) -> Result<(), String> {
    let name = editor.name();
    let (_, version) = get(at, "/version").map_err(|_| tr!("{editor} does not answer: start it, and turn on its remote control in its preferences", editor = name))?;
    // both listen at the same place: the first one started has it
    if version.contains("rosm") != (editor == Editor::Rosm) {
        return Err(tr!("Another editor answers instead of {editor}: close it first", editor = name));
    }
    match get(at, target) {
        Ok((200, _)) => Ok(()),
        Ok((_, message)) => Err(tr!("{editor} refused: {message}", editor = name, message = message.trim())),
        Err(e) => Err(tr!("{editor} refused: {message}", editor = name, message = e)),
    }
}

/// The status and the text of an answer.
fn get(at: SocketAddr, target: &str) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&at, Duration::from_secs(2))?;
    // JOSM may ask its user first
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    write!(stream, "GET {target} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n")?;
    let mut answer = Vec::new();
    stream.take(64 * 1024).read_to_end(&mut answer)?;
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.split_whitespace().nth(1).and_then(|status| status.parse().ok()).ok_or(std::io::ErrorKind::InvalidData)?;
    Ok((status, answer.split_once("\r\n\r\n").map_or(String::new(), |(_, body)| body.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Answers each request in turn, and gives what was asked.
    fn editor_that_answers(answers: &'static [&'static str]) -> (SocketAddr, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = listener.local_addr().unwrap();
        let thread = std::thread::spawn(move || {
            let serve = |answer: &&str| {
                let (mut stream, _) = listener.accept().unwrap();
                let lines: Vec<String> = BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty()).collect();
                stream.write_all(answer.as_bytes()).unwrap();
                lines[0].clone()
            };
            answers.iter().map(serve).collect()
        });
        (at, thread)
    }

    #[test]
    fn asks_the_editor() {
        const ROSM: &str = "HTTP/1.1 200 OK\r\nContent-Length: 30\r\n\r\n{\"application\": \"rosm 0.9\"}";
        let corners = [crate::view::spot_of(43.41, 3.70), crate::view::spot_of(43.40, 3.72)];
        let target = target(corners, Some((Kind::Way, 12))).unwrap();
        assert!(target.starts_with("/load_and_zoom?left=3.698") && target.ends_with("&select=way12"), "{target}");
        let (at, editor) = editor_that_answers(&[ROSM, "HTTP/1.1 200 OK\r\n\r\nOK\r\n"]);
        assert_eq!(ask(at, Editor::Rosm, &target), Ok(()));
        assert_eq!(editor.join().unwrap(), ["GET /version HTTP/1.1".to_string(), format!("GET {target} HTTP/1.1")]);
        let (at, editor) = editor_that_answers(&[ROSM]);
        assert!(ask(at, Editor::Josm, &target).unwrap_err().contains("instead of JOSM"));
        editor.join().unwrap();
        let (at, editor) = editor_that_answers(&[ROSM, "HTTP/1.1 400 Bad Request\r\n\r\nbad bounding box\r\n"]);
        assert_eq!(ask(at, Editor::Rosm, &target).unwrap_err(), "rosm refused: bad bounding box");
        editor.join().unwrap();
        // nobody listens there any more
        assert!(ask(at, Editor::Rosm, &target).unwrap_err().contains("does not answer"));
    }

    #[test]
    fn only_what_can_be_loaded_is_asked_for() {
        assert_eq!(target([[0.0; 2], [1.0; 2]], None), None);
        let point = crate::view::spot_of(10.0, 20.0);
        assert!(target([point; 2], Some((Kind::Node, 1))).is_some());
    }
}
