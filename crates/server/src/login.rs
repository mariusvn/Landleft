//! Passwords, and the secrets given to programs. The world file only holds hashes of them.

use crate::request::Call;
use aws_lc_rs::{hmac, pbkdf2};
use base64::prelude::*;
use i18n::tr;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use store::{Db, NewUser, Role, User, World};

/// Purposes of tokens in the world file.
pub const ADDRESS_PURPOSE: &str = "address";
/// Followed by the program's name.
pub const PROGRAM_PURPOSE: &str = "oauth:";

/// Characters. Guessing is slowed down, not stopped.
pub const MIN_PASSWORD: usize = 8;

/// What a guess costs to whoever stole the world file or listened to a login; one second or so in the page of a browser.
pub const ROUNDS: u32 = 600_000;
/// Then the salt and the stored key, in base 64.
const FORMAT: &str = "scram-sha-256$600000$";

/// Wrong passwords accepted before making the next ones wait. More for a name: anyone can type someone else's.
const FREE_FAILURES_OF_ADDRESS: u32 = 5;
const FREE_FAILURES_OF_NAME: u32 = 20;
const LONGEST_WAIT: u64 = 60;
const FAILURES_FORGOTTEN: Duration = Duration::from_secs(15 * 60);
/// Names and addresses are chosen by whoever attacks: what is kept about them must not grow for ever.
const MOST_SOURCES: usize = 10_000;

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

// Passwords are kept as SCRAM-SHA-256 does (RFC 5802), so that the login page can prove that it knows one without sending
// it: neither what it sends nor what the world file holds is enough to log in again.

fn sign(key: &[u8], message: &[u8]) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), message)
}

fn client_key(password: &str, salt: &[u8], rounds: u32) -> hmac::Tag {
    let mut salted = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(rounds).expect("not zero"), salt, password.as_bytes(), &mut salted);
    sign(&salted, b"Client Key")
}

fn hash_password(password: &str) -> String {
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).expect("the system gives random numbers");
    let stored_key = Sha256::digest(client_key(password, &salt, ROUNDS));
    format!("{FORMAT}{}${}", BASE64_STANDARD.encode(salt), BASE64_STANDARD.encode(stored_key))
}

/// The salt and the stored key. None: not a hash of ours.
fn parts(hash: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let (salt, stored_key) = hash.strip_prefix(FORMAT)?.split_once('$')?;
    Some((BASE64_STANDARD.decode(salt).ok()?, BASE64_STANDARD.decode(stored_key).ok()?))
}

/// Whether the login page knew the password of this hash: SCRAM's proof, and the message it is about. A message must never
/// be accepted twice.
fn is_proof(proof: &str, message: &str, hash: &str) -> bool {
    let Some((_, stored_key)) = parts(hash) else { return false };
    let Some(proof) = BASE64_STANDARD.decode(proof).ok().filter(|proof| proof.len() == 32) else { return false };
    let key: Vec<u8> = proof.iter().zip(sign(&stored_key, message.as_bytes()).as_ref()).map(|(a, b)| a ^ b).collect();
    Sha256::digest(key).as_slice() == stored_key
}

/// Also logs out every program of this user, and takes back their personal addresses.
pub fn set_password(world: &World, user: i64, password: &str) -> Result<(), PasswordError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(PasswordError::TooShort);
    }
    // hashed first: it takes longer than writing, and only one can write
    let hash = hash_password(password);
    let mut edit = world.write()?;
    edit.set_password(user, Some(&hash))?;
    Ok(edit.commit()?)
}

pub fn add_user(world: &World, name: &str, role: Role, password: &str) -> Result<(), PasswordError> {
    let name = name.trim();
    // editors send "name:password"
    if name.is_empty() || name.contains(|c: char| c == ':' || c.is_control()) {
        return Err(PasswordError::BadName);
    }
    if password.chars().count() < MIN_PASSWORD {
        return Err(PasswordError::TooShort);
    }
    let hash = hash_password(password);
    let mut edit = world.write()?;
    edit.add_user(&NewUser { name, role, password: Some(&hash) })?;
    Ok(edit.commit()?)
}

/// 256 random bits, fit for an address.
pub fn new_secret() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system gives random numbers");
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

/// Enough for secrets nobody can guess; passwords need more.
pub fn hash_secret(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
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
    Wrong,
    /// Seconds.
    Wait(u64),
    Store(store::Error),
}

impl From<store::Error> for LoginError {
    fn from(e: store::Error) -> LoginError {
        LoginError::Store(e)
    }
}

/// Where wrong passwords come from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Source {
    Address(IpAddr),
    Name(String),
}

impl Source {
    fn free_failures(&self) -> u32 {
        match self {
            Source::Address(_) => FREE_FAILURES_OF_ADDRESS,
            Source::Name(_) => FREE_FAILURES_OF_NAME,
        }
    }
}

