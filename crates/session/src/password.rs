//! Everyone changes their own password. It needs no right, so it is neither a question nor a change.
//!
//! The host gives a `PasswordOffer`, the window answers with a `NewPassword`, and neither password is in them. The window makes the
//! new salt and the new stored key by itself, hides that key, and proves that it knows the old password over all that was exchanged:
//! nothing of it can be altered, and a stolen token is not enough.
//!
//! What hides the key comes from the old stored key and from a secret agreed for this change alone (X25519). With the old stored key
//! alone, whoever knew the old password and listened would have read the new key, then made the new login their own at its next use:
//! those are the people a password is changed for.

use crate::failures::{Failures, Source, WrongPassword};
use crate::host::{Host, Identity, Person};
use crate::local::{Asked, Local};
use crate::right::Refusal;
use crate::scram::{self, Key, KnownPassword, Salt, MIN_PASSWORD};
use crate::tickets::Tickets;
use crate::lock;
use aws_lc_rs::agreement::{agree, PrivateKey, UnparsedPublicKey, X25519};
use i18n::tr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Of the token that a guest's window gets with its new password. As those of other programs, see `server::login::PROGRAM_PURPOSE`.
pub const WINDOW_PURPOSE: &str = "oauth:landleft";

/// Two passwords to hash and two journeys.
const OFFER_TIME: Duration = Duration::from_secs(60);

/// What the host gives to whoever wants to change their password.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PasswordOffer {
    /// Works once, for this window only, for a short time.
    pub number: String,
    /// Made for this change alone.
    pub host_key: Key,
    /// Of the password there is. None: there is none yet, and none is asked for.
    pub salt: Option<Salt>,
}

/// What the window makes of the old and the new password.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NewPassword {
    pub number: String,
    /// Made for this change alone.
    pub window_key: Key,
    pub salt: Salt,
    /// The new stored key, that only the host can read.
    pub hidden_key: Key,
    /// That the old password is known, about all the rest.
    pub proof: Key,
}

/// What each HMAC of the old stored key is for. No number of a login page begins like this, whose proof uses the same key: neither
/// proof can be taken for the other.
const FOR_KEY: &[u8] = b"landleft new password: key\n";
const FOR_PROOF: &[u8] = b"landleft new password: proof\n";

/// In place of the keys of a password that does not exist.
const NO_PASSWORD: Key = [0; 32];

fn new_keys() -> Option<(PrivateKey, Key)> {
    let private_key = PrivateKey::generate(&X25519).ok()?;
    let public_key: Key = private_key.compute_public_key().ok()?.as_ref().try_into().ok()?;
    Some((private_key, public_key))
}

/// What hides the new stored key, on both sides. None: the key of the other side is not one.
fn mask(old_key: &Key, number: &str, my_key: &PrivateKey, their_key: &Key) -> Option<Key> {
    let hide = |secret: &[u8]| Ok(scram::sign(old_key, &[FOR_KEY, number.as_bytes(), b"\n", secret].concat()));
    agree(my_key, UnparsedPublicKey::new(&X25519, their_key), (), hide).ok()
}

/// What the proof is about.
fn message(host_key: &Key, new: &NewPassword) -> Vec<u8> {
    [FOR_PROOF, new.number.as_bytes(), b"\n", host_key, &new.window_key, &new.salt, &new.hidden_key].concat()
}

fn failed() -> Refusal {
    Refusal::Failed(tr!("an unexpected error").into())
}

