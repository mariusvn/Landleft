//! Another landleft at the door of a world, over a real port of this computer: who is let in, and how it is told that the server stops.

mod common;

use common::*;
use server::{Extras, Options, Server};
use session::line::Reason;
use session::{AboutWorld, Address, Asked, ChangeSavedViews, Connection, Guests, Host, Login, LoginFailure, Over, ReadSavedViews, Refused, Remote, SavedViewChange};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::SavedView;

const OWNER: &str = "Zoé <z>";

fn start_with_guests() -> Test {
    let mut test = start();
    let guests = Guests::new(Host::open(test.world.clone()).unwrap());
    let extras = Extras { guests: Some(guests), is_kept_local: true, ..Default::default() };
    test.server = Server::start_with(test.world.clone(), Options { port: 0, ..Default::default() }, extras).unwrap();
    test
}

/// The head of the answer, in lower case.
fn ask(test: &Test, headers: &[(&str, &str)]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", test.server.port())).unwrap();
    let headers: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    write!(stream, "GET /session HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\n{headers}\r\n").unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap().to_ascii_lowercase()
}

fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let since = Instant::now();
    while !is_so() {
        assert!(since.elapsed() < Duration::from_secs(10), "still not {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn answer<T>(mut asked: Asked<T>) -> Result<T, session::Refusal> {
    let mut answer = None;
    until("answered", || {
        answer = asked.finished();
        answer.is_some()
    });
    answer.unwrap()
}

#[test]
fn only_the_same_version_with_a_token_is_let_in() {
    let test = start_with_guests();
    let (protocol, token) = (session::protocol(), test.login(OWNER));
    let status = |headers: &[(&str, &str)]| ask(&test, headers).split(' ').nth(1).unwrap().to_string();
    let (same, other) = (("Upgrade", protocol.as_str()), ("Upgrade", "landleft/0.0.1"));
    let (known, live) = (("Authorization", token.as_str()), (session::LINE, "live"));
    assert_eq!(status(&[known, live]), "426");
    assert_eq!(status(&[other, live]), "426", "said before asking who it is");
    assert!(ask(&test, &[other, known, live]).contains(&format!("upgrade: {protocol}\r\n")));
    assert_eq!(status(&[same, live]), "401");
    assert_eq!(status(&[same, ("Authorization", "Bearer wrong"), live]), "401");
    assert_eq!(status(&[same, known, live, (session::WORLD, "another")]), "421");
    assert_eq!(status(&[same, known]), "400");
    assert_eq!(status(&[same, known, (session::LINE, "bulk")]), "410", "bulk only follows live");
    assert_eq!(status(&[same, known, live]), "101");
    test.close();

    // a world that nobody can join
    let test = start();
    let token = test.login(OWNER);
    assert!(ask(&test, &[same, ("Authorization", &token), live]).starts_with("http/1.1 404"));
    test.close();
}

#[test]
fn a_guest_works_through_the_server_and_is_told_when_it_stops() {
    let test = start_with_guests();
    let token = test.login(OWNER).strip_prefix("Bearer ").unwrap().to_string();
    let address = Address::parse(&test.server.address()).unwrap();

    let stranger = Remote::join(address.clone(), None, "wrong".into(), || ());
    until("refused", || stranger.connection() == Connection::Over(Over::Refused(Refused::NotLoggedIn)));
    let elsewhere = Remote::join(address.clone(), Some("another".into()), token.clone(), || ());
    until("refused", || elsewhere.connection() == Connection::Over(Over::Refused(Refused::OtherWorld)));

    let remote = Remote::join(address, Some(test.world.id().to_string()), token, || ());
    until("joined", || matches!(remote.connection(), Connection::Connected(_)));
    // long enough to take the other line too
    let view = SavedView { name: "Le Bourg".repeat(20), zoom: 14.0, lat: 43.6, lon: 3.87 };
    assert_eq!(answer(remote.change(ChangeSavedViews { suggested: vec![view.clone(); 1_999], change: SavedViewChange::Add(view.clone()) })), Ok(()));
    assert_eq!(answer(remote.ask(ReadSavedViews)), Ok(Some(vec![view; 2_000])));
    assert!(test.server.visitors().iter().any(|visitor| visitor.program == "landleft"));

    let start = Instant::now();
    test.close();
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    until("told", || remote.connection() == Connection::Over(Over::Told(Reason::Stopping)));
}

/// What a browser does with the page of a login, when its person presses this button. Gives what it shows in the end.
fn browse(test: &Test, page: &str, (button, value): (&str, &str)) -> String {
    let page = test.send("GET", page.strip_prefix(&test.server.address()).unwrap(), &[], "");
    let reply = test.post("/oauth2/authorize", &[], &[("page", page_of(&page).as_str()), (button, value)]);
    assert_eq!(reply.status, 303, "{}", reply.text());
    let (place, path) = reply.header("Location").unwrap().strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut stream = TcpStream::connect(place).unwrap();
    write!(stream, "GET /{path} HTTP/1.1\r\nHost: {place}\r\nConnection: close\r\n\r\n").unwrap();
    let mut shown = String::new();
    stream.read_to_string(&mut shown).unwrap();
    shown
}

#[test]
fn a_guest_logs_in_with_the_browser_and_comes_back_to_a_server_that_starts_again() {
    let mut test = start();
    let guests = Guests::new(Host::open(test.world.clone()).unwrap());
    let serve = |port: u16, guests: &Arc<Guests>| {
        let extras = Extras { guests: Some(guests.clone()), is_kept_local: true, ..Default::default() };
        Server::start_with(test.world.clone(), Options { port, ..Default::default() }, extras).unwrap()
    };
    let first = serve(0, &guests);
    let port = first.port();
    test.server = first;
    let address = Address::parse(&test.server.address()).unwrap();
    let log_in = |button: (&str, &str)| {
        let login = Login::new(address.clone()).unwrap();
        let page = login.page();
        let waiting = std::thread::spawn(move || login.token(&AtomicBool::new(false)));
        (browse(&test, &page, button), waiting.join().unwrap())
    };
    assert_eq!(log_in(("refuse", "1")).1, Err(LoginFailure::Refused));
    // whoever made the world has no password, and is on this computer
    let (shown, token) = log_in(("owner", "1"));
    assert!(shown.starts_with("HTTP/1.1 200"), "{shown}");

    let remote = Remote::join(address, None, token.unwrap(), || ());
    let about = answer(remote.ask(AboutWorld)).unwrap();
    assert_eq!((about.id.as_str(), about.host.as_str()), (test.world.id(), OWNER));
    let window = guests.lines()[0].0;
    let elsewhere = serve(0, &guests);
    std::mem::replace(&mut test.server, elsewhere).stop_for_now();
    until("away", || guests.lines()[0].1.is_none());
    let again = serve(port, &guests);
    std::mem::replace(&mut test.server, again).stop_for_now();
    until("back", || guests.lines()[0].1.is_some() && matches!(remote.connection(), Connection::Connected(_)));
    assert_eq!((guests.lines().len(), guests.lines()[0].0), (1, window), "in the same seat");
    test.close();
}
