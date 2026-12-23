//! Who may do what, and how it is said.

use crate::failures::WrongPassword;
use i18n::tr;
use store::{Right, Role, User};

/// The whole rule: the session and the server refuse with it, the window greys out with it.
pub fn may(user: &User, right: Right) -> bool {
    !user.disabled && (user.role == Role::Owner || user.rights.has(right))
}

pub fn right_name(right: Right) -> &'static str {
    match right {
        Right::Map => tr!("Map"),
        Right::Lore => tr!("Lore"),
        Right::Styles => tr!("Styles"),
        Right::History => tr!("History"),
        Right::Ownership => tr!("Owner"),
    }
}

/// Why a question or a change got nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// `owner`: someone who can give this right.
    NotAllowed { right: Right, owner: String },
    /// Only from the computer that has the world.
    NotFromAfar,
    /// It was disabled meanwhile.
    NoAccount,
    /// The old one, of whoever changes theirs.
    WrongPassword(WrongPassword),
    /// What a new password was made for is no longer there.
    Expired,
    /// What it was about left the world meanwhile.
    Gone,
    /// It took long, and somebody stopped it, see `Say::CancelWork`.
    Cancelled,
    /// What went wrong, in words for the window.
    Failed(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NotAllowed { right: Right::Ownership, .. } => f.write_str(tr!("Only an owner may do this")),
            Refusal::NotAllowed { right, owner } => f.write_str(&tr!("Ask {owner} for the right {right}", owner = owner, right = right_name(*right))),
            Refusal::NotFromAfar => f.write_str(tr!("This is only possible on the computer that has the world")),
            Refusal::NoAccount => f.write_str(tr!("This account is disabled")),
            Refusal::WrongPassword(WrongPassword::Wrong) => f.write_str(tr!("This is not your old password")),
            Refusal::WrongPassword(WrongPassword::Wait(seconds)) => f.write_str(&tr!("Too many wrong passwords. Try again in {seconds} seconds.", seconds = *seconds)),
            Refusal::Expired => f.write_str(tr!("This took too long, or your password has just changed elsewhere: try again")),
            Refusal::Gone => f.write_str(tr!("this is no longer in the world")),
            Refusal::Cancelled => f.write_str(tr!("Cancelled: nothing has changed")),
            Refusal::Failed(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for Refusal {}

impl From<store::Error> for Refusal {
    fn from(e: store::Error) -> Refusal {
        Refusal::Failed(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Rights;

    #[test]
    fn who_may_do_what() {
        use Right::*;
        let user = |role: Role, rights: Rights, disabled| User { id: 1, name: "a".into(), role, rights, password: None, disabled, created: 0, last_visit: None };
        let table: [(User, &[Right]); 6] = [
            (user(Role::Owner, Rights::ALL, false), &[Map, Lore, Styles, History, Ownership]),
            (user(Role::Owner, Rights::ALL, true), &[]),
            (user(Role::Editor, Rights::NEW, false), &[Map, Lore]),
            (user(Role::Editor, Rights::NEW, true), &[]),
            (user(Role::Viewer, Rights::NONE, false), &[]),
            // every tick does not make an owner
            (user(Role::Editor, Rights::ALL, false), &[Map, Lore, Styles, History]),
        ];
        for (user, allowed) in table {
            for right in [Map, Lore, Styles, History, Ownership] {
                assert_eq!(may(&user, right), allowed.contains(&right), "{user:?} {right:?}");
            }
        }
    }
}
