use crate::asking::Travels;
use crate::host::{Change, Question};
use crate::live::{News, Say};
use crate::local::{Asked, Local};
use crate::remote::Remote;
use crate::right::Refusal;
use crate::wire::Wire;
use store::Right;

/// The session of the world a window shows, wherever this world is. A tool does not ask which of the two it has: none of these functions
/// waits, and their answers are the same.
pub enum Session {
    /// The world is on this computer.
    Here(Local),
    Afar(Remote),
}

impl Session {
    /// For what only makes sense on the computer that has the world. None: it is not this one.
    pub fn here(&self) -> Option<&Local> {
        match self {
            Session::Here(local) => Some(local),
            Session::Afar(_) => None,
        }
    }

    pub fn afar(&self) -> Option<&Remote> {
        match self {
            Session::Here(_) => None,
            Session::Afar(remote) => Some(remote),
        }
    }

    /// To grey out what would be refused and say why; the session checks again by itself.
    pub fn check(&self, right: Right) -> Result<(), Refusal> {
        match self {
            Session::Here(local) => local.check(right),
            Session::Afar(remote) => remote.check(right),
        }
    }

    /// Questions are answered in any order, and may not see a change that is not finished.
    pub fn ask<Q: Question + Travels>(&self, question: Q) -> Asked<Q::Answer>
    where
        Q::Answer: Wire,
    {
        match self {
            Session::Here(local) => local.ask(question),
            Session::Afar(remote) => remote.ask(question),
        }
    }

    /// The changes of a window are made one after the other, in the order in which it asked for them.
    pub fn change<C: Change + Travels>(&self, change: C) -> Asked<C::Done>
    where
        C::Done: Wire,
    {
        match self {
            Session::Here(local) => local.change(change),
            Session::Afar(remote) => remote.change(change),
        }
    }

    /// What was asked with `change` and may be lost if the window leaves now. None on the computer that has the world: they are waited for.
    pub fn unanswered_changes(&self) -> usize {
        match self {
            Session::Here(_) => 0,
            Session::Afar(remote) => remote.unanswered_changes(),
        }
    }

    /// Something about a live document, see `Documents`.
    pub fn say(&self, say: Say) {
        match self {
            Session::Here(local) => local.say(say),
            Session::Afar(remote) => remote.say(say),
        }
    }

    /// Those that came since the last call, for each frame.
    pub fn news(&self) -> Vec<News> {
        match self {
            Session::Here(local) => local.news(),
            Session::Afar(remote) => remote.news(),
        }
    }

    /// Whether the old one will be needed to change it.
    pub fn has_password(&self) -> Asked<bool> {
        match self {
            Session::Here(local) => local.has_password(),
            Session::Afar(remote) => remote.has_password(),
        }
    }

    /// `old`: not looked at when there is none yet. From afar, the answer is the token to log in with from now on.
    pub fn change_password(&self, old: String, new: String) -> Asked<Option<String>> {
        match self {
            Session::Here(local) => local.change_password(old, new),
            Session::Afar(remote) => remote.change_password(old, new),
        }
    }
}
