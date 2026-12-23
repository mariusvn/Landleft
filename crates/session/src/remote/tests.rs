//! Guests and a host joined by a bad line, without a server. The time of the line is paused, that of the world file is not.

use super::*;
use crate::bad_line::BadLine;
use crate::live_tests::{Dice, Test, Window};
use crate::reaching::Opened;
use crate::{AddIcon, ReadIcons, ReadStyles, Shared};
use crate::{ChangeAccount, ChangeSavedViews, Guests, Host, Local, ReadSavedViews, SavedViewChange, Session};
use map::MapLook;
use std::future::Future;
use std::path::Path;
use store::{SavedView, World};
use tokio::io::DuplexStream;

/// Of `mvan`, who made the world.
const OWNER: i64 = 1;

/// The host, as guests reach it.
struct Near {
    line: BadLine,
    host: Mutex<Arc<Host>>,
    guests: Mutex<Arc<Guests>>,
}

struct Door {
    near: Arc<Near>,
    account: i64,
}

fn token_of(account: i64) -> String {
    format!("the secret of {account}")
}

impl Dial for Door {
    type Stream = DuplexStream;

    async fn dial(&self, kind: LineKind, again: Option<(String, u64)>, token: String) -> Result<Opened<DuplexStream>, NotLetIn> {
        let (at_host, stream) = self.near.line.connect().ok_or_else(|| NotLetIn::Unreachable(io::ErrorKind::ConnectionRefused.into()))?;
        if token != token_of(self.account) {
            return Err(NotLetIn::Refused(Refused::NotLoggedIn));
        }
        let guests = lock(&self.near.guests).clone();
        let again = again.as_ref().map(|(sitting, received)| (sitting.as_str(), *received));
        let seat = guests.let_in(self.account, &token, kind, again).ok_or(NotLetIn::Over)?;
        let (sitting, received) = (seat.sitting().to_string(), seat.received());
        tokio::spawn(seat.keep(at_host));
        Ok(Opened { stream, sitting, received })
    }
}

impl Near {
    /// `delay`: one way, in milliseconds.
    fn new(host: Arc<Host>, delay: u64, bytes_per_second: f64) -> Arc<Near> {
        let mut edit = host.world.write().unwrap();
        for account in edit.users().unwrap() {
            edit.add_token(&crate::scram::hash_secret(&token_of(account.id)), account.id, crate::WINDOW_PURPOSE).unwrap();
        }
        edit.commit().unwrap();
        Arc::new(Near { line: BadLine::new(Duration::from_millis(delay), bytes_per_second), guests: Mutex::new(Guests::new(host.clone())), host: Mutex::new(host) })
    }

    fn join(self: &Arc<Near>, account: i64, token: String) -> Remote {
        let (remote, guest, ending) = Remote::new(token, || ());
        let door = Door { near: self.clone(), account };
        tokio::spawn(async move {
            stay(&guest, &door).await;
            drop(ending);
        });
        remote
    }

    /// The host dies without a word, with all that was not in the file, and starts again from it.
    fn kill(&self, file: &Path) -> Arc<Host> {
        self.line.cut(Duration::from_secs(4));
        let again = file.with_extension("again.landleft");
        let dead = lock(&self.host).clone();
        {
            let _nobody_writes = dead.world.write().unwrap();
            std::fs::copy(file, &again).unwrap();
            let journal = |file: &Path| std::path::PathBuf::from(format!("{}-wal", file.display()));
            std::fs::copy(journal(file), journal(&again)).unwrap();
        }
        let host = Host::open(Arc::new(World::open(&again).unwrap())).unwrap();
        *lock(&self.guests) = Guests::new(host.clone());
        *lock(&self.host) = host.clone();
        host
    }
}

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(test);
}

/// Lets the time of the line pass, and a little of the real one: that of the threads that read and write the file.
async fn pass(milliseconds: u64) {
    std::thread::sleep(Duration::from_micros(200));
    sleep(Duration::from_millis(milliseconds)).await;
}

async fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let since = std::time::Instant::now();
    while !is_so() {
        assert!(since.elapsed() < Duration::from_secs(30), "still not {what}");
        pass(20).await;
    }
}

async fn answer<T>(mut asked: Asked<T>) -> Result<T, Refusal> {
    let mut answer = None;
    until("answered", || {
        answer = asked.finished();
        answer.is_some()
    })
    .await;
    answer.unwrap()
}

fn is_connected(remote: &Remote) -> bool {
    matches!(remote.connection(), Connection::Connected(_)) && remote.myself().is_some()
}

// ---------------- questions and changes ----------------

struct One {
    test: Test,
    near: Arc<Near>,
    here: Local,
    remote: Remote,
}

/// The owner, also from afar.
async fn one() -> One {
    let (test, host) = Test::new();
    let here = host.join(Identity::Here, || ());
    let near = Near::new(host, 50, 125_000.0);
    let remote = near.join(OWNER, token_of(OWNER));
    until("joined", || is_connected(&remote)).await;
    One { test, near, here, remote }
}

fn view(name: &str) -> SavedView {
    SavedView { name: name.into(), zoom: 14.0, lat: 43.6, lon: 3.87 }
}

fn keep(name: &str) -> ChangeSavedViews {
    ChangeSavedViews { suggested: vec![], change: SavedViewChange::Add(view(name)) }
}

#[test]
fn a_guest_asks_and_changes_like_any_window() {
    run(async {
        let One { test: _test, near: _near, here: _here, remote } = one().await;
        assert_eq!(remote.check(Right::Styles), Ok(()));
        assert_eq!(answer(remote.ask(ReadSavedViews)).await, Ok(None));
        // too long for one packet
        let mut views = vec![view(&"é".repeat(100)); 1_000];
        let many = ChangeSavedViews { suggested: views.clone(), ..keep("last") };
        assert_eq!(answer(remote.change(many)).await, Ok(()));
        views.push(view("last"));
        assert_eq!(answer(remote.ask(ReadSavedViews)).await, Ok(Some(views.clone())));
        // in their order, though all are asked at once
        let names: Vec<String> = (0..20).map(|number| number.to_string()).collect();
        let kept: Vec<_> = names.iter().map(|name| remote.change(keep(name))).collect();
        for asked in kept {
            assert_eq!(answer(asked).await, Ok(()));
        }
        views.extend(names.iter().map(|name| view(name)));
        assert_eq!(answer(remote.ask(ReadSavedViews)).await, Ok(Some(views)));
        // answers that are no longer wanted are thrown away
        for _ in 0..20 {
            drop(remote.ask(ReadSavedViews));
        }
        assert!(answer(remote.ask(ReadSavedViews)).await.is_ok());
        assert!(lock(&remote.guest.present).asked.is_empty());
    });
}

#[test]
fn after_a_cut_a_guest_goes_on_where_they_were() {
    run(async {
        let One { test: _test, near, here: _here, remote } = one().await;
        remote.news();
        let mut views = Vec::new();
        for lasting in [10, 60] {
            near.line.cut(Duration::from_secs(lasting));
            until("interrupted", || matches!(remote.connection(), Connection::Interrupted { .. })).await;
            assert!(remote.check(Right::Lore).is_err(), "nothing can be changed meanwhile");
            let (change, question) = (remote.change(keep(&lasting.to_string())), remote.ask(ReadSavedViews));
            assert_eq!(answer(change).await, Ok(()));
            assert!(answer(question).await.is_ok());
            until("connected", || is_connected(&remote)).await;
            // once, even if it was sent twice
            views.push(view(&lasting.to_string()));
            assert_eq!(answer(remote.ask(ReadSavedViews)).await, Ok(Some(views.clone())));
        }
        assert!(!remote.news().contains(&News::StartAgain));
        // a short one goes unnoticed, unless the one before was hardly over
        pass(2_000).await;
        near.line.cut(Duration::ZERO);
        for _ in 0..100 {
            assert!(is_connected(&remote));
            pass(20).await;
        }
        assert_eq!(answer(remote.change(keep("after"))).await, Ok(()));
    });
}

