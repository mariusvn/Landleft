//! The HTTP server of a world: the part of OpenStreetMap's API 0.6 that editors use, and their login.
//!
//! - `Server::start` runs on threads of its own; nothing here is async for the caller.
//! - Each request is answered by one ordinary function (`respond`) on a thread that may block, with one `store::Snapshot`.
//! - What editors expect to the letter comes from openstreetmap-website and cgimap. Its texts stay in English: editors
//!   recognise some of them. Only the login page is translated.
//! - `/presets.xml` tells editors the world's own tags.
//! - With `Extras::tiles`, it also shows the map: tiles, and a page for browsers. Those are waited for without a thread.
//! - With `Extras::guests`, other landleft join the world at `/session`, on the same port, see `joining`.
//! - Keys, tokens and passwords never reach a log or `Server::visitors`.

mod access;
mod activity;
mod api;
mod changesets;
mod document;
mod door;
mod guarded;
mod joining;
mod login;
mod oauth;
mod page;
mod parse;
mod presets;
mod request;
mod secure;
mod tiles;
mod upload;

pub use access::Reach;
pub use activity::{Deed, Logged, Visitor, MOST_REQUESTS};
pub use door::{Door, ShutBecause};
pub use changesets::{closed_at, MAX_CHANGES};
pub use secure::Certificate;
pub use upload::Uploaded;
pub use login::{add_user, check_name, create_key, disconnect, hash_new_password, is_key_of, needs_no_password, set_password, take_back_key, PasswordError, MIN_PASSWORD};

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Response, StatusCode};
use axum::serve::ListenerExt;
use door::Doorman;
use guarded::{Guarded, LONGEST_SILENCE, MOST_CONNECTIONS};
use http_body_util::BodyExt;
use hyper::upgrade::OnUpgrade;
use i18n::tr;
use map::TileLayers;
use request::{Answer, Call, Refusal, MAX_UPLOAD};
use secure::SecureListener;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use store::World;
use tiles::StyleFile;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

pub(crate) const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

/// Requests worked on at once; the others wait their turn. Bounds the memory that large downloads and passwords take.
const WORKERS: usize = 16;
/// Largest login form; uploads have their own limit, once their sender is known.
const MAX_FORM: usize = 64 * 1024;
/// What requests in progress are given to finish when the server stops.
const STOP_TIME: Duration = Duration::from_secs(3);

/// What one download may hold. A world may want more than openstreetmap.org, whose limits are the default.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Limits {
    /// Square degrees.
    pub area: f64,
    /// Nodes inside the area; those of its ways that lie outside come on top.
    pub nodes: usize,
}

