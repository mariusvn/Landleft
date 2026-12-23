//! Join a World…: the address of a host, the login in the browser the first time, then the same window as anybody.

use crate::action::Action;
use crate::app::App;
use crate::claim::{self, Invitation};
use crate::connection::{over_words, Words};
use crate::logins::{place_of, KeptLogin, Logins};
use crate::open_world::OpenWorld;
use crate::reading::Reading;
use crate::serving::Leaving;
use crate::tool::Tool;
use egui::{Context, Key, Ui};
use i18n::tr;
use session::{About, AboutWorld, Address, Asked, Connection, Login, LoginFailure, Over, ReadContent, ReadStyles, Refused, Remote, Styles, WorldContent};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use ui::dialog::{self, ButtonKind, DialogHeader};
use ui::icons::icon;

const RELEASES: &str = "https://github.com/mariusvn/Landleft/releases";
/// For all that must be known of a world before it shows: counting a large one takes a few seconds.
const PATIENCE: Duration = Duration::from_secs(60);
/// A world that is joined again is often there before a dialog could be read.
const QUIET: Duration = Duration::from_millis(400);

pub const TOOL: Tool = Tool {
    actions: &[Action::JoinWorld],
    run: |app, _, _| app.tools.join.dialog = Some(Dialog { needs_focus: true, ..Default::default() }),
    unavailable: |app, _| app.is_opening().then(|| tr!("Another world is being opened")),
    frame: |app, ctx| app.join_frame(ctx),
    is_busy: |app| app.tools.join.is_joining(),
    restore: |app, _| app.tools.join.logins = Logins::load(),
    ..Tool::NONE
};

#[derive(Default)]
pub struct State {
    dialog: Option<Dialog>,
    pub logins: Logins,
}

impl State {
    pub fn is_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn is_joining(&self) -> bool {
        self.dialog.as_ref().is_some_and(|dialog| dialog.joining.is_some())
    }
}

#[derive(Default)]
struct Dialog {
    address: String,
    /// The field is still to be given the keyboard.
    needs_focus: bool,
    joining: Option<Joining>,
    error: Option<Words>,
}

struct Joining {
    address: Address,
    attempt: Attempt<Result<(OpenWorld, String), NotJoined>>,
    /// The dialog only shows after `QUIET`. None: it was already there.
    quiet_since: Option<Instant>,
}

// ---------------- on a thread ----------------

/// What the window and the thread that logs in tell each other.
pub struct Asking {
    is_cancelled: AtomicBool,
    /// To be opened in the browser.
    page: Mutex<Option<String>>,
    /// The world that was wanted is not the one that is open there.
    is_other_world: AtomicBool,
    ctx: Context,
}

impl Asking {
    fn new(ctx: &Context) -> Asking {
        Asking { is_cancelled: AtomicBool::new(false), page: Mutex::default(), is_other_world: AtomicBool::new(false), ctx: ctx.clone() }
    }
}

/// Something that may ask the person to log in. Dropped, it is given up.
pub struct Attempt<T> {
    asking: Arc<Asking>,
    result: Reading<T>,
    is_page_open: bool,
}

impl<T: Send + 'static> Attempt<T> {
    pub fn start(ctx: &Context, run: impl FnOnce(&Asking) -> T + Send + 'static) -> Attempt<T> {
        let asking = Arc::new(Asking::new(ctx));
        let result = Reading::start(ctx, {
            let asking = asking.clone();
            move || run(&asking)
        });
        Attempt { asking, result: result.left_alone(), is_page_open: false }
    }

    /// At each frame. Its result, once.
    pub fn follow(&mut self, ctx: &Context) -> Option<T> {
        if !self.is_page_open && let Some(page) = self.page() {
            self.is_page_open = true;
            ctx.open_url(egui::OpenUrl::new_tab(page));
        }
        self.result.finished()
    }

    /// Without a result nor this, there was a panic, which has already been written to the log.
    pub fn is_running(&self) -> bool {
        self.result.is_running()
    }

    /// Of the login, while the person is waited for.
    pub fn page(&self) -> Option<String> {
        self.asking.page.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn is_other_world(&self) -> bool {
        self.asking.is_other_world.load(Ordering::Relaxed)
    }
}

