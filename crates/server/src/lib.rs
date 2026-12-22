//! The HTTP server of a world: the part of OpenStreetMap's API 0.6 that editors use, and their login.
//!
//! - `Server::start` runs on threads of its own; nothing here is async for the caller.
//! - Each request is answered by one ordinary function (`respond`) on a thread that may block, with one `store::Snapshot`.
//! - What editors expect to the letter comes from openstreetmap-website and cgimap. Its texts stay in English: editors
//!   recognise some of them. Only the login page is translated.
//! - Keys, tokens and passwords never reach a log or `Server::visitors`.

mod access;
mod activity;
mod api;
mod document;
mod login;
mod oauth;
mod request;
mod time;

pub use access::Reach;
pub use activity::Visitor;
pub use login::{create_key, disconnect, set_password, take_back_key, PasswordError, MIN_PASSWORD};

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderValue, Response, StatusCode};
use axum::serve::ListenerExt;
use i18n::tr;
use request::{Answer, Call, Refusal};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use store::World;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub(crate) const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

/// Requests worked on at once; the others wait their turn. Bounds the memory that large downloads and passwords take.
const WORKERS: usize = 16;
/// Largest body of a request. Only login forms are read for now.
const MAX_BODY: usize = 64 * 1024;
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
    /// With `Reach::Network`: whoever reaches the server may read the world without logging in.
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
}

impl Shared {
    fn new(world: Arc<World>, options: Options) -> Shared {
        Shared { world, options, passwords: login::Passwords::new(), logins: oauth::Logins::new(), activity: activity::Activity::default() }
    }
}

/// A running server. Stops when dropped.
pub struct Server {
    port: u16,
    shared: Arc<Shared>,
    /// All three are taken by `stop`.
    ask_to_stop: Option<oneshot::Sender<()>>,
    serving: Option<JoinHandle<std::io::Result<()>>>,
    runtime: Option<Runtime>,
}

impl Server {
    pub fn start(world: Arc<World>, options: Options) -> Result<Server, StartError> {
        let listener = listen(options)?;
        let port = listener.local_addr().map_err(StartError::Io)?.port();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(WORKERS)
            .thread_name("server")
            .enable_all()
            .build()
            .map_err(StartError::Io)?;
        let shared = Arc::new(Shared::new(world, options));
        let service = axum::Router::new().fallback(serve).with_state(shared.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let (ask_to_stop, stopping) = oneshot::channel::<()>();
        let listener = {
            let _in_runtime = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(StartError::Io)?
        };
        // answers are written whole: waiting to fill a packet would only delay them
        let listener = listener.tap_io(|stream| {
            let _ = stream.set_nodelay(true);
        });
        let serving = runtime.spawn(async move {
            axum::serve(listener, service)
                .with_graceful_shutdown(async {
                    let _ = stopping.await;
                })
                .await
        });
        Ok(Server { port, shared, ask_to_stop: Some(ask_to_stop), serving: Some(serving), runtime: Some(runtime) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// For programs on this computer, without `/api`: "http://127.0.0.1:8080".
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// For the other computers; None when they cannot reach it, or when this one has no network.
    pub fn network_address(&self) -> Option<String> {
        if self.shared.options.reach != Reach::Network {
            return None;
        }
        // chooses the network card that leads outside; "connecting" UDP sends nothing
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
        Some(format!("http://{}:{}", socket.local_addr().ok()?.ip(), self.port))
    }

    /// Who used the server since it started, the latest first.
    pub fn visitors(&self) -> Vec<Visitor> {
        self.shared.activity.visitors()
    }

    /// Lets the requests in progress finish, for a few seconds at most. Not from async code: it waits.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        let Some(runtime) = self.runtime.take() else { return };
        if let Some(ask) = self.ask_to_stop.take() {
            let _ = ask.send(());
        }
        if let Some(serving) = self.serving.take() {
            let _ = runtime.block_on(async { tokio::time::timeout(STOP_TIME, serving).await });
        }
        runtime.shutdown_timeout(STOP_TIME);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shut_down();
    }
}

// shortcut: IPv4 only; add an IPv6 listener once someone's network has nothing else
fn listen(options: Options) -> Result<TcpListener, StartError> {
    let port = options.port;
    // Windows lets two programs share a port when one listens to all networks and the other to this computer only: each
    // would then get some of the requests
    let answers = |port| TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(100)).is_ok();
    if port != 0 && answers(port) {
        return Err(StartError::PortInUse(port));
    }
    let interface = match options.reach {
        Reach::ThisComputer => Ipv4Addr::LOCALHOST,
        Reach::Network => Ipv4Addr::UNSPECIFIED,
    };
    let listener = TcpListener::bind((interface, port)).map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => StartError::PortInUse(port),
        _ => StartError::Io(e),
    })?;
    listener.set_nonblocking(true).map_err(StartError::Io)?;
    Ok(listener)
}

async fn serve(State(shared): State<Arc<Shared>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response<Body> {
    let (head, body) = request.into_parts();
    let answer = match to_bytes(body, MAX_BODY).await {
        Ok(body) => tokio::task::spawn_blocking(move || respond(&shared, &Call::new(&head, body, peer.ip())))
            .await
            .unwrap_or_else(|_| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error").into()),
        Err(_) => Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large").into(),
    };
    answer.map(Body::from)
}

pub(crate) fn respond(shared: &Shared, call: &Call) -> Answer {
    let path: Vec<&str> = call.path.iter().map(String::as_str).collect();
    let answer = match path[..] {
        ["api", "authorize"] | ["oauth2", "authorize"] => oauth::authorize(shared, call),
        ["api", "token"] | ["oauth2", "token"] => oauth::token(shared, call),
        ["oauth2", "revoke"] => oauth::revoke(shared, call),
        [".well-known", "oauth-authorization-server"] => oauth::metadata(call),
        ["api", ref path @ ..] => Ok(api::respond(shared, call, path)),
        _ => Err(Refusal::not_found("There is nothing at this address")),
    };
    let mut answer = answer.unwrap_or_else(Answer::from);
    // a page of another site must not get the world by loading it as something else
    answer.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    answer
}