#[test]
fn after_the_host_was_killed_a_guest_starts_from_the_present() {
    run(async {
        let One { test, near, here, remote } = one().await;
        assert_eq!(answer(remote.change(keep("before"))).await, Ok(()));
        remote.news();
        near.kill(&test.path);
        drop(here);
        let (change, question) = (remote.change(keep("lost")), remote.ask(ReadSavedViews));
        assert!(matches!(answer(change).await, Err(Refusal::Failed(_))), "nobody knows whether it was made");
        assert_eq!(answer(question).await, Ok(Some(vec![view("before")])));
        assert!(remote.news().contains(&News::StartAgain));
        assert_eq!(answer(remote.change(keep("again"))).await, Ok(()));
    });
}

#[test]
fn a_guest_is_told_why_it_is_over() {
    run(async {
        let One { test, near, here, remote } = one().await;
        // not let in, then with a new login
        let alice = near.join(test.accounts[0], "wrong".into());
        until("refused", || alice.connection() == Connection::Over(Over::Refused(Refused::NotLoggedIn))).await;
        assert!(matches!(answer(alice.ask(ReadSavedViews)).await, Err(Refusal::Failed(_))));
        alice.reconnect(Some(token_of(test.accounts[0])));
        until("joined", || is_connected(&alice)).await;

        // a tick is seen at once, and so is the end of an account
        assert!(matches!(alice.check(Right::Styles), Err(Refusal::NotAllowed { .. })));
        let rights = Some(store::Rights::ALL);
        assert!(answer(here.change(ChangeAccount::SetRights { user: test.accounts[0], rights })).await.is_ok());
        until("allowed", || alice.check(Right::Styles) == Ok(())).await;
        assert!(answer(here.change(ChangeAccount::SetDisabled { user: test.accounts[0], is_disabled: true })).await.is_ok());
        until("told", || matches!(alice.connection(), Connection::Over(Over::Told(Reason::Disabled)))).await;

        // the world is closed: what waits gets an answer all the same, and one can come back once it is open again
        let (asked, changed) = (remote.ask(ReadSavedViews), remote.change(keep("?")));
        // it would have been for the line that was still there
        remote.reconnect(None);
        lock(&near.guests).clone().close(Reason::Stopping);
        until("told", || remote.connection() == Connection::Over(Over::Told(Reason::Stopping))).await;
        let _ = answer(asked).await;
        let Err(Refusal::Failed(why)) = answer(changed).await else { panic!("it had not even left") };
        assert!(why.contains("look whether"), "{why}");
        pass(2_000).await;
        assert_eq!(remote.connection(), Connection::Over(Over::Told(Reason::Stopping)));
        remote.reconnect(None);
        until("back", || is_connected(&remote)).await;
    });
}

#[test]
fn a_guest_changes_their_password_and_stays() {
    run(async {
        const OLD: &str = "correct horse";
        let One { test, near, here, remote: _remote } = one().await;
        let user = test.accounts[0];
        assert!(answer(here.change(ChangeAccount::SetPassword { user, password: crate::scram::hash_password(OLD) })).await.is_ok());
        let world = lock(&near.host).world.clone();
        let mut edit = world.write().unwrap();
        // two windows, each with its own login
        edit.add_token(&crate::scram::hash_secret(&token_of(user)), user, crate::WINDOW_PURPOSE).unwrap();
        edit.commit().unwrap();
        let (alice, elsewhere) = (near.join(user, token_of(user)), near.join(user, token_of(user)));
        until("joined", || is_connected(&alice) && is_connected(&elsewhere)).await;
        assert_eq!(answer(alice.change_password("wrong horse".into(), "battery staple".into())).await, Err(Refusal::WrongPassword(crate::WrongPassword::Wrong)));
        let token = answer(alice.change_password(OLD.into(), "battery staple".into())).await.unwrap().expect("a new login");
        assert_eq!(*lock(&alice.guest.token), token);
        until("logged out", || elsewhere.connection() == Connection::Over(Over::Told(Reason::LoggedOut))).await;
        let guests = lock(&near.guests).clone();
        guests.sweep();
        pass(2_000).await;
        assert!(is_connected(&alice) && answer(alice.ask(ReadSavedViews)).await.is_ok());
    });
}