impl<T> Drop for Attempt<T> {
    fn drop(&mut self) {
        self.asking.is_cancelled.store(true, Ordering::Relaxed);
    }
}

enum NotJoined {
    Cancelled,
    Over(Over),
    Login(LoginFailure),
    Failed(String),
}

/// Waits for the person, in their browser. Gives a token.
pub fn log_in(address: &Address, asking: &Asking) -> Result<String, LoginFailure> {
    let login = Login::new(address.clone())?;
    *asking.page.lock().unwrap_or_else(PoisonError::into_inner) = Some(login.page());
    asking.ctx.request_repaint();
    login.token(&asking.is_cancelled)
}

/// The world, and the token that let this window in. `known`: the worlds that were there and the tokens that worked, the wanted one first.
fn enter(address: &Address, known: Vec<(String, String)>, asking: &Asking, mut may_log_in: bool) -> Result<(OpenWorld, String), NotJoined> {
    let mut known = known.into_iter();
    let (mut world, mut token) = known.next().map_or((None, String::new()), |(world, token)| (Some(world), token));
    loop {
        let ctx = asking.ctx.clone();
        let remote = Remote::join(address.clone(), world.take(), token.clone(), move || ctx.request_repaint());
        match read_world(&remote, asking) {
            Ok((about, styles, content)) => return Ok((OpenWorld::joined(remote, address.clone(), about, styles, content, &asking.ctx), token)),
            Err(NotJoined::Over(Over::Refused(why @ (Refused::NotLoggedIn | Refused::OtherWorld)))) => {
                if why == Refused::OtherWorld {
                    asking.is_other_world.store(true, Ordering::Relaxed);
                    if let Some(other) = known.next() {
                        (world, token) = (Some(other.0), other.1);
                        continue;
                    }
                }
                if !std::mem::take(&mut may_log_in) {
                    return Err(NotJoined::Over(Over::Refused(why)));
                }
                token = log_in(address, asking).map_err(|e| if e == LoginFailure::Cancelled { NotJoined::Cancelled } else { NotJoined::Login(e) })?;
            }
            Err(e) => return Err(e),
        }
    }
}

/// All that its window shows at once.
fn read_world(remote: &Remote, asking: &Asking) -> Result<(About, Styles, WorldContent), NotJoined> {
    let (about, styles, content) = (remote.ask(AboutWorld), remote.ask(ReadStyles), remote.ask(ReadContent { known: 0 }));
    let start = Instant::now();
    Ok((wait(remote, asking, start, about)?, wait(remote, asking, start, styles)?, wait(remote, asking, start, content)?))
}

