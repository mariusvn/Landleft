//! Our own packets on the port of HTTP, through what guards the server: `cargo run --release --bin upgrade`.
//! Everything stays on 127.0.0.1. The slow line of the last part is made here too.

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, Response, StatusCode, Version};
use axum::serve::{Listener, ListenerExt};
use guarded::{Guarded, LONGEST_SILENCE, MOST_CONNECTIONS};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use secure::{Certificate, SecureListener};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{mpsc, oneshot, watch, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, sleep_until, timeout, Instant};
use tokio_rustls::TlsConnector;

#[path = "../../../crates/server/src/guarded.rs"]
mod guarded;
#[path = "../../../crates/server/src/secure.rs"]
mod secure;

/// What `secure.rs` expects of its crate.
#[derive(Debug)]
#[allow(dead_code)]
pub enum StartError {
    Io(io::Error),
}

const PROTOCOL: &str = "landleft/0.1.0";
const TOKEN: &str = "Bearer secret";
/// As in crates/server/src/lib.rs.
const STOP_TIME: Duration = Duration::from_secs(3);
/// For the other side to close a connection that has been told goodbye.
const PARTING: Duration = Duration::from_secs(1);
/// What finding a token in the world file could take.
const CHECKING: Duration = Duration::from_millis(50);

fn main() {
    let folder = std::env::temp_dir().join(format!("landleft-upgrade-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let keys = Keys::new(&folder);
    let _ = std::fs::remove_dir_all(&folder);
    let outside = Builder::new_multi_thread().worker_threads(2).thread_name("guest").enable_all().build().unwrap();
    for keys in [None, Some(&keys)] {
        println!("{}", if keys.is_some() { "HTTPS" } else { "HTTP" });
        let host = Host::start(keys, MOST_CONNECTIONS, LONGEST_SILENCE);
        outside.block_on(both_ways(host.port, keys));
        outside.block_on(early_bytes(host.port, keys));
        outside.block_on(refusals(host.port, keys));
        host.stop(None);
        places(&outside, keys);
        silence(&outside, keys);
        stopping(&outside, keys);
    }
    let host = Host::start(None, MOST_CONNECTIONS, LONGEST_SILENCE);
    outside.block_on(small_beside_large(host.port));
    host.stop(None);
    println!("all of it holds");
}

// ---------------- packets ----------------

type Packet = (u8, Vec<u8>);

/// Given back as it is.
const ECHO: u8 = 0;
/// Its first four bytes number it: the host closes when one is missing.
const NOTE: u8 = 1;
/// How many notes were received.
const COUNT: u8 = 2;
/// Bytes in all, bytes of a piece, pieces that may be on their way (0: any number).
const PLEASE_SEND: u8 = 3;
const PIECE: u8 = 4;
const TAKEN: u8 = 5;
/// Why the host closes.
const GOODBYE: u8 = 6;

const LARGEST: u32 = 8_000_000;

async fn write_packet(writing: &mut (impl AsyncWrite + Unpin), kind: u8, content: &[u8]) -> io::Result<()> {
    writing.write_u32_le(content.len() as u32).await?;
    // apart on purpose: without TCP_NODELAY on both sides, each of these would wait for the one before to be acknowledged
    writing.write_u8(kind).await?;
    writing.write_all(content).await?;
    // HTTPS keeps what the socket could not take
    writing.flush().await
}

async fn read_packet(reading: &mut (impl AsyncRead + Unpin)) -> io::Result<Packet> {
    let length = reading.read_u32_le().await?;
    if length > LARGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let kind = reading.read_u8().await?;
    let mut content = vec![0; length as usize];
    reading.read_exact(&mut content).await?;
    Ok((kind, content))
}

fn number(content: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(content.get(at..at + 4)?.try_into().ok()?))
}

fn please_send(total: usize, piece: usize, window: usize) -> Packet {
    (PLEASE_SEND, [total, piece, window].iter().flat_map(|&number| (number as u32).to_le_bytes()).collect())
}

// ---------------- the host ----------------

struct Shared {
    /// None once the host stops.
    guests: Mutex<Option<JoinSet<()>>>,
    closing: watch::Sender<&'static str>,
}

struct Host {
    port: u16,
    shared: Arc<Shared>,
    ask_to_stop: oneshot::Sender<()>,
    serving: JoinHandle<io::Result<()>>,
    runtime: Runtime,
}

/// Seen as coming from another computer, for whom places are counted.
struct FromAfar<L>(L);

impl<L: Listener<Addr = SocketAddr>> Listener for FromAfar<L> {
    type Io = L::Io;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (L::Io, SocketAddr) {
        let (stream, peer) = self.0.accept().await;
        (stream, SocketAddr::from(([192, 168, 1, 7], peer.port())))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

impl Host {
    /// The same layers as `Server::start_with`.
    fn start(keys: Option<&Keys>, places: usize, longest_silence: Duration) -> Host {
        let runtime = Builder::new_multi_thread().worker_threads(2).thread_name("server").enable_all().build().unwrap();
        let shared = Arc::new(Shared { guests: Mutex::new(Some(JoinSet::new())), closing: watch::Sender::new("") });
        let service = axum::Router::new().fallback(serve).with_state(shared.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let listener = runtime.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ask_to_stop, stopping) = oneshot::channel::<()>();
        let stop = async {
            let _ = stopping.await;
        };
        let serving = {
            let _in_runtime = runtime.enter();
            match keys {
                None => {
                    let listener = listener.tap_io(|stream| {
                        let _ = stream.set_nodelay(true);
                    });
                    let listener = Guarded::new(FromAfar(listener), places, longest_silence).tap_io(|_| ());
                    runtime.spawn(async move { axum::serve(listener, service).with_graceful_shutdown(stop).await })
                }
                Some(keys) => {
                    let listener = SecureListener::new(listener, keys.certificate.clone()).unwrap();
                    let listener = Guarded::new(FromAfar(listener), places, longest_silence).tap_io(|_| ());
                    runtime.spawn(async move { axum::serve(listener, service).with_graceful_shutdown(stop).await })
                }
            }
        };
        Host { port, shared, ask_to_stop, serving, runtime }
    }

    /// As `Server::shut_down`. With a reason, guests are told it, and given what is left of `STOP_TIME` to leave.
    fn stop(self, reason: Option<&'static str>) -> Stopped {
        let Host { shared, ask_to_stop, serving, runtime, .. } = self;
        let start = Instant::now();
        let mut guests = shared.guests.lock().unwrap().take().unwrap();
        while guests.try_join_next().is_some() {}
        let _ = ask_to_stop.send(());
        let (mut axum_ended, still_there) = (None, guests.len());
        let _ = runtime.block_on(async {
            timeout(STOP_TIME, async {
                let _ = serving.await;
                axum_ended = Some(start.elapsed());
                if let Some(reason) = reason {
                    shared.closing.send_replace(reason);
                    while guests.join_next().await.is_some() {}
                }
            })
            .await
        });
        runtime.shutdown_timeout(STOP_TIME);
        Stopped { axum_ended: axum_ended.expect("axum waits for the connections it gave away"), all_ended: start.elapsed(), still_there }
    }
}

struct Stopped {
    axum_ended: Duration,
    all_ended: Duration,
    /// Guests, when it was asked to stop.
    still_there: usize,
}

fn text(status: StatusCode, sentence: impl Into<String>) -> Response<Body> {
    let mut answer = Response::new(Body::from(sentence.into()));
    *answer.status_mut() = status;
    answer
}

async fn serve(State(shared): State<Arc<Shared>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response<Body> {
    assert_eq!(peer.ip().to_string(), "192.168.1.7");
    let (head, _) = request.into_parts();
    if head.uri.path() != "/session" {
        return text(StatusCode::OK, "An ordinary answer");
    }
    let asked = |name: HeaderName| head.headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
    // before the token: it costs nothing, and a guest of another version may send another kind of token
    if asked(header::UPGRADE) != PROTOCOL || head.version != Version::HTTP_11 {
        let mut answer = text(StatusCode::UPGRADE_REQUIRED, format!("This world speaks {PROTOCOL}, not \"{}\": update landleft", asked(header::UPGRADE)));
        answer.headers_mut().insert(header::UPGRADE, PROTOCOL.parse().unwrap());
        return answer;
    }
    sleep(CHECKING).await;
    if asked(header::AUTHORIZATION) != TOKEN {
        return text(StatusCode::UNAUTHORIZED, "Couldn't authenticate you");
    }
    let upgrade = hyper::upgrade::on(axum::http::Request::from_parts(head, ()));
    {
        let mut guests = shared.guests.lock().unwrap();
        let Some(guests) = guests.as_mut() else { return text(StatusCode::SERVICE_UNAVAILABLE, "The server is stopping") };
        while guests.try_join_next().is_some() {}
        let closing = shared.closing.subscribe();
        guests.spawn(async move {
            // an error: the guest left before its answer
            if let Ok(connection) = upgrade.await {
                keep(TokioIo::new(connection), closing).await;
            }
        });
    }
    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    answer.headers_mut().insert(header::CONNECTION, "upgrade".parse().unwrap());
    answer.headers_mut().insert(header::UPGRADE, PROTOCOL.parse().unwrap());
    answer
}

/// One task for both directions: `Watched` only wakes the last one that waited.
async fn keep(connection: TokioIo<Upgraded>, mut closing: watch::Receiver<&'static str>) {
    let (mut reading, mut writing) = tokio::io::split(connection);
    let (queue, mut waiting) = mpsc::unbounded_channel();
    let taken = Semaphore::new(0);
    let _ = tokio::select! {
        ended = listen(&mut reading, queue, &taken) => ended,
        ended = speak(&mut writing, &mut waiting, &taken, &mut closing) => ended,
    };
    // closing on top of what was not read resets the connection, and the guest may lose the reason
    let _ = timeout(PARTING, async {
        let _ = writing.shutdown().await;
        let _ = tokio::io::copy(&mut reading, &mut tokio::io::sink()).await;
    })
    .await;
}

async fn listen(reading: &mut (impl AsyncRead + Unpin), queue: mpsc::UnboundedSender<Packet>, taken: &Semaphore) -> io::Result<()> {
    let mut notes = 0u32;
    loop {
        let (kind, content) = read_packet(reading).await?;
        match kind {
            ECHO | PLEASE_SEND => drop(queue.send((kind, content))),
            NOTE if number(&content, 0) == Some(notes) => notes += 1,
            COUNT => drop(queue.send((COUNT, notes.to_le_bytes().to_vec()))),
            TAKEN => taken.add_permits(1),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

async fn speak(writing: &mut (impl AsyncWrite + Unpin), waiting: &mut mpsc::UnboundedReceiver<Packet>, taken: &Semaphore, closing: &mut watch::Receiver<&'static str>) -> io::Result<()> {
    loop {
        let (kind, content) = tokio::select! {
            biased;
            _ = closing.changed() => break,
            packet = waiting.recv() => match packet {
                Some(packet) => packet,
                None => return Ok(()),
            },
        };
        if kind != PLEASE_SEND {
            write_packet(writing, kind, &content).await?;
            continue;
        }
        let [Some(total), Some(piece), Some(window)] = [0, 4, 8].map(|at| number(&content, at)) else { return Err(io::ErrorKind::InvalidData.into()) };
        let mut content = vec![0; piece as usize];
        for sent in 0..total / piece {
            if window > 0 && sent >= window {
                taken.acquire().await.expect("never closed").forget();
            }
            content[..4].copy_from_slice(&sent.to_le_bytes());
            write_packet(writing, PIECE, &content).await?;
        }
    }
    let reason = *closing.borrow();
    write_packet(writing, GOODBYE, reason.as_bytes()).await
}

// ---------------- a guest ----------------

struct Keys {
    certificate: Certificate,
    known: Arc<ClientConfig>,
}

impl Keys {
    fn new(folder: &std::path::Path) -> Keys {
        let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let (chain, key) = (folder.join("chain.pem"), folder.join("key.pem"));
        std::fs::write(&chain, made.cert.pem()).unwrap();
        std::fs::write(&key, made.signing_key.serialize_pem()).unwrap();
        let mut known = RootCertStore::empty();
        known.add(made.cert.der().clone()).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let known = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_root_certificates(known).with_no_client_auth();
        Keys { certificate: Certificate::read(&chain, &key).unwrap(), known: Arc::new(known) }
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> Stream for S {}
type Wire = Box<dyn Stream>;

async fn connect(port: u16, keys: Option<&Keys>) -> io::Result<Wire> {
    let stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.set_nodelay(true)?;
    let Some(keys) = keys else { return Ok(Box::new(stream)) };
    let name = ServerName::try_from("127.0.0.1").unwrap();
    Ok(Box::new(TlsConnector::from(keys.known.clone()).connect(name, stream).await?))
}

fn opening(protocol: &str, token: &str) -> String {
    format!("GET /session HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: {protocol}\r\nAuthorization: {token}\r\n\r\n")
}

const ORDINARY: &str = "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";

/// The head and the text of an answer, and not a byte more.
async fn read_answer(wire: &mut Wire) -> io::Result<String> {
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        answer.push(wire.read_u8().await?);
    }
    let head = String::from_utf8_lossy(&answer).to_ascii_lowercase();
    let length = head.lines().find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    wire.read_exact(&mut body).await?;
    answer.extend(body);
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

async fn ask(wire: &mut Wire, request: impl AsRef<[u8]>) -> io::Result<String> {
    wire.write_all(request.as_ref()).await?;
    wire.flush().await?;
    read_answer(wire).await
}

async fn open(port: u16, keys: Option<&Keys>) -> io::Result<Wire> {
    let mut wire = connect(port, keys).await?;
    let answer = ask(&mut wire, opening(PROTOCOL, TOKEN)).await?;
    assert!(answer.starts_with("HTTP/1.1 101 "), "{answer}");
    Ok(wire)
}

struct Guest {
    tell: mpsc::UnboundedSender<Packet>,
    /// When, and what.
    heard: mpsc::UnboundedReceiver<(Instant, Packet)>,
}

impl Guest {
    async fn join(port: u16, keys: Option<&Keys>) -> Guest {
        Guest::on(open(port, keys).await.unwrap())
    }

    fn on(wire: Wire) -> Guest {
        let (mut reading, mut writing) = tokio::io::split(wire);
        let (tell, mut waiting) = mpsc::unbounded_channel::<Packet>();
        let (hear, heard) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some((kind, content)) = waiting.recv().await {
                if write_packet(&mut writing, kind, &content).await.is_err() {
                    return;
                }
            }
            let _ = writing.shutdown().await;
        });
        tokio::spawn(async move {
            while let Ok(packet) = read_packet(&mut reading).await {
                if hear.send((Instant::now(), packet)).is_err() {
                    return;
                }
            }
        });
        Guest { tell, heard }
    }

    fn say(&self, packet: Packet) {
        let _ = self.tell.send(packet);
    }

    /// None: the connection is closed.
    async fn next(&mut self) -> Option<Packet> {
        timeout(Duration::from_secs(30), self.heard.recv()).await.expect("something within 30 s").map(|(_, packet)| packet)
    }
}

// ---------------- what is tried ----------------

fn median_and_worst(delays: &mut [Duration]) -> (Duration, Duration) {
    delays.sort();
    (delays[delays.len() / 2], delays[delays.len() - 1])
}

async fn both_ways(port: u16, keys: Option<&Keys>) {
    let start = Instant::now();
    let mut guest = Guest::join(port, keys).await;
    println!("  joined in {:.1?}, of which {CHECKING:?} to check the token", start.elapsed());

    let mut delays = Vec::new();
    for turn in 0..200u32 {
        let asked = Instant::now();
        guest.say((ECHO, turn.to_le_bytes().to_vec()));
        assert_eq!(guest.next().await, Some((ECHO, turn.to_le_bytes().to_vec())));
        delays.push(asked.elapsed());
    }
    let (median, worst) = median_and_worst(&mut delays);
    // a system that waits to fill its packets takes 40 ms
    assert!(median < Duration::from_millis(10), "TCP_NODELAY is lost: {median:?}");
    println!("  a small packet and its answer: {median:.0?}, at worst {worst:.0?}");

    // more than both systems keep for a connection: if one direction waited for the other, this would never end
    const NOTES: u32 = 8_000;
    const SIZE: usize = 4096;
    let start = Instant::now();
    guest.say(please_send(NOTES as usize * SIZE, SIZE, 0));
    for note in 0..NOTES {
        let mut content = vec![0; SIZE];
        content[..4].copy_from_slice(&note.to_le_bytes());
        guest.say((NOTE, content));
    }
    guest.say((COUNT, Vec::new()));
    let others = async {
        let mut delays = Vec::new();
        for _ in 0..20 {
            let asked = Instant::now();
            let answer = ask(&mut connect(port, keys).await.unwrap(), ORDINARY).await.unwrap();
            assert!(answer.starts_with("HTTP/1.1 200 ") && answer.ends_with("An ordinary answer"), "{answer}");
            delays.push(asked.elapsed());
        }
        delays
    };
    let exchange = async {
        for piece in 0..NOTES {
            let (kind, content) = guest.next().await.expect("the connection holds");
            assert!(kind == PIECE && content.len() == SIZE && number(&content, 0) == Some(piece));
        }
        assert_eq!(guest.next().await, Some((COUNT, NOTES.to_le_bytes().to_vec())));
        start.elapsed()
    };
    let (took, mut delays) = tokio::join!(exchange, others);
    let (median, worst) = median_and_worst(&mut delays);
    println!("  {} MB each way at once, in order: {took:.0?}; ordinary requests beside it: {median:.1?}, at worst {worst:.1?}", NOTES as usize * SIZE / 1_000_000);

    let mut wire = connect(port, keys).await.unwrap();
    assert!(ask(&mut wire, ORDINARY).await.unwrap().starts_with("HTTP/1.1 200 "));
    assert!(ask(&mut wire, opening(PROTOCOL, TOKEN)).await.unwrap().starts_with("HTTP/1.1 101 "), "after an ordinary request on the same connection");
    println!("  a connection that already served an ordinary request can become a session");
}

/// Packets sent with the request, without waiting to be let in.
async fn early_bytes(port: u16, keys: Option<&Keys>) {
    for (count, size) in [(3u32, 4), (100, 10_000)] {
        let mut wire = connect(port, keys).await.unwrap();
        let mut bytes = opening(PROTOCOL, TOKEN).into_bytes();
        for note in 0..count {
            let mut content = vec![0; size];
            content[..4].copy_from_slice(&note.to_le_bytes());
            write_packet(&mut bytes, NOTE, &content).await.unwrap();
        }
        write_packet(&mut bytes, COUNT, &[]).await.unwrap();
        let answer = ask(&mut wire, bytes).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 101 "), "{answer}");
        assert_eq!(Guest::on(wire).next().await, Some((COUNT, count.to_le_bytes().to_vec())));
    }
    println!("  what is sent before the 101 is kept: 12 bytes, and 1 MB");

    let mut wire = connect(port, keys).await.unwrap();
    let mut bytes = opening(PROTOCOL, "Bearer wrong").into_bytes();
    write_packet(&mut bytes, NOTE, &[0; 4]).await.unwrap();
    let answer = ask(&mut wire, bytes).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 401 ") && answer.ends_with("Couldn't authenticate you"), "{answer}");
    let then = match read_answer(&mut wire).await {
        Ok(answer) => answer.lines().next().unwrap_or_default().to_string(),
        Err(e) => format!("closed ({e})"),
    };
    println!("  the same from somebody refused: they get their 401, then the packets are read as a request: {then}");
}

async fn refusals(port: u16, keys: Option<&Keys>) {
    let mut there = Guest::join(port, keys).await;
    let mut wire = connect(port, keys).await.unwrap();
    let without = "GET /session HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_string();
    for (request, status, sentence) in [
        (opening("landleft/0.0.9", TOKEN), "426", "update landleft"),
        (without, "426", "update landleft"),
        (opening(PROTOCOL, "Bearer wrong"), "401", "Couldn't authenticate you"),
        (ORDINARY.to_string(), "200", "An ordinary answer"),
    ] {
        let answer = ask(&mut wire, request).await.unwrap();
        assert!(answer.starts_with(&format!("HTTP/1.1 {status} ")) && answer.ends_with(sentence), "{answer}");
    }
    println!("  another version: 426; a wrong token: 401; each with its sentence, and the connection still serves HTTP");

    let mut unknown = Guest::join(port, keys).await;
    unknown.say((99, b"rubbish".to_vec()));
    assert_eq!(unknown.next().await, None);
    let mut endless = open(port, keys).await.unwrap();
    endless.write_all(&[255; 64]).await.unwrap();
    endless.flush().await.unwrap();
    assert_eq!(Guest::on(endless).next().await, None);
    there.say((ECHO, b"still there".to_vec()));
    assert_eq!(there.next().await, Some((ECHO, b"still there".to_vec())));
    println!("  rubbish closes its own connection, and no other");
}

/// Whether the host is full.
async fn is_turned_away(port: u16, keys: Option<&Keys>) -> bool {
    match timeout(Duration::from_secs(5), open(port, keys)).await {
        Ok(opened) => opened.is_err(),
        Err(_) => panic!("neither let in nor turned away"),
    }
}

fn places(outside: &Runtime, keys: Option<&Keys>) {
    let host = Host::start(keys, 2, LONGEST_SILENCE);
    let port = host.port;
    outside.block_on(async {
        let first = Guest::join(port, keys).await;
        let _second = Guest::join(port, keys).await;
        assert!(is_turned_away(port, keys).await, "a session gave its place back while it lives");
        drop(first);
        let left = Instant::now();
        while is_turned_away(port, keys).await {
            assert!(left.elapsed() < Duration::from_secs(5), "the place was never given back");
            sleep(Duration::from_millis(5)).await;
        }
        println!("  a session holds its place, and gives it back once closed");
    });
    host.stop(None);
}

fn silence(outside: &Runtime, keys: Option<&Keys>) {
    let longest = Duration::from_millis(500);
    let host = Host::start(keys, MOST_CONNECTIONS, longest);
    let port = host.port;
    outside.block_on(async {
        let (mut silent, mut talking) = (Guest::join(port, keys).await, Guest::join(port, keys).await);
        let start = Instant::now();
        let cut = async {
            assert_eq!(silent.next().await, None);
            start.elapsed()
        };
        let talk = async {
            for _ in 0..10 {
                sleep(longest / 3).await;
                talking.say((ECHO, Vec::new()));
                assert_eq!(talking.next().await, Some((ECHO, Vec::new())), "cut while it was talking");
            }
        };
        let (cut, ()) = tokio::join!(cut, talk);
        assert!(cut > longest / 2 && cut < longest * 3, "{cut:?}");
        println!("  with {longest:?} of silence allowed: a silent session is cut after {cut:.0?}, one that talks lasts");
    });
    host.stop(None);
}

fn stopping(outside: &Runtime, keys: Option<&Keys>) {
    let show = |what: &str, stopped: &Stopped| {
        println!("  stopping, {what}: axum ends after {:.1?}, all of it after {:.0?}", stopped.axum_ended, stopped.all_ended);
        assert_eq!(stopped.still_there, 1);
    };

    let host = Host::start(keys, MOST_CONNECTIONS, LONGEST_SILENCE);
    let mut guest = outside.block_on(Guest::join(host.port, keys));
    let stopped = host.stop(None);
    assert_eq!(outside.block_on(guest.next()), None, "cut without a word");
    show("nothing done for sessions, which are cut without a word", &stopped);
    assert!(stopped.all_ended < STOP_TIME);

    // the guest never stops writing: the reason must get through all the same
    let host = Host::start(keys, MOST_CONNECTIONS, LONGEST_SILENCE);
    let mut guest = outside.block_on(Guest::join(host.port, keys));
    let told = outside.spawn(async move {
        let writing = tokio::spawn({
            let tell = guest.tell.clone();
            async move {
                for note in 0u32.. {
                    let mut content = vec![0; 2000];
                    content[..4].copy_from_slice(&note.to_le_bytes());
                    if tell.send((NOTE, content)).is_err() {
                        return;
                    }
                    if note % 20 == 0 {
                        sleep(Duration::from_millis(1)).await;
                    }
                }
            }
        });
        let last = guest.next().await;
        writing.abort();
        last
    });
    outside.block_on(async { sleep(Duration::from_millis(100)).await });
    let stopped = host.stop(Some("The host closed this world"));
    assert_eq!(outside.block_on(told).unwrap(), Some((GOODBYE, b"The host closed this world".to_vec())));
    show("with a reason, to a guest who is writing", &stopped);
    assert!(stopped.all_ended < STOP_TIME);

    // more than the systems keep, for a guest who reads nothing
    let host = Host::start(keys, MOST_CONNECTIONS, LONGEST_SILENCE);
    let stuck = outside.block_on(async {
        let mut wire = open(host.port, keys).await.unwrap();
        let (kind, content) = please_send(64_000_000, 64_000_000, 0);
        write_packet(&mut wire, kind, &content).await.unwrap();
        sleep(Duration::from_millis(100)).await;
        wire
    });
    let stopped = host.stop(Some("The host closed this world"));
    show("with a reason, to a guest who no longer reads", &stopped);
    assert!(stopped.all_ended < STOP_TIME + Duration::from_secs(1));
    drop(stuck);
}

// ---------------- a small packet beside a large one ----------------

/// 10 Mbit/s.
const RATE: f64 = 1_250_000.0;
const DELAY: Duration = Duration::from_millis(30);
/// What the router keeps waiting.
const ROOM: usize = 64_000;
const SEGMENT: usize = 1400;

type Segment = (Vec<u8>, mpsc::UnboundedSender<(Instant, Vec<u8>)>);

/// One direction of a slow line. All connections wait in the same queue, as in a router.
fn slow_direction() -> mpsc::Sender<Segment> {
    let (enter, mut waiting) = mpsc::channel::<Segment>(ROOM / SEGMENT);
    tokio::spawn(async move {
        let mut free = Instant::now();
        while let Some((bytes, arrive)) = waiting.recv().await {
            // the clock is only right within a millisecond or two: what is late is caught up with
            if free + Duration::from_millis(20) < Instant::now() {
                free = Instant::now();
            }
            free += Duration::from_secs_f64(bytes.len() as f64 / RATE);
            sleep_until(free).await;
            let _ = arrive.send((free + DELAY, bytes));
        }
    });
    enter
}

async fn carry(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, line: mpsc::Sender<Segment>) {
    let (arrive, mut arriving) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    tokio::spawn(async move {
        while let Some((at, bytes)) = arriving.recv().await {
            sleep_until(at).await;
            if to.write_all(&bytes).await.is_err() {
                return;
            }
        }
        let _ = to.shutdown().await;
    });
    let mut buffer = vec![0; SEGMENT];
    while let Ok(read @ 1..) = from.read(&mut buffer).await {
        if line.send((buffer[..read].to_vec(), arrive.clone())).await.is_err() {
            return;
        }
    }
}

/// The port that leads to the host through a slow line, shared by whatever connects there.
async fn slow_line(host: u16) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (down, up) = (slow_direction(), slow_direction());
    tokio::spawn(async move {
        while let Ok((guest, _)) = listener.accept().await {
            let host = TcpStream::connect(("127.0.0.1", host)).await.unwrap();
            for stream in [&guest, &host] {
                stream.set_nodelay(true).unwrap();
            }
            let ((from_guest, to_guest), (from_host, to_host)) = (guest.into_split(), host.into_split());
            tokio::spawn(carry(from_host, to_guest, down.clone()));
            tokio::spawn(carry(from_guest, to_host, up.clone()));
        }
    });
    port
}

/// Until `left` bytes of pieces, or `answers` more delays, are there.
async fn take(guest: &mut Guest, mut left: usize, answers: usize, start: Instant, delays: &mut Vec<Duration>) {
    let enough = delays.len().saturating_add(answers);
    while left > 0 && delays.len() < enough {
        let (at, (kind, content)) = guest.heard.recv().await.expect("the line holds");
        match kind {
            ECHO => delays.push(at - start - Duration::from_nanos(u64::from_le_bytes(content[..].try_into().unwrap()))),
            PIECE => {
                left -= content.len();
                guest.say((TAKEN, Vec::new()));
            }
            _ => panic!("{kind}"),
        }
    }
}

enum Large {
    None,
    /// On the connection of the small packets.
    Same,
    /// Size of a piece, and how many may be on their way.
    Second(usize, usize),
}

/// The median and worst delay of small packets, and what the large one took.
async fn delays_beside(port: u16, large: Large) -> (Duration, Duration, Duration) {
    const ALL: usize = 5_000_000;
    let mut live = Guest::join(port, None).await;
    let mut bulk = Guest::join(port, None).await;
    let (start, is_over) = (Instant::now(), Arc::new(AtomicBool::new(false)));
    let ticking = tokio::spawn({
        let (tell, is_over) = (live.tell.clone(), is_over.clone());
        async move {
            let mut sent = 0usize;
            loop {
                let _ = tell.send((ECHO, (start.elapsed().as_nanos() as u64).to_le_bytes().to_vec()));
                sent += 1;
                sleep(Duration::from_millis(50)).await;
                if is_over.load(Ordering::Relaxed) {
                    return sent;
                }
            }
        }
    });
    let mut delays = Vec::new();
    match large {
        Large::None => sleep(Duration::from_secs(2)).await,
        Large::Same => {
            live.say(please_send(ALL, ALL, 0));
            take(&mut live, ALL, usize::MAX, start, &mut delays).await;
        }
        Large::Second(piece, window) => {
            let (all, mut none) = (ALL / piece * piece, Vec::new());
            bulk.say(please_send(all, piece, window));
            tokio::select! {
                () = take(&mut bulk, all, usize::MAX, start, &mut none) => {}
                () = take(&mut live, usize::MAX, usize::MAX, start, &mut delays) => {}
            }
        }
    }
    let took = start.elapsed();
    is_over.store(true, Ordering::Relaxed);
    let left = ticking.await.unwrap() - delays.len();
    take(&mut live, usize::MAX, left, start, &mut delays).await;
    let (median, worst) = median_and_worst(&mut delays);
    (median, worst, took)
}

async fn small_beside_large(host: u16) {
    println!("A small packet and its answer, while 5 MB go by");
    let line = slow_line(host).await;
    let mut medians = Vec::new();
    for (port, name) in [(host, "this computer"), (line, "10 Mbit/s, 60 ms there and back, a router that keeps 64 KB")] {
        println!("  {name}");
        for (what, large) in [
            ("nothing else", Large::None),
            ("on the same connection", Large::Same),
            ("on a second one", Large::Second(5_000_000, 0)),
            ("on a second one, 128 KB at most on their way", Large::Second(16_000, 8)),
            ("on a second one, 64 KB at most on their way", Large::Second(16_000, 4)),
        ] {
            let (median, worst, took) = delays_beside(port, large).await;
            println!("    {what}: {median:.1?}, at worst {worst:.1?}; it took {took:.1?}");
            medians.push(median);
        }
    }
    let [.., same, second, _, _] = medians[..] else { unreachable!() };
    assert!(same > Duration::from_secs(1) && second < Duration::from_millis(300), "{same:?} {second:?}");
}
