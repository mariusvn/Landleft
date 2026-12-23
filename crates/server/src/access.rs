//! Who sends a request, and what they may do.

use crate::login;
use crate::request::{Call, Refusal};
use crate::Shared;
use axum::http::{header, StatusCode};
use session::may;
use store::{Db, Right, User};

/// Who can reach the server.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    ThisComputer,
    Network,
    /// The network too, and whoever finds the address of its router.
    Internet,
}

impl Reach {
    /// Others can come in.
    pub fn is_open(self) -> bool {
        self != Reach::ThisComputer
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Read,
    /// What is being made of a style: not for the public, even if it may read the world.
    LookAtDraft,
    Write,
}

/// The whole rule. `user`: whoever logged in, by token or personal address. `is_local`: see `Call::is_local`.
pub fn is_allowed(action: Action, user: Option<&User>, reach: Reach, open_reading: bool, is_local: bool) -> bool {
    match (action, user) {
        (Action::Write, user) => user.is_some_and(|user| may(user, Right::Map)),
        (Action::Read, Some(_)) => true,
        (Action::LookAtDraft, user) => is_allowed(Action::Read, user, reach, false, is_local),
        (Action::Read, None) => open_reading || (reach == Reach::ThisComputer && is_local),
    }
}

pub fn check(shared: &Shared, call: &Call, user: Option<&User>, action: Action) -> Result<(), Refusal> {
    let options = &shared.options;
    if is_allowed(action, user, options.reach, options.open_reading, call.is_local()) {
        return Ok(());
    }
    Err(match user {
        Some(_) => Refusal::new(StatusCode::FORBIDDEN, "You may read this world, not change it"),
        None => not_authenticated(),
    })
}

pub fn not_authenticated() -> Refusal {
    Refusal::new(StatusCode::UNAUTHORIZED, "Couldn't authenticate you")
}

/// The user a request speaks for; None when it names nobody. A wrong name, password, token or key is always refused, even
/// where nobody is needed: the program must know that it is not logged in.
pub fn identify(shared: &Shared, call: &Call, db: &Db) -> Result<Option<User>, Refusal> {
    let user = find_user(shared, call, db)?;
    if let Some(user) = &user {
        let _ = call.user.set(user.name.clone());
    }
    Ok(user)
}

fn find_user(shared: &Shared, call: &Call, db: &Db) -> Result<Option<User>, Refusal> {
    let of_token = |secret: &str, is_right_kind: fn(&str) -> bool| -> Result<Option<User>, Refusal> {
        Ok(db.token(&login::hash_secret(secret))?.filter(|token| is_right_kind(&token.purpose) && !token.user.disabled).map(|token| token.user))
    };
    if let Some(key) = &call.key {
        // it would travel in clear in every address
        if shared.options.reach == Reach::Internet {
            return Err(Refusal::new(StatusCode::FORBIDDEN, "Personal addresses do not work while this world is open to the internet: log in with OAuth 2.0"));
        }
        // the address is enough: JOSM also sends whatever was typed in its login window
        let user = of_token(key, |purpose| purpose == login::ADDRESS_PURPOSE)?;
        return user.map(Some).ok_or_else(|| Refusal::new(StatusCode::FORBIDDEN, "This personal address is no longer valid: ask for a new one in landleft"));
    }
    if !call.headers.contains_key(header::AUTHORIZATION) {
        return Ok(None);
    }
    let (scheme, credentials) = call.header(header::AUTHORIZATION).and_then(|value| value.trim().split_once(' ')).ok_or_else(not_authenticated)?;
    let credentials = credentials.trim();
    if scheme.eq_ignore_ascii_case("bearer") {
        return of_token(credentials, |purpose| purpose.starts_with(login::PROGRAM_PURPOSE))?.map(Some).ok_or_else(not_authenticated);
    }
    if scheme.eq_ignore_ascii_case("basic") {
        return Err(Refusal::new(StatusCode::UNAUTHORIZED, "Passwords are not accepted here: choose OAuth 2.0 in the settings of your editor"));
    }
    Err(not_authenticated())
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Rights, Role};

    #[test]
    fn who_may_do_what() {
        use Action::*;
        use Reach::*;
        let user = |role: Role, rights| User { id: 1, name: role.code().into(), role, rights, password: None, disabled: false, created: 0, last_visit: None };
        let (owner, editor) = (user(Role::Owner, Rights::ALL), user(Role::Editor, Rights::NEW));
        // the other ticks do not let anyone upload
        let viewer = user(Role::Viewer, Rights::ALL.with(Right::Map, false));
        let (owner, editor, viewer) = (Some(&owner), Some(&editor), Some(&viewer));
        // action, user, reach, open reading, local, allowed
        let table = [
            (Read, None, ThisComputer, false, true, true),
            // another site's page, a relay, a name made to lead here
            (Read, None, ThisComputer, false, false, false),
            (Read, viewer, ThisComputer, false, false, true),
            (Read, None, Network, false, false, false),
            (Read, None, Network, false, true, false),
            (Read, None, Network, true, false, true),
            (Read, None, Internet, false, true, false),
            (LookAtDraft, None, ThisComputer, false, true, true),
            (LookAtDraft, None, Network, true, false, false),
            (LookAtDraft, viewer, Network, true, false, true),
            (Write, None, Internet, true, true, false),
            (Read, viewer, Network, false, false, true),
            (Write, None, ThisComputer, false, true, false),
            (Write, None, Network, true, true, false),
            (Write, viewer, ThisComputer, true, true, false),
            (Write, editor, Network, false, false, true),
            (Write, owner, Network, false, false, true),
        ];
        for (action, user, reach, open_reading, is_local, allowed) in table {
            assert_eq!(is_allowed(action, user, reach, open_reading, is_local), allowed, "{action:?} {user:?} {reach:?} open={open_reading} local={is_local}");
        }
    }
}
