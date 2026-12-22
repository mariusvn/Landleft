//! Who uses the server: kept in memory, for the window to show.

use crate::request::Call;
use i18n::tr;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use store::{Millis, User};

/// Programs remembered; the one unseen for longest leaves first.
const REMEMBERED: usize = 100;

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

#[derive(Default)]
pub struct Activity {
    visitors: Mutex<Vec<Visitor>>,
    /// When each user's visit was last written in the world file.
    written: Mutex<HashMap<i64, Millis>>,
}

impl Activity {
    pub fn record(&self, call: &Call, user: Option<&User>, deed: Deed) {
        let shorten = |text: &str| text.chars().filter(|c| !c.is_control()).take(60).collect::<String>();
        let agent = call.header(axum::http::header::USER_AGENT).unwrap_or_default();
        let mut visitor = Visitor {
            user: user.map(|user| user.name.clone()),
            program: shorten(agent.split(['/', ' ']).next().unwrap_or_default()),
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
