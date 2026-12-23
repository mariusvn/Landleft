//! Passwords as the world file keeps them, and what proves that one is known: SCRAM-SHA-256 (RFC 5802). Neither a proof nor what
//! the world file holds is enough to log in again. Here rather than in the server: a guest's window needs it too.

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::{hmac, pbkdf2};
use base64::prelude::*;
use sha2::{Digest, Sha256};
use std::num::NonZeroU32;

/// Characters. Guessing is slowed down, not stopped.
pub const MIN_PASSWORD: usize = 8;

/// What a guess costs to whoever stole the world file or listened to a login; one second or so in the page of a browser.
pub const ROUNDS: u32 = 600_000;
/// Then the salt and the stored key, in base 64.
const FORMAT: &str = "scram-sha-256$600000$";

/// Of 256 bits: a client key, a stored key, a signature, a proof.
pub type Key = [u8; 32];
pub type Salt = [u8; 16];

pub(crate) fn sign(key: &Key, message: &[u8]) -> Key {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), message).as_ref().try_into().expect("SHA-256 gives 32 bytes")
}

pub(crate) fn xor(a: &Key, b: &Key) -> Key {
    std::array::from_fn(|i| a[i] ^ b[i])
}

fn client_key(password: &str, salt: &Salt, rounds: u32) -> Key {
    let mut salted = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(rounds).expect("not zero"), salt, password.as_bytes(), &mut salted);
    sign(&salted, b"Client Key")
}

/// What proves that a password is known. Making it takes a moment.
pub struct KnownPassword {
    client_key: Key,
    pub(crate) stored_key: Key,
}

impl KnownPassword {
    pub fn new(password: &str, salt: &Salt) -> KnownPassword {
        KnownPassword::of(client_key(password, salt, ROUNDS))
    }

    fn of(client_key: Key) -> KnownPassword {
        KnownPassword { client_key, stored_key: Sha256::digest(client_key).into() }
    }

    /// The message must never have been used for another proof.
    pub fn prove(&self, message: &[u8]) -> Key {
        xor(&self.client_key, &sign(&self.stored_key, message))
    }
}

/// Whether whoever made this proof knew the password of this stored key. A message must never be accepted twice.
pub fn is_proof(proof: &Key, message: &[u8], stored_key: &Key) -> bool {
    let client_key = xor(proof, &sign(stored_key, message));
    verify_slices_are_equal(Sha256::digest(client_key).as_slice(), stored_key).is_ok()
}

pub fn new_salt() -> Salt {
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).expect("the system gives random numbers");
    salt
}

/// As the world file keeps it.
pub fn hash_text(salt: &Salt, stored_key: &Key) -> String {
    format!("{FORMAT}{}${}", BASE64_STANDARD.encode(salt), BASE64_STANDARD.encode(stored_key))
}

/// The salt and the stored key. None: not a hash of ours.
pub fn hash_parts(hash: &str) -> Option<(Salt, Key)> {
    let (salt, stored_key) = hash.strip_prefix(FORMAT)?.split_once('$')?;
    Some((BASE64_STANDARD.decode(salt).ok()?.try_into().ok()?, BASE64_STANDARD.decode(stored_key).ok()?.try_into().ok()?))
}

/// Takes a moment.
pub fn hash_password(password: &str) -> String {
    let salt = new_salt();
    hash_text(&salt, &KnownPassword::new(password, &salt).stored_key)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proofs_are_those_of_the_standard() {
        // the example of RFC 7677
        let message = b"n=user,r=rOprNGfwEbeRWgbNEkqO,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096,c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        let key = |text: &str| -> Key { BASE64_STANDARD.decode(text).unwrap().try_into().unwrap() };
        let salt: Salt = BASE64_STANDARD.decode("W22ZaJ0SNY7soEsUEjb6gQ==").unwrap().try_into().unwrap();
        let known = KnownPassword::of(client_key("pencil", &salt, 4096));
        let proof = key("dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=");
        assert_eq!(known.prove(message), proof);
        assert!(is_proof(&proof, message, &known.stored_key));
        assert!(!is_proof(&proof, b"another message", &known.stored_key) && !is_proof(&[0; 32], message, &known.stored_key));
    }

    #[test]
    fn hashes_keep_the_format_of_the_first_version() {
        // made by Python: hashlib.pbkdf2_hmac, then hmac and sha256
        let hash = "scram-sha-256$600000$c2l4dGVlbiBieXRlcyBvaw==$yU1/Bfovam/mzGYLAliaj/jB/CGfWz0w8SiGGjTKYSE=";
        let (salt, stored_key) = hash_parts(hash).unwrap();
        assert_eq!((salt, stored_key), (*b"sixteen bytes ok", KnownPassword::new("correct horse", &salt).stored_key));
        assert_eq!(hash_text(&salt, &stored_key), hash);
        assert!(FORMAT.contains(&format!("${ROUNDS}$")));
        assert_eq!(hash_parts(&hash[1..]), None);
    }
}
