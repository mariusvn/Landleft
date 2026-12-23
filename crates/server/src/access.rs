//! Who sends a request, and what they may do.

use crate::login::{self, Given, LoginError};
use crate::request::{Call, Refusal};
use crate::Shared;
use axum::http::{header, StatusCode};
use base64::prelude::*;
use store::{Db, Role, User};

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
    Write,
}

/// The whole rule. `role`: of whoever logged in, by password, token or personal address. `is_local`: see `Call::is_local`.
pub fn is_allowed(action: Action, role: Option<Role>, reach: Reach, open_reading: bool, is_local: bool) -> bool {
    match (action, role) {
        (Action::Write, role) => role.is_some_and(Role::may_upload),
        (Action::Read, Some(_)) => true,
        (Action::Read, None) => open_reading || (reach == Reach::ThisComputer && is_local),
    }
}

pub fn check(shared: &Shared, call: &Call, user: Option<&User>, action: Action) -> Result<(), Refusal> {
    let options = &shared.options;
    if is_allowed(action, user.map(|user| user.role), options.reach, options.open_reading, call.is_local()) {
        return Ok(());
    }
    Err(match user {
        Some(_) => Refusal::new(StatusCode::FORBIDDEN, "You may read this world, not change it"),
        None => not_authenticated(),
    })
}

fn not_authenticated() -> Refusal {
    Refusal::new(StatusCode::UNAUTHORIZED, "Couldn't authenticate you")
}

/// Nothing is encrypted on the way: over the internet, no program may send a password or have a key in its addresses.
fn only_oauth(shared: &Shared) -> bool {
    shared.options.reach == Reach::Internet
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
        if only_oauth(shared) {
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
    if only_oauth(shared) {
        return Err(Refusal::new(StatusCode::UNAUTHORIZED, "This world is open to the internet: log in with OAuth 2.0, not with a password"));
    }
    // a browser adds the password it remembers to what any site asks it to send
    if !scheme.eq_ignore_ascii_case("basic") || call.is_foreign() {
        return Err(not_authenticated());
    }
    let decoded = BASE64_STANDARD.decode(credentials).ok().and_then(|bytes| String::from_utf8(bytes).ok()).ok_or_else(not_authenticated)?;
    let (name, password) = decoded.split_once(':').ok_or_else(not_authenticated)?;
    shared.passwords.check(db, name, Given::Password(password), call).map(Some).map_err(|e| match e {
        LoginError::Wrong => not_authenticated(),
        LoginError::Wait(seconds) => Refusal { wait: Some(seconds), ..Refusal::new(StatusCode::TOO_MANY_REQUESTS, format!("Too many wrong passwords: try again in {seconds} seconds")) },
        LoginError::Store(e) => e.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_do_what() {
        use Action::*;
        use Reach::*;
        let (owner, editor, viewer) = (Some(Role::Owner), Some(Role::Editor), Some(Role::Viewer));
        // action, role, reach, open reading, local, allowed
        let table = [
            (Read, None, ThisComputer, false, true, true),
            // another site's page, a relay, a name made to lead here
            (Read, None, ThisComputer, false, false, false),
            (Read, viewer, ThisComputer, false, false, true),
            (Read, None, Network, false, false, false),
            (Read, None, Network, false, true, false),
            (Read, None, Network, true, false, true),
            (Read, None, Internet, false, true, false),
            (Write, None, Internet, true, true, false),
            (Read, viewer, Network, false, false, true),
            (Write, None, ThisComputer, false, true, false),
            (Write, None, Network, true, true, false),
            (Write, viewer, ThisComputer, true, true, false),
            (Write, editor, Network, false, false, true),
            (Write, owner, Network, false, false, true),
        ];
        for (action, role, reach, open_reading, is_local, allowed) in table {
            assert_eq!(is_allowed(action, role, reach, open_reading, is_local), allowed, "{action:?} {role:?} {reach:?} open={open_reading} local={is_local}");
        }
    }
}