#[test]
fn nobody_stays_with_a_login_that_is_over() {
    run(async {
        let One { test, near, here, remote: _remote } = one().await;
        let user = test.accounts[0];
        let alice = near.join(user, token_of(user));
        until("joined", || is_connected(&alice)).await;
        assert!(answer(here.change(ChangeAccount::SetPassword { user, password: crate::scram::hash_password("another one") })).await.is_ok());
        // always busy: each of them is refused, but there is always another one
        until("logged out", || {
            (0..10).for_each(|_| drop(alice.change(keep("busy"))));
            alice.connection() == Connection::Over(Over::Told(Reason::LoggedOut))
        })
        .await;
    });
}

#[test]
fn what_was_asked_before_leaving_is_made() {
    run(async {
        let One { test: _test, near, here: _here, remote } = one().await;
        // still counted once nobody looks at their answers
        (0..20).for_each(|number| drop(remote.change(keep(&number.to_string()))));
        assert_eq!(remote.unanswered_changes(), 20);
        // the goodbye comes right behind them; elsewhere, since it waits for the thread of its connections, which is this one
        let closing = std::thread::spawn(move || drop(remote));
        let world = lock(&near.host).world.clone();
        until("made", || world.read().unwrap().saved_views().unwrap().is_some_and(|views| views.len() == 20)).await;
        closing.join().unwrap();
    });
}

#[test]
fn whoever_leaves_takes_no_thread_from_those_who_stay() {
    // one thread for all that may wait, as a server that has few
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).max_blocking_threads(1).build().unwrap();
    runtime.block_on(async {
        let One { test: _test, near, here: _here, remote } = one().await;
        let (world, guests) = (lock(&near.host).world.clone(), lock(&near.guests).clone());
        let busy = world.write().unwrap();
        (0..20).for_each(|number| drop(remote.change(keep(&number.to_string()))));
        let closing = std::thread::spawn(move || drop(remote));
        until("gone", || guests.lines().is_empty()).await;
        let other = tokio::task::spawn_blocking(|| ());
        until("answered", || other.is_finished()).await;
        drop(busy);
        until("made", || world.read().unwrap().saved_views().unwrap().is_some_and(|views| views.len() == 20)).await;
        closing.join().unwrap();
    });
}

#[test]
fn an_account_has_eight_windows() {
    run(async {
        let One { test, near, here: _here, remote: _remote } = one().await;
        let user = test.accounts[0];
        let mut windows: Vec<Remote> = (0..8).map(|_| near.join(user, token_of(user))).collect();
        until("joined", || windows.iter().all(is_connected)).await;
        let ninth = near.join(user, token_of(user));
        until("refused", || ninth.connection() == Connection::Over(Over::Refused(Refused::TooManyWindows))).await;
        assert!(windows.iter().all(is_connected));
        let leaving = windows.pop().unwrap();
        let closing = std::thread::spawn(move || drop(leaving));
        let guests = lock(&near.guests).clone();
        // the owner, and seven of them
        until("gone", || guests.lines().len() == 8).await;
        ninth.reconnect(None);
        until("joined", || is_connected(&ninth)).await;
        closing.join().unwrap();
    });
}