/// The window's side. `old`: not looked at when there is none yet. Takes a moment.
pub fn new_password(offer: &PasswordOffer, old: &str, new: &str) -> Result<NewPassword, Refusal> {
    // the host cannot see it
    if new.chars().count() < MIN_PASSWORD {
        return Err(Refusal::Failed(tr!("a password needs at least {count} characters", count = MIN_PASSWORD)));
    }
    let old = offer.salt.map(|salt| KnownPassword::new(old, &salt));
    let old_key = old.as_ref().map_or(NO_PASSWORD, |old| old.stored_key);
    let salt = scram::new_salt();
    let new_key = KnownPassword::new(new, &salt).stored_key;
    let (my_key, window_key) = new_keys().ok_or_else(failed)?;
    let hidden_key = scram::xor(&new_key, &mask(&old_key, &offer.number, &my_key, &offer.host_key).ok_or_else(failed)?);
    let mut answer = NewPassword { number: offer.number.clone(), window_key, salt, hidden_key, proof: NO_PASSWORD };
    if let Some(old) = old {
        answer.proof = old.prove(&message(&offer.host_key, &answer));
    }
    Ok(answer)
}

struct Offered {
    person: Person,
    user: i64,
    /// Its hash then.
    password: Option<String>,
    my_key: PrivateKey,
    host_key: Key,
}

/// What the session of a world remembers between the two messages.
pub(crate) struct Passwords {
    offers: Tickets<Offered>,
    failures: Mutex<Failures>,
}

impl Passwords {
    pub(crate) fn new() -> Passwords {
        Passwords { offers: Tickets::new(OFFER_TIME), failures: Mutex::default() }
    }
}

impl Host {
    /// The first message.
    pub fn offer_password(&self, person: &Person) -> Result<PasswordOffer, Refusal> {
        let users = self.world.read()?.users()?;
        let user = person.account(&users).ok_or(Refusal::NoAccount)?;
        let salt = match &user.password {
            Some(hash) => Some(parts(hash)?.0),
            // whoever has the file needs no proof; a stolen token must not become a password
            None if person.identity == Identity::Here => None,
            None => return Err(Refusal::NotFromAfar),
        };
        let (my_key, host_key) = new_keys().ok_or_else(failed)?;
        let offered = Offered { person: *person, user: user.id, password: user.password.clone(), my_key, host_key };
        Ok(PasswordOffer { number: self.passwords.offers.issue(offered), host_key, salt })
    }

    /// The second. Logs out every program of this person. For a guest, the new token of their window.
    pub fn change_password(&self, person: &Person, new: &NewPassword) -> Result<Option<String>, Refusal> {
        let offered = self.passwords.offers.take(&new.number).filter(|offered| offered.person == *person).ok_or(Refusal::Expired)?;
        let old_key = match &offered.password {
            None => NO_PASSWORD,
            Some(hash) => {
                let old_key = parts(hash)?.1;
                let is_known = || scram::is_proof(&new.proof, &message(&offered.host_key, new), &old_key).then_some(());
                lock(&self.passwords.failures).attempt(&[Source::Account(offered.user)], Instant::now(), is_known)?;
                old_key
            }
        };
        let new_key = scram::xor(&new.hidden_key, &mask(&old_key, &new.number, &offered.my_key, &new.window_key).ok_or_else(failed)?);
        let token = (person.identity != Identity::Here).then(scram::new_secret);
        let mut edit = self.world.write()?;
        let user = edit.user(offered.user)?.filter(|user| !user.disabled).ok_or(Refusal::NoAccount)?;
        // another change came first: what was proved is no longer the password
        if user.password != offered.password {
            return Err(Refusal::Expired);
        }
        edit.set_password(user.id, Some(&scram::hash_text(&new.salt, &new_key)))?;
        if let Some(token) = &token {
            edit.add_token(&scram::hash_secret(token), user.id, WINDOW_PURPOSE)?;
        }
        edit.commit()?;
        if let Err(e) = self.read_accounts() {
            log::error!("reading the accounts again: {e}");
        }
        Ok(token)
    }
}

fn parts(hash: &str) -> Result<(Salt, Key), Refusal> {
    scram::hash_parts(hash).ok_or_else(|| store::Error::Damaged("password".into()).into())
}

