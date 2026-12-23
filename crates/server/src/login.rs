//! Passwords, and the secrets given to programs. The world file only holds hashes of them.

use crate::request::Call;
use base64::prelude::*;
use i18n::tr;
use session::scram::{self, hash_password, Key};
use session::{Failures, Source, WrongPassword};
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use store::{Db, NewUser, Role, User, World};

pub use session::scram::{hash_secret, new_secret, MIN_PASSWORD, ROUNDS};

/// Purposes of tokens in the world file.
pub const ADDRESS_PURPOSE: &str = "address";
/// Followed by the program's name.
pub const PROGRAM_PURPOSE: &str = "oauth:";

#[derive(Debug)]
pub enum PasswordError {
    TooShort,
    /// Empty, or with a character that cannot be sent with a password.
    BadName,
    Store(store::Error),
}

impl std::fmt::Display for PasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PasswordError::TooShort => f.write_str(&tr!("a password needs at least {count} characters", count = MIN_PASSWORD)),
            PasswordError::BadName => f.write_str(tr!("a name needs a few characters, and no colon")),
            PasswordError::Store(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PasswordError {}

impl From<store::Error> for PasswordError {
    fn from(e: store::Error) -> PasswordError {
        PasswordError::Store(e)
    }
}

/// What the world file keeps of a password someone chose. Takes a moment.
pub fn hash_new_password(password: &str) -> Result<String, PasswordError> {
    if password.chars().count() < MIN_PASSWORD { Err(PasswordError::TooShort) } else { Ok(hash_password(password)) }
}

/// The name of a new account, as it is kept.
pub fn check_name(name: &str) -> Result<&str, PasswordError> {
    let name = name.trim();
    // editors send "name:password"
    if name.is_empty() || name.contains(|c: char| c == ':' || c.is_control()) { Err(PasswordError::BadName) } else { Ok(name) }
}

/// Also logs out every program of this user, and takes back their personal addresses.
pub fn set_password(world: &World, user: i64, password: &str) -> Result<(), PasswordError> {
    // hashed first: it takes longer than writing, and only one can write
    let hash = hash_new_password(password)?;
    let mut edit = world.write()?;
    edit.set_password(user, Some(&hash))?;
    Ok(edit.commit()?)
}

pub fn add_user(world: &World, name: &str, role: Role, password: &str) -> Result<(), PasswordError> {
    let (name, hash) = (check_name(name)?, hash_new_password(password)?);
    let mut edit = world.write()?;
    edit.add_user(&NewUser { name, role, password: Some(&hash) })?;
    Ok(edit.commit()?)
}

/// A key for a personal address, `http://host:port/k/<key>/api`: whoever has the address acts as this user. It cannot be
/// read again later, since only its hash is kept.
pub fn create_key(world: &World, user: i64) -> store::Result<String> {
    let key = new_secret();
    let mut edit = world.write()?;
    edit.add_token(&hash_secret(&key), user, ADDRESS_PURPOSE)?;
    edit.commit()?;
    Ok(key)
}

/// Whether a key still opens the world, as this user.
pub fn is_key_of(db: &store::Db, key: &str, user: i64) -> store::Result<bool> {
    Ok(db.token(&hash_secret(key))?.is_some_and(|token| token.user.id == user && token.purpose == ADDRESS_PURPOSE))
}

pub fn take_back_key(world: &World, key: &str) -> store::Result<()> {
    let mut edit = world.write()?;
    edit.remove_token(&hash_secret(key))?;
    edit.commit()
}

/// Logs out every program of this user and takes back their personal addresses. The password stays.
pub fn disconnect(world: &World, user: i64) -> store::Result<()> {
    let mut edit = world.write()?;
    for (hash, _purpose, _created) in edit.tokens_of(user)? {
        edit.remove_token(&hash)?;
    }
    edit.commit()
}

/// The owner of a new world, who has no password yet: no other user may do without one.
pub fn needs_no_password(user: &User) -> bool {
    user.role == Role::Owner && user.password.is_none() && !user.disabled
}

#[derive(Debug)]
pub enum LoginError {
    Password(WrongPassword),
    Store(store::Error),
}

impl From<WrongPassword> for LoginError {
    fn from(why: WrongPassword) -> LoginError {
        LoginError::Password(why)
    }
}

impl From<store::Error> for LoginError {
    fn from(e: store::Error) -> LoginError {
        LoginError::Store(e)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Checks passwords, and slows the wrong ones down.
pub struct Passwords {
    /// Makes the salts of names that do not exist.
    secret: String,
    failures: Mutex<Failures>,
}

impl Passwords {
    pub fn new() -> Passwords {
        Passwords { secret: new_secret(), failures: Mutex::default() }
    }

    /// The salt the login page needs for this name, in base 64. A name that does not exist gets one too, always the same.
    // shortcut: until the server restarts, which shows whoever asked before and after that the name is unknown
    pub fn salt_for(&self, db: &Db, name: &str) -> store::Result<String> {
        let user = db.user_named(name)?.filter(|user| !user.disabled);
        let salt = user.and_then(|user| scram::hash_parts(user.password.as_deref()?)).map(|(salt, _)| salt.to_vec());
        Ok(BASE64_STANDARD.encode(salt.unwrap_or_else(|| hash_secret(&format!("{}\n{}", self.secret, name.to_ascii_lowercase()))[..16].to_vec())))
    }

    pub fn check(&self, db: &Db, name: &str, proof: &str, message: &str, call: &Call) -> Result<User, LoginError> {
        self.check_at(db, name, proof, message, call.peer, Instant::now())
    }

    fn check_at(&self, db: &Db, name: &str, proof: &str, message: &str, peer: IpAddr, now: Instant) -> Result<User, LoginError> {
        let user = db.user_named(name)?.filter(|user| !user.disabled);
        let sources = [Source::Address(network_of(peer)), Source::Name(name.to_lowercase())];
        let proof: Option<Key> = BASE64_STANDARD.decode(proof).ok().and_then(|proof| proof.try_into().ok());
        let is_known = |user: &User| {
            let stored_key = user.password.as_deref().and_then(scram::hash_parts).map(|(_, stored_key)| stored_key);
            proof.zip(stored_key).is_some_and(|(proof, stored_key)| scram::is_proof(&proof, message.as_bytes(), &stored_key))
        };
        Ok(lock(&self.failures).attempt(&sources, now, || user.filter(is_known))?)
    }
}

/// One subscriber has as many IPv6 addresses as they like, all in the same /64 network.
fn network_of(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => IpAddr::V6((v6.to_bits() >> 64 << 64).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use store::{Base, NewWorld};

    fn new_world() -> (tempfile::TempDir, World, i64) {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "test", base: Base::Ocean, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let alice = edit.add_user(&NewUser { name: "alice", role: Role::Editor, password: None }).unwrap();
        edit.commit().unwrap();
        (directory, world, alice)
    }

    /// What the login page makes of this password, for the message "page".
    fn proof(world: &World, name: &str, password: &str) -> String {
        let user = world.read().unwrap().user_named(name).unwrap().unwrap();
        let (salt, _) = scram::hash_parts(user.password.as_deref().unwrap()).unwrap();
        BASE64_STANDARD.encode(scram::KnownPassword::new(password, &salt).prove(b"page"))
    }

    #[test]
    fn failures_are_slowed_down_by_address_and_by_name() {
        let (_directory, world, alice) = new_world();
        set_password(&world, alice, "correct horse").unwrap();
        let (right, wrong) = (proof(&world, "alice", "correct horse"), proof(&world, "alice", "wrong"));
        let passwords = Passwords::new();
        let db = world.read().unwrap();
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let address = |last: u8| IpAddr::from([192, 168, 1, last]);
        let try_from = |peer: IpAddr, proof: &str, now: Instant| passwords.check_at(&db, "Alice", proof, "page", peer, now);
        for _ in 0..5 {
            assert!(matches!(try_from(address(1), &wrong, start), Err(LoginError::Password(WrongPassword::Wrong))));
        }
        assert!(matches!(try_from(address(1), &right, start), Err(LoginError::Password(WrongPassword::Wait(_)))), "not even looked at");
        assert!(matches!(passwords.check_at(&db, "nobody", "x", "page", address(1), start), Err(LoginError::Password(WrongPassword::Wait(_)))), "whatever the name");
        // the wait gets longer each time
        assert!(matches!(try_from(address(1), &wrong, at(2)), Err(LoginError::Password(WrongPassword::Wrong))));
        assert!(matches!(try_from(address(1), &wrong, at(3)), Err(LoginError::Password(WrongPassword::Wait(_)))));
        // a new address for each try: the name is what counts
        for last in 10..10 + 20 - 5 - 1 {
            assert!(matches!(try_from(address(last), &wrong, at(3)), Err(LoginError::Password(WrongPassword::Wrong))));
        }
        assert!(matches!(try_from(address(99), &right, at(3)), Err(LoginError::Password(WrongPassword::Wait(_)))));
        assert_eq!(try_from(address(99), &right, at(10)).unwrap().id, alice);
        assert!(matches!(try_from(address(99), &wrong, at(10)), Err(LoginError::Password(WrongPassword::Wrong))), "forgiven");
    }

    #[test]
    fn a_password_opens_until_it_changes() {
        let (_directory, world, alice) = new_world();
        assert!(matches!(set_password(&world, alice, ""), Err(PasswordError::TooShort)));
        let passwords = Passwords::new();
        let check = |name: &str, proof: &str| passwords.check_at(&world.read().unwrap(), name, proof, "page", IpAddr::from([10, 0, 0, 1]), Instant::now());
        assert!(check("mvan", "").is_err() && check("alice", "").is_err(), "no password was set");
        set_password(&world, alice, "correct horse").unwrap();
        let old = proof(&world, "alice", "correct horse");
        assert!(check("alice", &old).is_ok());
        set_password(&world, alice, "battery staple").unwrap();
        let new = proof(&world, "alice", "battery staple");
        assert!(check("alice", &old).is_err() && check("alice", &new).is_ok());
        let mut edit = world.write().unwrap();
        edit.set_disabled(alice, true).unwrap();
        edit.commit().unwrap();
        assert!(matches!(check("alice", &new), Err(LoginError::Password(WrongPassword::Wrong))));
    }

    #[test]
    fn accounts_are_added_and_an_owner_stays() {
        let (_directory, world, alice) = new_world();
        add_user(&world, " tomas ", Role::Viewer, "correct horse").unwrap();
        for (name, password) in [("", "correct horse"), ("a:b", "correct horse"), ("iris", "short"), ("Tomas", "correct horse")] {
            assert!(add_user(&world, name, Role::Editor, password).is_err(), "{name}");
        }
        let passwords = Passwords::new();
        let tomas = passwords.check_at(&world.read().unwrap(), "tomas", &proof(&world, "tomas", "correct horse"), "page", IpAddr::from([10, 0, 0, 1]), Instant::now()).unwrap();
        assert_eq!(tomas.role, Role::Viewer);
        let change = |change: &dyn Fn(&mut store::Edit) -> store::Result<()>| {
            let mut edit = world.write()?;
            change(&mut edit)?;
            edit.commit()
        };
        assert!(matches!(change(&|edit| edit.set_role(1, Role::Editor)), Err(store::Error::LastOwner)));
        assert!(matches!(change(&|edit| edit.set_disabled(1, true)), Err(store::Error::LastOwner)));
        change(&|edit| edit.set_role(alice, Role::Owner)).unwrap();
        change(&|edit| edit.set_disabled(1, true)).unwrap();
        assert!(change(&|edit| edit.set_disabled(alice, true)).is_err(), "a disabled owner does not count");
        let users = world.read().unwrap().users().unwrap();
        assert_eq!(users.iter().map(|user| (user.role, user.disabled)).collect::<Vec<_>>(), [(Role::Owner, true), (Role::Owner, false), (Role::Viewer, false)]);
    }
}