#[test]
fn the_last_words_are_known_as_written_when_the_world_is_closed() {
    run(async {
        let (test, host) = Test::new();
        let near = Near::new(host.clone(), 50, 125_000.0);
        let shown = [&test.text];
        let mut owner = Window::new(&host, Identity::Here, &shown);
        let mut alice = Window::of(Session::Afar(near.join(test.accounts[0], token_of(test.accounts[0]))), &shown);
        until("open", || {
            alice.frame();
            alice.is_open()
        })
        .await;
        alice.write(&test.text, 0, 0, "Last words. ");
        until("heard", || {
            alice.frame();
            owner.frame();
            owner.text(&test.text).starts_with("Last words. ")
        })
        .await;
        lock(&near.guests).clone().close(Reason::Stopping);
        until("told", || {
            alice.frame();
            alice.session.afar().is_some_and(|remote| remote.connection() == Connection::Over(Over::Told(Reason::Stopping)))
        })
        .await;
        alice.frame();
        assert_eq!(alice.documents.unsafe_changes(), 0);
    });
}

#[test]
fn letters_are_fast_while_the_line_is_full() {
    run(async {
        let (test, host) = Test::new();
        let here = host.join(Identity::Here, || ());
        // 230 KB on Bulk for each answer, and tiles between them
        let many = ChangeSavedViews { suggested: vec![view(&"é".repeat(100)); 1_000], ..keep("last") };
        assert_eq!(answer(here.change(many)).await, Ok(()));
        let _tiles = follow(&host);
        let near = Near::new(host.clone(), 50, 125_000.0);
        let shown = [&test.text];
        let mut owner = Window::new(&host, Identity::Here, &shown);
        let mut alice = Window::of(Session::Afar(near.join(test.accounts[0], token_of(test.accounts[0]))), &shown);
        until("open", || {
            alice.frame();
            alice.is_open()
        })
        .await;
        let remote = alice.session.afar().unwrap();
        let mut heavy: Vec<_> = (0..20).map(|_| remote.ask(ReadSavedViews)).collect();
        let look = MapLook { style: "atlas".into(), is_draft: false, at: None };
        let tiles = (0..64).map(|rank| (TileId { zoom: 4, x: rank % 8, y: rank / 8 }, None)).collect();
        remote.show_map(0, WantedTiles { list: 1, look, scale: 1, tiles });
        pass(3_000).await;
        let mut late = Vec::new();
        for letter in 0..30 {
            owner.write(&test.text, 0, 0, &format!("<{letter}>"));
            owner.frame();
            let since = Instant::now();
            while !alice.text(&test.text).starts_with(&format!("<{letter}>")) {
                assert!(since.elapsed() < Duration::from_secs(5), "letter {letter} does not come");
                pass(5).await;
                alice.frame();
            }
            late.push(since.elapsed());
        }
        late.sort();
        assert!(late[15] < Duration::from_millis(400) && late[29] < Duration::from_secs(1), "{late:?}");
        assert!(heavy.iter_mut().any(|answer| answer.finished().is_none()), "the line had nothing else to do");
        assert!(!alice.session.afar().unwrap().pictures(0).is_empty(), "the map waits for the end of the answers");
    });
}

#[test]
fn a_window_that_closes_leaves_at_once() {
    run(async {
        let One { test: _test, near: _near, here, remote } = one().await;
        let mut present = 0;
        let mut are_there = |count: usize| {
            for news in here.news() {
                if let News::People(people) = news {
                    present = people.len();
                }
            }
            present == count
        };
        until("seen", || are_there(2)).await;
        // elsewhere: it waits a little for the thread of its connections, which is this one
        let closing = std::thread::spawn(move || drop(remote));
        until("gone", || are_there(1)).await;
        closing.join().unwrap();
    });
}

// ---------------- maps ----------------

fn follow(host: &Arc<Host>) -> Arc<map::Tiles> {
    let tiles = Arc::new(map::Tiles::new(host.world.clone(), None, map::Fonts::new(), map::Icons::default()).unwrap());
    host.follow(&tiles);
    tiles
}

/// Takes tiles until there are as many as `count`, or a while for none.
async fn take(remote: &Remote, map: u8, count: usize) -> Vec<TileNews> {
    let mut taken = Vec::new();
    if count == 0 {
        pass(3_000).await;
        taken.extend(remote.pictures(map));
    }
    until("shown", || {
        taken.extend(remote.pictures(map));
        taken.len() >= count
    })
    .await;
    taken
}

