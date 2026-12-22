//! Who uses the server, and the last requests: kept in memory, for the window to show.

use crate::request::Call;
use i18n::tr;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use store::{Millis, User};

/// Programs remembered; the one unseen for longest leaves first.
const REMEMBERED: usize = 100;
/// Requests remembered.
pub const MOST_REQUESTS: usize = 1000;
/// Tiles are counted together with those asked for up to this many requests before.
const NEAR: usize = 50;

/// What a program last did, as the window tells it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Deed {
    /// Asked for something of no interest: limits, its user's name.
    Connected,
    LookedAtMap,
    DownloadedArea,
    ReadObjects,
    ReadHistory,
    Uploaded { objects: usize },
}

impl std::fmt::Display for Deed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Deed::Connected => f.write_str(tr!("connected")),
            Deed::LookedAtMap => f.write_str(tr!("looked at the map")),
            Deed::DownloadedArea => f.write_str(tr!("downloaded an area")),
            Deed::ReadObjects => f.write_str(tr!("downloaded objects")),
            Deed::ReadHistory => f.write_str(tr!("looked at the history")),
            Deed::Uploaded { objects } if i18n::is_plural(*objects) => f.write_str(&tr!("uploaded {count} objects", count = objects)),
            Deed::Uploaded { objects } => f.write_str(&tr!("uploaded {count} object", count = objects)),
        }
    }
}

/// A program used by someone from somewhere.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Visitor {
    /// None: did not log in.
    pub user: Option<String>,
    /// "JOSM", "rosm": as the program calls itself.
    pub program: String,
    pub address: IpAddr,
    pub last_deed: Deed,
    /// Its last request, whatever it was.
    pub at: Millis,
}

/// A request as the Activity Log shows it, or several for tiles that follow each other.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Logged {
    /// Of the last one.
    pub at: Millis,
    pub user: Option<String>,
    pub program: String,
    pub address: IpAddr,
    pub method: String,
    /// Without what follows "?", which may hold secrets, and without the key of a personal address.
    pub path: String,
    pub status: u16,
    pub count: usize,
}

/// What is known of a request before it is answered.
pub struct Received {
    user: Arc<OnceLock<String>>,
    logged: Logged,
    is_tile: bool,
}

impl Received {
    pub fn new(call: &Call) -> Received {
        let path = if call.path[0] == "k" { "k/…".to_string() } else { call.path.join("/") };
        let is_tile = crate::tiles::address(&call.path).is_some();
        let logged = Logged {
            at: 0,
            user: None,
            program: program_of(call),
            address: call.peer,
            method: shorten(call.method.as_str(), 10),
            path: if is_tile { tr!("tiles").into() } else { format!("/{}", shorten(&path, 200)) },
            status: 0,
            count: 1,
        };
        Received { user: call.user.clone(), logged, is_tile }
    }
}

fn shorten(text: &str, most: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(most).collect()
}

fn program_of(call: &Call) -> String {
    let agent = call.header(axum::http::header::USER_AGENT).unwrap_or_default();
    shorten(agent.split(['/', ' ']).next().unwrap_or_default(), 60)
}

#[derive(Default)]
pub struct Activity {
    /// The latest first.
    requests: Mutex<VecDeque<Logged>>,
    visitors: Mutex<Vec<Visitor>>,
    /// When each user's visit was last written in the world file.
    written: Mutex<HashMap<i64, Millis>>,
}

impl Activity {
    pub fn record(&self, call: &Call, user: Option<&User>, deed: Deed) {
        let mut visitor = Visitor {
            user: user.map(|user| user.name.clone()),
            program: program_of(call),
            address: call.peer,
            last_deed: deed,
            at: store::now(),
        };
        let mut visitors = self.visitors.lock().unwrap_or_else(PoisonError::into_inner);
        let known = visitors.iter().position(|known| (&known.user, &known.program, known.address) == (&visitor.user, &visitor.program, visitor.address));
        if let Some(known) = known.map(|index| visitors.remove(index))
            // an editor also shows the map under what it edits
            && (deed == Deed::Connected || deed == Deed::LookedAtMap && known.last_deed != Deed::Connected)
        {
            visitor.last_deed = known.last_deed;
        }
        visitors.insert(0, visitor);
        visitors.truncate(REMEMBERED);
    }

    pub fn log(&self, received: Received, status: u16) {
        let mut logged = Logged { at: store::now(), user: received.user.get().cloned(), status, ..received.logged };
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        if received.is_tile {
            let is_same = |known: &Logged| (&known.user, &known.program, known.address, &known.path, known.status) == (&logged.user, &logged.program, logged.address, &logged.path, status);
            if let Some(known) = requests.iter().take(NEAR).position(is_same).and_then(|at| requests.remove(at)) {
                logged.count += known.count;
            }
        }
        requests.push_front(logged);
        requests.truncate(MOST_REQUESTS);
    }

    pub fn requests(&self) -> Vec<Logged> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).iter().cloned().collect()
    }

    pub fn visitors(&self) -> Vec<Visitor> {
        self.visitors.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether to write the visit of this user now; the next ones will not be, for `precision`.
    pub fn is_visit_due(&self, user: i64, now: Millis, precision: Millis) -> bool {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        let is_due = written.get(&user).is_none_or(|last| now - last >= precision);
        if is_due {
            written.insert(user, now);
        }
        is_due
    }
}