impl Limits {
    /// Those a world asks for.
    pub fn of(settings: &store::Settings) -> Limits {
        let usual = Limits::default();
        Limits { area: settings.largest_area.unwrap_or(usual.area), nodes: settings.most_nodes.map_or(usual.nodes, |nodes| nodes as usize) }
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { area: 0.25, nodes: 50_000 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Options {
    /// 0: any free one, see `Server::port`.
    pub port: u16,
    pub reach: Reach,
    /// Once open to others: whoever reaches the server may read the world without logging in.
    pub open_reading: bool,
    pub limits: Limits,
}

impl Default for Options {
    fn default() -> Options {
        Options { port: 8080, reach: Reach::ThisComputer, open_reading: false, limits: Limits::default() }
    }
}

#[derive(Debug)]
pub enum StartError {
    /// Another program answers there.
    PortInUse(u16),
    Io(std::io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::PortInUse(port) => f.write_str(&tr!("port {port} is already used by another program", port = port)),
            StartError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StartError {}

/// Everything a request needs.
pub(crate) struct Shared {
    pub world: Arc<World>,
    pub options: Options,
    pub passwords: login::Passwords,
    pub logins: oauth::Logins,
    pub activity: activity::Activity,
    pub uploads: upload::Uploads,
    pub tiles: Option<Arc<map::Tiles>>,
    pub live: tiles::Live,
    pub on_upload: Option<Listener>,
    pub guests: Option<Arc<session::Guests>>,
    /// The connections of guests, which axum no longer knows of. None once the server stops: nobody comes in any more.
    pub joined: Mutex<Option<JoinSet<()>>>,
    pub is_secure: bool,
}

/// See `Extras::on_upload`.
type Listener = Box<dyn Fn(&Uploaded) + Send + Sync>;

/// What the program shares with its server.
#[derive(Default)]
pub struct Extras {
    /// The pictures of the same world. Without them, the server shows no map.
    pub tiles: Option<Arc<map::Tiles>>,
    /// Called after each upload, once `tiles` know of it, on the thread that answers the editor: it must not wait.
    pub on_upload: Option<Listener>,
    /// Those of the session of the same world. Without them, no other landleft can join it.
    pub guests: Option<Arc<session::Guests>>,
    /// With it, only HTTPS is spoken.
    pub certificate: Option<Certificate>,
    /// For tests: the rules of `Reach::Network`, but only this computer is heard, so that no firewall asks the user.
    pub is_kept_local: bool,
    /// For tests: the only router `Reach::Internet` asks. Without it, a server kept local asks none.
    pub router: Option<SocketAddr>,
}

impl Shared {
    fn new(world: Arc<World>, options: Options, extras: Extras) -> Shared {
        Shared {
            world,
            options,
            passwords: login::Passwords::new(),
            logins: oauth::Logins::new(),
            activity: Default::default(),
            uploads: Default::default(),
            tiles: extras.tiles,
            live: Default::default(),
            is_secure: extras.certificate.is_some(),
            on_upload: extras.on_upload,
            guests: extras.guests,
            joined: Mutex::new(Some(JoinSet::new())),
        }
    }

    pub fn scheme(&self) -> &'static str {
        if self.is_secure { "https" } else { "http" }
    }
}

/// A running server. Stops when dropped.
pub struct Server {
    port: u16,
    /// With `Reach::Internet`.
    doorman: Option<Doorman>,
    shared: Arc<Shared>,
    /// See `stop_for_now`.
    comes_back: bool,
    /// All three are taken by `stop`.
    ask_to_stop: Option<oneshot::Sender<()>>,
    serving: Option<JoinHandle<std::io::Result<()>>>,
    runtime: Option<Runtime>,
}

impl Server {
    /// Without a map.
    pub fn start(world: Arc<World>, options: Options) -> Result<Server, StartError> {
        Server::start_with(world, options, Extras::default())
    }

    pub fn start_with(world: Arc<World>, options: Options, extras: Extras) -> Result<Server, StartError> {
        let listener = listen(options, extras.is_kept_local)?;
        let port = listener.local_addr().map_err(StartError::Io)?.port();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(WORKERS)
            .thread_name("server")
            .enable_all()
            .build()
            .map_err(StartError::Io)?;
        let (certificate, router, is_kept_local) = (extras.certificate.clone(), extras.router, extras.is_kept_local);
        let shared = Arc::new(Shared::new(world, options, extras));
        if let Some(tiles) = &shared.tiles {
            let shared = Arc::downgrade(&shared);
            // until this server is gone: the tiles may outlive it
            tiles.on_change(move |change| shared.upgrade().inspect(|shared| shared.live.tell(change)).is_some());
        }
        runtime.spawn(tiles::keep_pages_alive(shared.clone()));
        if let Some(guests) = &shared.guests {
            runtime.spawn(joining::sweep(guests.clone()));
        }
        let service = axum::Router::new().fallback(serve).with_state(shared.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let (ask_to_stop, stopping) = oneshot::channel::<()>();
        let listener = {
            let _in_runtime = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(StartError::Io)?
        };
        let stop = async {
            let _ = stopping.await;
        };
        let serving = match certificate {
            // answers are written whole: waiting to fill a packet would only delay them
            None => {
                let listener = listener.tap_io(|stream| {
                    let _ = stream.set_nodelay(true);
                });
                // `tap_io` is what tells `service` who calls, for any listener but axum's own
                let listener = Guarded::new(listener, MOST_CONNECTIONS, LONGEST_SILENCE).tap_io(|_| ());
                runtime.spawn(async move { axum::serve(listener, service).with_graceful_shutdown(stop).await })
            }
            Some(certificate) => {
                let _in_runtime = runtime.enter();
                let listener = Guarded::new(SecureListener::new(listener, certificate)?, MOST_CONNECTIONS, LONGEST_SILENCE).tap_io(|_| ());
                runtime.spawn(async move { axum::serve(listener, service).with_graceful_shutdown(stop).await })
            }
        };
        let asks_router = options.reach == Reach::Internet && (!is_kept_local || router.is_some());
        let doorman = asks_router.then(|| Doorman::new(local_ip().map(|ip| SocketAddr::new(ip, port)), router));
        Ok(Server { port, doorman, shared, comes_back: false, ask_to_stop: Some(ask_to_stop), serving: Some(serving), runtime: Some(runtime) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// For programs on this computer, without `/api`: "http://127.0.0.1:8080".
    pub fn address(&self) -> String {
        format!("{}://127.0.0.1:{}", self.shared.scheme(), self.port)
    }

    /// For the other computers; None when they cannot reach it, or when this one has no network.
    pub fn network_address(&self) -> Option<String> {
        if !self.shared.options.reach.is_open() {
            return None;
        }
        Some(format!("{}://{}:{}", self.shared.scheme(), local_ip()?, self.port))
    }

    /// Whether the router lets the internet in; None when it was not asked to.
    pub fn door(&self) -> Option<Door> {
        self.doorman.as_ref().map(Doorman::door)
    }

    /// For anybody, anywhere; None while the router does not let them in.
    pub fn internet_address(&self) -> Option<String> {
        match self.door()? {
            Door::Open(address) => Some(format!("{}://{address}", self.shared.scheme())),
            _ => None,
        }
    }

    /// Who used the server since it started, the latest first.
    pub fn visitors(&self) -> Vec<Visitor> {
        self.shared.activity.visitors()
    }

    /// The last requests, the latest first.
    pub fn requests(&self) -> Vec<Logged> {
        self.shared.activity.requests()
    }

    /// Serves until Ctrl+C, or until the system asks this program to end, then stops.
    pub fn run_until_interrupted(self) -> std::io::Result<()> {
        match &self.runtime {
            Some(runtime) => runtime.block_on(asked_to_end()),
            None => Ok(()),
        }
    }

    /// Lets the requests in progress finish, for a few seconds at most, and tells the guests that it stops. Not from async code: it
    /// waits.
    pub fn stop(mut self) {
        self.shut_down();
    }

    /// The same, without a word to the guests: they come back by themselves to the next server that has the same `Extras::guests`.
    pub fn stop_for_now(mut self) {
        self.comes_back = true;
        self.shut_down();
    }

    fn shut_down(&mut self) {
        let Some(runtime) = self.runtime.take() else { return };
        self.doorman = None;
        if let Some(ask) = self.ask_to_stop.take() {
            let _ = ask.send(());
        }
        // they would last as long as their page is open
        self.shared.live.close();
        let mut joined = self.shared.joined.lock().unwrap_or_else(PoisonError::into_inner).take();
        if self.comes_back {
            // cuts them
            joined = None;
        } else if let Some(guests) = &self.shared.guests {
            guests.close(session::line::Reason::Stopping);
        }
        let serving = self.serving.take();
        let end = async {
            if let Some(serving) = serving {
                let _ = serving.await;
            }
            if let Some(mut joined) = joined {
                while joined.join_next().await.is_some() {}
            }
        };
        let _ = runtime.block_on(async { tokio::time::timeout(STOP_TIME, end).await });
        runtime.shutdown_timeout(STOP_TIME);
        if let Some(guests) = self.shared.guests.as_ref().filter(|_| !self.comes_back) {
            // what the last ones asked for is on its way to the world file
            guests.wait_for_ends(STOP_TIME);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shut_down();
    }
}

async fn asked_to_end() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // `kill`, systemd and Docker
        let mut ended = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            interrupted = tokio::signal::ctrl_c() => interrupted,
            _ = ended.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

/// Of the network card that leads outside.
fn local_ip() -> Option<IpAddr> {
    // "connecting" UDP sends nothing
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// The first free port after the one of `options`, for whoever finds that one used.
pub fn next_free_port(options: Options) -> Option<u16> {
    (options.port.saturating_add(1)..=u16::MAX).take(100).find(|&port| listen(Options { port, ..options }, false).is_ok())
}

// shortcut: IPv4 only; add an IPv6 listener once someone's network has nothing else
fn listen(options: Options, is_kept_local: bool) -> Result<TcpListener, StartError> {
    let port = options.port;
    // Windows lets two programs share a port when one listens to all networks and the other to this computer only: each
    // would then get some of the requests
    let answers = |port| TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(100)).is_ok();
    if port != 0 && answers(port) {
        return Err(StartError::PortInUse(port));
    }
    let interface = match options.reach {
        reach if reach.is_open() && !is_kept_local => Ipv4Addr::UNSPECIFIED,
        _ => Ipv4Addr::LOCALHOST,
    };
    let listener = TcpListener::bind((interface, port)).map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => StartError::PortInUse(port),
        _ => StartError::Io(e),
    })?;
    listener.set_nonblocking(true).map_err(StartError::Io)?;
    Ok(listener)
}

/// Runs what reads or writes the world file, where it may wait.
async fn work<T: Send + 'static>(task: impl FnOnce() -> T + Send + 'static) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(task).await.map_err(|_| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error"))
}

async fn serve(State(shared): State<Arc<Shared>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response<Body> {
    let (mut head, body) = request.into_parts();
    let upgrade = head.extensions.remove::<OnUpgrade>();
    let call = Call::new(&head, peer.ip());
    let received = activity::Received::new(&call);
    let mut answer = answer(shared.clone(), call, body, upgrade).await;
    shared.activity.log(received, answer.status().as_u16());
    let headers = answer.headers_mut();
    // a page of another site must not get the world by loading it as something else
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if let Ok(id) = HeaderValue::from_str(shared.world.id()) {
        headers.insert(WORLD, id);
    }
    answer
}

/// The answer, but for what all of them say.
async fn answer(shared: Arc<Shared>, call: Call, body: Body, upgrade: Option<OnUpgrade>) -> Response<Body> {
    // before who asks: they may be unknown here for this very reason
    if call.header(WORLD).is_some_and(|expected| expected != shared.world.id()) {
        discard(body).await;
        let refusal = Refusal::new(StatusCode::MISDIRECTED_REQUEST, "Another world is served at this address now");
        return api::open_to_sites(refusal.into()).map(Body::from);
    }
    match receive(&shared, call, body).await {
        Ok(call) => match tiles::address(&call.path) {
            Some(address) => tiles::tile(shared, call, address).await,
            None if call.path == ["live"] => tiles::live(shared, call).await,
            None if call.path == ["session"] => joining::join(shared, call, upgrade).await,
            None => work(move || respond(&shared, &call)).await.unwrap_or_else(Answer::from).map(Body::from),
        },
        Err(refusal) => api::open_to_sites(refusal.into()).map(Body::from),
    }
}

/// Adds its body to a request. A long one is only kept for someone who may upload.
async fn receive(shared: &Arc<Shared>, mut call: Call, body: Body) -> Result<Call, Refusal> {
    let mut limit = MAX_FORM;
    if call.is_upload() {
        let shared = shared.clone();
        let (known_call, writer) = work(move || {
            let writer = api::writer(&shared, &call);
            (call, writer)
        })
        .await?;
        if let Err(refusal) = writer {
            // read to its end all the same: an answer before that can be lost, and the editor would not know why
            discard(body).await;
            return Err(refusal);
        }
        (call, limit) = (known_call, MAX_UPLOAD);
    }
    call.body = to_bytes(body, limit).await.map_err(|_| Refusal::too_large(limit))?;
    Ok(call)
}

async fn discard(mut body: Body) {
    let mut left = MAX_UPLOAD;
    while let Some(Ok(frame)) = body.frame().await {
        let Some(rest) = left.checked_sub(frame.data_ref().map_or(0, |data| data.len())) else { return };
        left = rest;
    }
}

/// The world that answers (`World::id`): the same address may serve another one tomorrow. An editor that sends it back is
/// refused if it speaks to another world than it believes, so that no edit lands in the wrong one.
const WORLD: HeaderName = HeaderName::from_static(session::WORLD);

pub(crate) fn respond(shared: &Shared, call: &Call) -> Answer {
    let path: Vec<&str> = call.path.iter().map(String::as_str).collect();
    let is_json = call.format == request::Format::Json;
    let answered = match path[..] {
        ["api", "authorize"] | ["oauth2", "authorize"] => oauth::authorize(shared, call),
        ["api", "token"] | ["oauth2", "token"] => oauth::token(shared, call),
        ["oauth2", "salt"] => oauth::salt(shared, call),
        ["oauth2", "revoke"] => oauth::revoke(shared, call),
        [".well-known", "oauth-authorization-server"] => oauth::metadata(shared, call),
        [""] => page::page(shared, call),
        ["tiles"] if call.is_reading() && is_json => tiles::description(shared, call, TileLayers::Subjects).map(api::open_to_sites),
        ["tiles", "shortbread"] if call.is_reading() && is_json => tiles::description(shared, call, TileLayers::Shortbread).map(api::open_to_sites),
        ["tiles", style, "style"] if is_json => tiles::style_file(shared, call, style, StyleFile::Style).map(api::open_to_sites),
        ["tiles", style, "sprite"] if is_json => tiles::style_file(shared, call, style, StyleFile::SpriteIndex(1)).map(api::open_to_sites),
        ["tiles", style, "sprite@2x"] if is_json => tiles::style_file(shared, call, style, StyleFile::SpriteIndex(2)).map(api::open_to_sites),
        ["tiles", style, "sprite.png"] => tiles::style_file(shared, call, style, StyleFile::Sprite(1)).map(api::open_to_sites),
        ["tiles", style, "sprite@2x.png"] => tiles::style_file(shared, call, style, StyleFile::Sprite(2)).map(api::open_to_sites),
        ["tiles", .., file] if file.ends_with(".mvt") => tiles::vector_tile(shared, call).map(api::open_to_sites),
        ["presets"] if call.is_reading() => presets::presets(shared, call).map(api::open_to_sites),
        // without its last "/", the page would look for its tiles beside the key
        ["k", _] if call.is_reading() => Ok(page::add_slash(call)),
        ["api", ref path @ ..] => Ok(api::respond(shared, call, path)),
        _ => Err(Refusal::not_found("There is nothing at this address")),
    };
    answered.unwrap_or_else(Answer::from)
}