#[test]
fn a_guest_gets_what_shows_and_nothing_twice() {
    run(async {
        let One { test, near, here: _here, remote } = one().await;
        let _tiles = follow(&lock(&near.host).clone());
        let look = MapLook { style: "atlas".into(), is_draft: false, at: None };
        let tiles = |columns: std::ops::Range<u32>| columns.flat_map(|x| (0..4).map(move |y| TileId { zoom: 4, x, y }));
        let mut known: HashMap<TileId, u64> = HashMap::new();
        let show = |list: u64, columns: std::ops::Range<u32>, known: &HashMap<TileId, u64>| {
            remote.show_map(1, WantedTiles { list, look: look.clone(), scale: 1, tiles: tiles(columns).map(|tile| (tile, known.get(&tile).copied())).collect() });
        };
        show(1, 0..4, &known);
        for news in take(&remote, 1, 16).await {
            assert!(news.png.is_some_and(|png| png.starts_with(b"\x89PNG")) && news.is_current && news.list == 1);
            known.insert(news.tile, news.version);
        }
        assert_eq!(known.len(), 16);
        // those that stay are not told again
        show(2, 1..5, &known);
        let news = take(&remote, 1, 4).await;
        assert!(news.iter().all(|news| news.tile.x == 4 && news.list == 2), "{news:?}");
        known.extend(news.iter().map(|news| (news.tile, news.version)));
        assert!(take(&remote, 1, 0).await.is_empty());
        // the host missed one: all are told, and nothing is sent twice
        show(4, 1..5, &known);
        let is_same = |news: &TileNews| news.png.is_none() && news.is_current && known.get(&news.tile) == Some(&news.version);
        assert!(take(&remote, 1, 16).await.iter().all(is_same));
        // nor when another host opens the same world
        remote.news();
        let _tiles = follow(&near.kill(&test.path));
        until("started again", || remote.news().contains(&News::StartAgain)).await;
        show(6, 1..5, &known);
        assert!(take(&remote, 1, 16).await.iter().all(is_same));
        assert!(remote.pictures(0).is_empty());
    });
}

#[test]
fn a_guest_receives_the_icons_of_the_world() {
    run(async {
        let One { test: _test, near: _near, here, remote } = one().await;
        here.news();
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'><path d='M0 0h9v9z'/></svg>".to_vec();
        let name = answer(remote.change(AddIcon { file_name: "Château.svg".into(), svg })).await.unwrap();
        until("told", || here.news().contains(&News::ReadAgain(Shared::Styles))).await;
        let names = answer(remote.ask(ReadStyles)).await.unwrap().icons;
        assert_eq!((names.as_slice(), name.as_str()), (&["my/château".to_string()][..], "my/château"));
        let read = answer(remote.ask(ReadIcons { names: vec![name.clone(), "my/none".into()] })).await.unwrap();
        assert!(read[0].0 == name && read[0].1.as_ref().is_some_and(|svg| svg.contains("<path")) && read[1] == ("my/none".to_string(), None));
    });
}

// ---------------- several people who write ----------------

impl Window {
    /// Otherwise nothing can be typed: a dialog is over the window.
    fn is_there(&self) -> bool {
        self.session.afar().is_none_or(is_connected)
    }
}

async fn all(windows: &mut [Window], what: &str, is_so: impl Fn(&mut Window) -> bool) {
    until(what, || {
        windows.iter_mut().for_each(Window::frame);
        windows.iter_mut().all(|window| window.is_there() && is_so(window))
    })
    .await;
}

/// The host, alice, bob, and alice again elsewhere: with the note and its document before them.
async fn four_windows(test: &Test, near: &Arc<Near>) -> Vec<Window> {
    let shown = [&test.note, &test.text];
    let host = lock(&near.host).clone();
    let mut windows = vec![Window::new(&host, Identity::Here, &shown)];
    let [alice, bob] = test.accounts;
    windows.extend([alice, bob, alice].map(|account| Window::of(Session::Afar(near.join(account, token_of(account))), &shown)));
    all(&mut windows, "open", Window::is_open).await;
    windows
}