fn wait<T>(remote: &Remote, asking: &Asking, start: Instant, mut asked: Asked<T>) -> Result<T, NotJoined> {
    loop {
        if asking.is_cancelled.load(Ordering::Relaxed) {
            return Err(NotJoined::Cancelled);
        }
        let answer = asked.finished();
        // after the answer, which is a refusal once there is no connection any more
        if let Connection::Over(over) = remote.connection() {
            return Err(NotJoined::Over(over));
        }
        match answer {
            Some(Ok(answer)) => return Ok(answer),
            Some(Err(refusal)) => return Err(NotJoined::Failed(refusal.to_string())),
            None if start.elapsed() > PATIENCE => return Err(NotJoined::Over(Over::Unreachable(io::ErrorKind::TimedOut))),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// The world of this file, when another landleft of this computer has it. None: it is free.
pub fn join_neighbour(path: &Path, ctx: &Context) -> Result<Option<OpenWorld>, String> {
    if !claim::is_open_elsewhere(path) {
        return Ok(None);
    }
    let unreachable = || tr!("This world is already open in another landleft on this computer. Start its server there to open it here too.").to_string();
    let Invitation { address, world, token } = claim::invitation(path).ok_or_else(unreachable)?;
    let address = Address::parse(&address).ok_or_else(unreachable)?;
    match enter(&address, vec![(world, token)], &Asking::new(ctx), false) {
        Ok((world, _)) => Ok(Some(world)),
        Err(NotJoined::Over(over @ Over::Refused(Refused::OtherVersion(_)))) => Err(over_words(&over, None, "").text),
        Err(NotJoined::Over(over @ Over::Refused(Refused::TooManyWindows))) => Err(over_words(&over, None, "").title),
        Err(_) => Err(unreachable()),
    }
}

// ---------------- in the window ----------------

/// Of a recent world that is not a file here.
pub fn address_of(path: &Path) -> Option<&str> {
    path.to_str().filter(|text| text.starts_with("http://") || text.starts_with("https://"))
}

impl App {
    /// From the dialog, the recent worlds or the command line.
    pub fn join(&mut self, ctx: &Context, text: &str) {
        if let Some(reason) = self.unavailable(Action::JoinWorld) {
            self.status = Some((reason.into(), false));
            return;
        }
        let address = Address::parse(text);
        let is_mine = address.as_ref().is_some_and(|address| self.is_mine(address));
        let is_quiet = self.tools.join.dialog.is_none();
        let dialog = self.tools.join.dialog.get_or_insert_default();
        (dialog.address, dialog.error) = (text.split('#').next().unwrap_or_default().trim().into(), None);
        if address.is_none() {
            dialog.error = Some(Words::new(tr!("This is not an address"), tr!("The host gives one like this: {example}", example = "http://192.168.1.7:8080")));
            return;
        }
        if is_mine {
            dialog.error = Some(Words::new(tr!("This world is already open"), tr!("This is the address to give to the others, to join the world of this window.")));
            return;
        }
        if self.may_leave(Leaving::Join(text.into())).is_ok() {
            self.look_for_world(ctx, text, is_quiet);
        }
    }

    /// Once nothing keeps this window from leaving its world. That one only closes, and its server with it, when the other one is there.
    pub fn look_for_world(&mut self, ctx: &Context, text: &str, is_quiet: bool) {
        let Some(address) = Address::parse(text) else { return };
        let place = text.split_once('#').map_or(address.to_string(), |(_, world)| place_of(&address.to_string(), world.trim()));
        let known = self.tools.join.logins.known(&place);
        let attempt = Attempt::start(ctx, {
            let address = address.clone();
            move |asking| enter(&address, known, asking, true)
        });
        self.tools.join.dialog.get_or_insert_default().joining = Some(Joining { address, attempt, quiet_since: is_quiet.then(Instant::now) });
    }

    fn is_mine(&self, address: &Address) -> bool {
        let Some((server, _)) = &self.tools.serving.server else { return false };
        [Some(server.address()), server.network_address(), server.internet_address()].into_iter().flatten().any(|own| Address::parse(&own).as_ref() == Some(address))
    }

    fn join_frame(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.tools.join.dialog.take() else { return };
        if let Some(joining) = &mut dialog.joining {
            match joining.attempt.follow(ctx) {
                Some(Ok((world, token))) => {
                    let address = joining.address.to_string();
                    let message = joining.attempt.is_other_world().then(|| tr!("Another world is open there now").to_string());
                    let place = place_of(&address, &world.id);
                    let host = world.afar.as_ref().map(|afar| afar.host.clone()).unwrap_or_default();
                    self.tools.join.logins.keep(KeptLogin { address, world: world.id.clone(), token, name: world.name.clone(), host });
                    return self.show_world(ctx, world, &PathBuf::from(place), message);
                }
                Some(Err(why)) => (dialog.error, dialog.joining) = (why.words(), None),
                None if !joining.attempt.is_running() => (dialog.error, dialog.joining) = (NotJoined::Failed(tr!("an unexpected error").into()).words(), None),
                None => {
                    if joining.attempt.page().is_none() && joining.quiet_since.is_some_and(|since| since.elapsed() < QUIET) {
                        ctx.request_repaint_after(QUIET / 4);
                        self.tools.join.dialog = Some(dialog);
                        return;
                    }
                }
            }
        }
        let header = DialogHeader::new(tr!("Join a World")).icon(icon!("plugin"), dialog::ICON_BLUE);
        let (answer, x_clicked) = dialog::modal(ctx, "join", 540.0, header, |ui| dialog.draw(ui));
        if answer == Some(false) || x_clicked || ctx.input(|input| input.key_pressed(Key::Escape)) {
            return;
        }
        let is_ready = dialog.joining.is_none() && !dialog.address.trim().is_empty() && self.tools.serving.leaving.is_none();
        let is_asked = answer == Some(true) || is_ready && ctx.input(|input| input.key_pressed(Key::Enter));
        let address = dialog.address.clone();
        self.tools.join.dialog = Some(dialog);
        if is_asked {
            self.join(ctx, &address);
        }
    }
}

impl NotJoined {
    /// None: whoever gave up knows why.
    fn words(self) -> Option<Words> {
        Some(match self {
            NotJoined::Cancelled => return None,
            NotJoined::Over(over) => over_words(&over, None, ""),
            NotJoined::Login(e) => Words::new(tr!("You are not logged in"), e.to_string()),
            NotJoined::Failed(e) => Words::new(tr!("This world cannot be opened"), e),
        })
    }
}

impl Dialog {
    /// Whether to join, or to give up.
    fn draw(&mut self, ui: &mut Ui) -> Option<bool> {
        let is_free = self.joining.is_none();
        dialog::body(ui, |ui| {
            egui::Grid::new("join").num_columns(2).min_col_width(70.0).spacing([10.0, 8.0]).show(ui, |ui| {
                dialog::label(ui, tr!("Address"));
                let field = ui.add_enabled(is_free, egui::TextEdit::singleline(&mut self.address).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                if std::mem::take(&mut self.needs_focus) {
                    field.request_focus();
                }
                ui.end_row();
            });
            ui.add_space(4.0);
            match (self.joining.as_ref().map(|joining| joining.attempt.page()), &self.error) {
                (Some(Some(page)), _) => {
                    if self.joining.as_ref().is_some_and(|joining| joining.attempt.is_other_world()) {
                        ui.label(tr!("Another world is open there now"));
                    }
                    waiting_for_browser(ui, page);
                }
                (Some(None), _) => drop(dialog::hint(ui, tr!("Looking for the world…"))),
                (None, Some(error)) => drop(dialog::alert(ui, true, &error.title, |ui| ui.add(egui::Label::new(&error.text).wrap()))),
                (None, None) => drop(dialog::hint(ui, tr!("Your browser opens so that you can log in, with the name and password the host gave you. This is asked once."))),
            }
        });
        dialog::footer(ui, |ui| {
            let cancelled = dialog::button(ui, tr!("Cancel"), ButtonKind::Plain, true).clicked().then_some(false);
            let joined = dialog::button(ui, tr!("Join"), ButtonKind::Primary, is_free && !self.address.trim().is_empty()).clicked().then_some(true);
            if self.error.as_ref().is_some_and(|error| error.is_outdated) {
                release_notes(ui);
            }
            cancelled.or(joined)
        })
    }
}

/// At the left of a footer: where a newer landleft is.
pub fn release_notes(ui: &mut Ui) {
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        if dialog::button(ui, tr!("Release Notes"), ButtonKind::Plain, true).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES));
        }
    });
}

pub fn waiting_for_browser(ui: &mut Ui, page: String) {
    dialog::hint(ui, tr!("Log in in your browser, then come back here."));
    if ui.link(tr!("Open the page again")).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(page));
    }
}