impl From<WrongPassword> for Refusal {
    fn from(why: WrongPassword) -> Refusal {
        Refusal::WrongPassword(why)
    }
}

impl Local {
    /// Whether the old one will be needed. Never waits.
    pub fn has_password(&self) -> Asked<bool> {
        self.start_question(|host, person| {
            let users = host.world.read()?.users()?;
            Ok(person.account(&users).ok_or(Refusal::NoAccount)?.password.is_some())
        })
    }

    /// Never waits. `old`: not looked at when there is none yet. The answer is that of `Host::change_password`.
    pub fn change_password(&self, old: String, new: String) -> Asked<Option<String>> {
        self.start_question(move |host, person| {
            let offer = host.offer_password(person)?;
            host.change_password(person, &new_password(&offer, &old, &new)?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use store::{Base, NewUser, NewWorld, Role, World};

    const OLD: &str = "correct horse";
    const NEW: &str = "battery staple";

    /// With alice, whose password is `OLD`, and the owner, who has none.
    fn new_session() -> (tempfile::TempDir, Arc<Host>, Person) {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let alice = edit.add_user(&NewUser { name: "alice", role: Role::Editor, password: Some(&scram::hash_password(OLD)) }).unwrap();
        edit.add_token(b"rosm", alice, "oauth:rosm").unwrap();
        edit.commit().unwrap();
        (directory, Host::open(Arc::new(world)).unwrap(), Person { identity: Identity::Account(alice), window: 7 })
    }

    fn hash_of(host: &Host, name: &str) -> Option<String> {
        host.world.read().unwrap().user_named(name).unwrap().unwrap().password
    }

    fn opens(host: &Host, name: &str, password: &str) -> bool {
        let (salt, stored_key) = scram::hash_parts(&hash_of(host, name).unwrap()).unwrap();
        KnownPassword::new(password, &salt).stored_key == stored_key
    }

    fn contains(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|window| window == part)
    }

    #[test]
    fn a_password_changes_and_nobody_can_read_it() {
        let (_directory, host, alice) = new_session();
        let old_key = scram::hash_parts(&hash_of(&host, "alice").unwrap()).unwrap().1;
        let offer = host.offer_password(&alice).unwrap();
        let new = new_password(&offer, OLD, NEW).unwrap();
        let token = host.change_password(&alice, &new).unwrap().expect("a guest's window stays logged in");
        assert!(opens(&host, "alice", NEW) && !opens(&host, "alice", OLD));
        let db = host.world.read().unwrap();
        assert!(db.token(b"rosm").unwrap().is_none(), "the other programs are logged out");
        let kept = db.token(&scram::hash_secret(&token)).unwrap().unwrap();
        assert_eq!((Identity::Account(kept.user.id), kept.purpose.as_str()), (alice.identity, WINDOW_PURPOSE));

        let new_key = scram::hash_parts(&hash_of(&host, "alice").unwrap()).unwrap().1;
        let sent = [offer.number.as_bytes(), &offer.host_key, &offer.salt.unwrap(), new.number.as_bytes(), &new.window_key, &new.salt, &new.hidden_key, &new.proof, token.as_bytes()].concat();
        for secret in [OLD.as_bytes(), NEW.as_bytes(), &old_key, &new_key] {
            assert!(!contains(&sent, secret));
        }
        // someone who listened and knows the old password: hiding the key with the old one alone would give it to them
        let guess = scram::sign(&old_key, &[FOR_KEY, offer.number.as_bytes(), b"\n"].concat());
        assert_ne!(scram::xor(&new.hidden_key, &guess), new_key);

        // sent again, as it was or with a number of its own
        assert_eq!(host.change_password(&alice, &new), Err(Refusal::Expired));
        let again = NewPassword { number: host.offer_password(&alice).unwrap().number, ..new };
        assert_eq!(host.change_password(&alice, &again), Err(Refusal::WrongPassword(WrongPassword::Wrong)));
        assert!(opens(&host, "alice", NEW));
    }

    #[test]
    fn nothing_can_be_altered_nor_used_by_another() {
        let (_directory, host, alice) = new_session();
        let before = hash_of(&host, "alice");
        let alterations: [fn(&mut NewPassword); 4] = [|new| new.salt[0] ^= 1, |new| new.hidden_key[31] ^= 1, |new| new.window_key[0] ^= 1, |new| new.proof[0] ^= 1];
        for alter in alterations {
            let mut new = new_password(&host.offer_password(&alice).unwrap(), OLD, NEW).unwrap();
            alter(&mut new);
            assert_eq!(host.change_password(&alice, &new), Err(Refusal::WrongPassword(WrongPassword::Wrong)));
        }
        // the key of the host replaced on its way
        let offer = PasswordOffer { host_key: new_keys().unwrap().1, ..host.offer_password(&alice).unwrap() };
        assert_eq!(host.change_password(&alice, &new_password(&offer, OLD, NEW).unwrap()), Err(Refusal::WrongPassword(WrongPassword::Wrong)));
        // the number of another window, then of another person
        for other in [Person { window: 8, ..alice }, Person { identity: Identity::Here, ..alice }] {
            let new = new_password(&host.offer_password(&alice).unwrap(), OLD, NEW).unwrap();
            assert_eq!(host.change_password(&other, &new), Err(Refusal::Expired));
        }
        assert_eq!(hash_of(&host, "alice"), before);
    }

    #[test]
    fn wrong_passwords_wait() {
        let (_directory, host, alice) = new_session();
        // made before: hashing takes as long as the first wait
        let right = new_password(&host.offer_password(&alice).unwrap(), OLD, NEW).unwrap();
        let wrong = new_password(&host.offer_password(&alice).unwrap(), "wrong horse", NEW).unwrap();
        let send = |new: &NewPassword| host.change_password(&alice, &NewPassword { number: host.offer_password(&alice).unwrap().number, ..new.clone() });
        for _ in 0..5 {
            assert_eq!(send(&wrong), Err(Refusal::WrongPassword(WrongPassword::Wrong)));
        }
        assert!(matches!(host.change_password(&alice, &right), Err(Refusal::WrongPassword(WrongPassword::Wait(_)))), "not even looked at");
        assert!(opens(&host, "alice", OLD));
    }

    #[test]
    fn of_two_changes_that_cross_the_first_wins() {
        let (_directory, host, alice) = new_session();
        let elsewhere = Person { window: 8, ..alice };
        let (first, second) = (host.offer_password(&alice).unwrap(), host.offer_password(&elsewhere).unwrap());
        host.change_password(&alice, &new_password(&first, OLD, NEW).unwrap()).unwrap();
        assert_eq!(host.change_password(&elsewhere, &new_password(&second, OLD, "something else").unwrap()), Err(Refusal::Expired));
        assert!(opens(&host, "alice", NEW));
    }

    #[test]
    fn only_the_owner_at_home_starts_without_a_password() {
        let (_directory, host, _) = new_session();
        assert_eq!(host.offer_password(&Person { identity: Identity::Account(1), window: 7 }), Err(Refusal::NotFromAfar), "a token is not enough");
        let owner = host.join(Identity::Here, || ());
        assert_eq!(owner.has_password().wait(), Ok(false));
        assert!(matches!(owner.change_password(String::new(), "short".into()).wait(), Err(Refusal::Failed(_))));
        assert_eq!(owner.change_password(String::new(), OLD.into()).wait(), Ok(None));
        assert_eq!(owner.has_password().wait(), Ok(true));
        assert_eq!(owner.change_password(String::new(), NEW.into()).wait(), Err(Refusal::WrongPassword(WrongPassword::Wrong)));
        assert_eq!(owner.change_password(OLD.into(), NEW.into()).wait(), Ok(None));
        assert!(opens(&host, "mvan", NEW));
    }
}