/// All windows show the same, and so does the file.
async fn settle(windows: &mut [Window], test: &Test, near: &Near) -> String {
    all(windows, "safe", |window| window.documents.unsafe_changes() == 0).await;
    until("the same", || {
        windows.iter_mut().for_each(Window::frame);
        let (text, entries) = (windows[0].text(&test.text), windows[0].entries(&test.note));
        windows.iter_mut().all(|window| window.text(&test.text) == text && window.entries(&test.note) == entries)
    })
    .await;
    let text = windows[0].text(&test.text);
    let DocumentKey::Text(document) = test.text else { panic!() };
    let host = lock(&near.host).clone();
    assert_eq!(host.world.read().unwrap().lore_document(document).unwrap().unwrap().1, text);
    text
}

#[test]
fn everybody_ends_with_the_same_on_a_bad_line() {
    let mut dice = Dice(20_261_224);
    // good, far away, bad
    for (delay, bytes_per_second) in [(15, 1_250_000.0), (150, 125_000.0), (300, 125_000.0)] {
        run(async {
            let (test, host) = Test::new();
            let near = Near::new(host, delay, bytes_per_second);
            let mut windows = four_windows(&test, &near).await;
            for step in 0..2_500 {
                match step {
                    300 => near.line.silence(Duration::from_secs(3)),
                    600 => near.line.cut(Duration::from_secs(10)),
                    1_000 => near.line.silence(Duration::from_secs(12)),
                    1_400 => near.line.cut(Duration::from_secs(60)),
                    2_300 => near.line.cut(Duration::ZERO),
                    _ => {}
                }
                let window = &mut windows[dice.roll(4)];
                if window.is_there() { window.act(&mut dice, step, &test) } else { window.frame() }
                pass(if (1_400..1_700).contains(&step) { 220 } else { 40 }).await;
            }
            settle(&mut windows, &test, &near).await;
            for window in &mut windows {
                let is_bad = |news: &News| matches!(news, News::Refused { .. } | News::StartAgain);
                assert!(!window.news.iter().any(is_bad) && window.documents.take_unsent().is_empty(), "{:?}", window.news);
            }
        });
    }
}

#[test]
fn nothing_typed_is_lost_when_the_host_is_killed() {
    let mut dice = Dice(20_261_225);
    for round in 0..4 {
        run(async {
            let (test, host) = Test::new();
            let near = Near::new(host, 50, 125_000.0);
            let mut windows = four_windows(&test, &near).await;
            let mut typed: [Vec<String>; 4] = Default::default();
            for step in 0..800 {
                if step == 400 {
                    let host = near.kill(&test.path);
                    // what it typed in the last second is lost with it
                    typed[0].clear();
                    windows[0] = Window::new(&host, Identity::Here, &[&test.note, &test.text]);
                }
                let who = dice.roll(4);
                let window = &mut windows[who];
                if window.is_there() && dice.roll(3) > 0 {
                    // between two words, so that each stays whole
                    let text = window.text(&test.text);
                    let places: Vec<usize> = std::iter::once(0).chain(text.chars().enumerate().filter(|(_, letter)| *letter == ' ').map(|(at, _)| at + 1)).collect();
                    let word = format!("<{step}.{who}> ");
                    window.write(&test.text, places[dice.roll(places.len())], 0, &word);
                    typed[who].push(word);
                }
                if dice.roll(2) == 0 {
                    window.frame();
                }
                pass(30).await;
            }
            let text = settle(&mut windows, &test, &near).await;
            for (window, typed) in windows.iter_mut().zip(&typed) {
                let shown: Vec<String> = window.documents.take_unsent().into_iter().map(|unsent| unsent.words).collect();
                for word in typed {
                    let written = text.matches(word.as_str()).count();
                    assert!(written <= 1, "{word} was written {written} times");
                    assert!(written == 1 || shown.iter().any(|words| words.contains(word.trim())), "round {round}: {word} is lost, {shown:?} was given back");
                }
            }
        });
    }
}