#[derive(Default)]
struct Failures(HashMap<Source, (u32, Instant)>);

impl Failures {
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Checks passwords, and slows the wrong ones down.
pub struct Passwords {
    /// Makes the salts of names that do not exist.
    secret: String,
    /// Held during a check: one at a time, so that sending many at once does not go around the count.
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
        let salt = user.and_then(|user| parts(user.password.as_deref()?)).map(|(salt, _)| salt);
        Ok(BASE64_STANDARD.encode(salt.unwrap_or_else(|| hash_secret(&format!("{}\n{}", self.secret, name.to_ascii_lowercase()))[..16].to_vec())))
    }

    pub fn check(&self, db: &Db, name: &str, proof: &str, message: &str, call: &Call) -> Result<User, LoginError> {
        self.check_at(db, name, proof, message, call.peer, Instant::now())
    }

    fn check_at(&self, db: &Db, name: &str, proof: &str, message: &str, peer: IpAddr, now: Instant) -> Result<User, LoginError> {
        let user = db.user_named(name)?.filter(|user| !user.disabled);
        let mut failures = lock(&self.failures);
        let sources = [Source::Address(network_of(peer)), Source::Name(name.to_lowercase())];
        let wait = sources.iter().map(|source| failures.wait(source, now)).max().unwrap_or_default();
        if !wait.is_zero() {
            return Err(LoginError::Wait(wait.as_secs() + 1));
        }
        match user.filter(|user| user.password.as_deref().is_some_and(|hash| is_proof(proof, message, hash))) {
            Some(user) => {
                for source in &sources {
                    failures.0.remove(source);
                }
                Ok(user)
            }
            None => {
                for source in sources {
                    failures.add(source, now);
                }
                Err(LoginError::Wrong)
            }
        }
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
    use store::{Base, NewWorld};

    fn new_world() -> (tempfile::TempDir, World, i64) {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("test.landleft"), &NewWorld { name: "test", base: Base::Ocean, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let alice = edit.add_user(&NewUser { name: "alice", role: Role::Editor, password: None }).unwrap();
        edit.commit().unwrap();
        (directory, world, alice)
    }

    #[test]
    fn proofs_are_those_of_the_standard() {
        // the example of RFC 7677
        let message = "n=user,r=rOprNGfwEbeRWgbNEkqO,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096,c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        let salt = "W22ZaJ0SNY7soEsUEjb6gQ==";
        let stored_key = Sha256::digest(client_key("pencil", &BASE64_STANDARD.decode(salt).unwrap(), 4096));
        let hash = format!("{FORMAT}{salt}${}", BASE64_STANDARD.encode(stored_key));
        let given = |proof, message| is_proof(proof, message, &hash);
        let proof = "dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=";
        assert!(given(proof, message));
        assert!(!given(proof, "another message") && !given("", message) && !given("dHzb", message));
        assert!(FORMAT.contains(&format!("${ROUNDS}$")));
    }

    /// What the login page makes of this password, for the message "page".
    fn proof(world: &World, name: &str, password: &str) -> String {
        let user = world.read().unwrap().user_named(name).unwrap().unwrap();
        let (salt, stored_key) = parts(user.password.as_deref().unwrap()).unwrap();
        let (key, signature) = (client_key(password, &salt, ROUNDS), sign(&stored_key, b"page"));
        BASE64_STANDARD.encode(key.as_ref().iter().zip(signature.as_ref()).map(|(a, b)| a ^ b).collect::<Vec<u8>>())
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
        for _ in 0..FREE_FAILURES_OF_ADDRESS {
            assert!(matches!(try_from(address(1), &wrong, start), Err(LoginError::Wrong)));
        }
        assert!(matches!(try_from(address(1), &right, start), Err(LoginError::Wait(_))), "not even looked at");
        assert!(matches!(passwords.check_at(&db, "nobody", "x", "page", address(1), start), Err(LoginError::Wait(_))), "whatever the name");
        // the wait gets longer each time
        assert!(matches!(try_from(address(1), &wrong, at(2)), Err(LoginError::Wrong)));
        assert!(matches!(try_from(address(1), &wrong, at(3)), Err(LoginError::Wait(_))));
        // a new address for each try: the name is what counts
        for last in 10..10 + (FREE_FAILURES_OF_NAME - FREE_FAILURES_OF_ADDRESS - 1) as u8 {
            assert!(matches!(try_from(address(last), &wrong, at(3)), Err(LoginError::Wrong)));
        }
        assert!(matches!(try_from(address(99), &right, at(3)), Err(LoginError::Wait(_))));
        assert_eq!(try_from(address(99), &right, at(10)).unwrap().id, alice);
        assert!(matches!(try_from(address(99), &wrong, at(10)), Err(LoginError::Wrong)), "forgiven");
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
        assert!(matches!(check("alice", &new), Err(LoginError::Wrong)));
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
