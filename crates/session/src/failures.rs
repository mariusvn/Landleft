//! Wrong passwords make the next ones wait: at the login of the server, and when someone changes theirs.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

const LONGEST_WAIT: u64 = 60;
const FAILURES_FORGOTTEN: Duration = Duration::from_secs(15 * 60);
/// Names and addresses are chosen by whoever attacks: what is kept about them must not grow for ever.
const MOST_SOURCES: usize = 10_000;

/// Where wrong passwords come from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Source {
    Address(IpAddr),
    Name(String),
    /// Someone who is logged in, by their `store::User::id`.
    Account(i64),
}

impl Source {
    /// Accepted before making the next ones wait. More for a name: anyone can type someone else's.
    pub fn free_failures(&self) -> u32 {
        match self {
            Source::Address(_) | Source::Account(_) => 5,
            Source::Name(_) => 20,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WrongPassword {
    Wrong,
    /// Not even looked at. Seconds.
    Wait(u64),
}

#[derive(Default)]
pub struct Failures(HashMap<Source, (u32, Instant)>);

impl Failures {
    /// `look`: None when the password is wrong. One at a time, so that sending many at once does not go around the count.
    pub fn attempt<T>(&mut self, sources: &[Source], now: Instant, look: impl FnOnce() -> Option<T>) -> Result<T, WrongPassword> {
        let wait = sources.iter().map(|source| self.wait(source, now)).max().unwrap_or_default();
        if !wait.is_zero() {
            return Err(WrongPassword::Wait(wait.as_secs() + 1));
        }
        let found = look();
        for source in sources {
            if found.is_some() {
                self.0.remove(source);
            } else {
                self.add(source.clone(), now);
            }
        }
        found.ok_or(WrongPassword::Wrong)
    }

    fn wait(&self, source: &Source, now: Instant) -> Duration {
        let Some(&(count, last)) = self.0.get(source) else { return Duration::ZERO };
        let Some(over) = count.checked_sub(source.free_failures()) else { return Duration::ZERO };
        let wait = Duration::from_secs(1 << over.min(6)).min(Duration::from_secs(LONGEST_WAIT));
        (last + wait).saturating_duration_since(now)
    }

    fn add(&mut self, source: Source, now: Instant) {
        if self.0.len() >= MOST_SOURCES {
            self.0.retain(|_, (_, last)| now.duration_since(*last) < FAILURES_FORGOTTEN);
            if self.0.len() >= MOST_SOURCES {
                self.0.clear();
            }
        }
        let (count, last) = self.0.entry(source).or_insert((0, now));
        if now.duration_since(*last) >= FAILURES_FORGOTTEN {
            *count = 0;
        }
        (*count, *last) = (count.saturating_add(1), now);
    }
}
