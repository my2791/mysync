//! Keys and encryption.
//!
//! * The password never leaves the device. Argon2id stretches it into two
//!   independent keys: `auth_key`, which is what the server gets to check a
//!   sign-in, and `wrap_key`, which stays on the device.
//! * Each account has one random `master_key`. The server stores it only
//!   wrapped (encrypted) with `wrap_key`, so a password change re-wraps one
//!   key instead of re-encrypting every item.
//! * Everything else is sealed with XChaCha20-Poly1305 under the master key,
//!   with a fresh random 192-bit nonce per message and the item's id as
//!   associated data, so a blob cannot be swapped onto another item.

use crate::{Error, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroize;

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
const KDF_SALT_LEN: usize = 16;
const KDF_SALT_TEXT_LEN: usize = 22;
/// First byte of every sealed message; lets the format change later.
const SEAL_VERSION: u8 = 1;

pub type Key = [u8; KEY_LEN];

/// How a password is stretched. Stored on the server in the clear, because a
/// client needs it before it can sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub algorithm: String,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
    pub salt: String,
}

impl KdfParams {
    pub const ALGORITHM: &'static str = "argon2id";

    /// The work profile every account is made with and every client accepts.
    pub const MEMORY_KIB: u32 = 64 * 1024;
    pub const ITERATIONS: u32 = 3;
    pub const PARALLELISM: u32 = 1;

    /// Parameters for a new account: 64 MiB, 3 passes, a random salt.
    pub fn generate() -> Result<Self> {
        Ok(Self::with_salt(&random_bytes::<KDF_SALT_LEN>()?))
    }

    pub fn with_salt(salt: &[u8]) -> Self {
        Self {
            algorithm: Self::ALGORITHM.into(),
            memory_kib: Self::MEMORY_KIB,
            iterations: Self::ITERATIONS,
            parallelism: Self::PARALLELISM,
            salt: encode(salt),
        }
    }
}

pub struct PasswordKeys {
    /// Proves knowledge of the password to the server.
    pub auth_key: Key,
    /// Wraps the master key. Never sent anywhere.
    pub wrap_key: Key,
}

impl Drop for PasswordKeys {
    fn drop(&mut self) {
        self.auth_key.zeroize();
        self.wrap_key.zeroize();
    }
}

pub fn derive_password_keys(password: &str, kdf: &KdfParams) -> Result<PasswordKeys> {
    if kdf.algorithm != KdfParams::ALGORITHM {
        return Err(Error::Invalid(format!("unknown key derivation {}", kdf.algorithm)));
    }
    // These values arrive before the server proves its identity. Only run the
    // profile this client creates, so neither weaker nor more expensive work
    // can be selected remotely. Check the encoded salt length before decoding
    // it so an untrusted response cannot request a large allocation there.
    let supported = kdf.memory_kib == KdfParams::MEMORY_KIB
        && kdf.iterations == KdfParams::ITERATIONS
        && kdf.parallelism == KdfParams::PARALLELISM
        && kdf.salt.len() == KDF_SALT_TEXT_LEN;
    if !supported {
        return Err(Error::Invalid("key derivation parameters out of range".into()));
    }
    let salt: [u8; KDF_SALT_LEN] = decode(&kdf.salt)?
        .try_into()
        .map_err(|_| Error::Invalid("key derivation parameters out of range".into()))?;
    let params = Params::new(kdf.memory_kib, kdf.iterations, kdf.parallelism, Some(64))
        .map_err(|e| Error::Invalid(e.to_string()))?;
    let mut stretched = [0u8; 64];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, &mut stretched)
        .map_err(|e| Error::Invalid(e.to_string()))?;

    let hk = Hkdf::<Sha256>::new(None, &stretched);
    let mut auth_key = [0u8; KEY_LEN];
    let mut wrap_key = [0u8; KEY_LEN];
    hk.expand(b"mysync v1 auth", &mut auth_key).expect("valid length");
    hk.expand(b"mysync v1 wrap", &mut wrap_key).expect("valid length");
    stretched.zeroize();
    Ok(PasswordKeys { auth_key, wrap_key })
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::getrandom(&mut out).map_err(|_| Error::Random)?;
    Ok(out)
}

pub fn generate_key() -> Result<Key> {
    random_bytes::<KEY_LEN>()
}

/// A random version-4 UUID.
pub fn new_id() -> Result<String> {
    let mut b = random_bytes::<16>()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
}

/// Encrypts `plaintext`; `context` is authenticated but not stored.
pub fn seal(key: &Key, context: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let nonce = random_bytes::<NONCE_LEN>()?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let sealed = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad: context })
        .map_err(|_| Error::Invalid("encryption failed".into()))?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
    out.push(SEAL_VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub fn open(key: &Key, context: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 1 + NONCE_LEN + 16 || sealed[0] != SEAL_VERSION {
        return Err(Error::Decrypt);
    }
    let (nonce, body) = sealed[1..].split_at(NONCE_LEN);
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: body, aad: context })
        .map_err(|_| Error::Decrypt)
}

pub fn seal_text(key: &Key, context: &[u8], plaintext: &[u8]) -> Result<String> {
    Ok(encode(&seal(key, context, plaintext)?))
}

pub fn open_text(key: &Key, context: &[u8], sealed: &str) -> Result<Vec<u8>> {
    open(key, context, &decode(sealed).map_err(|_| Error::Decrypt)?)
}

pub fn encode(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn decode(text: &str) -> Result<Vec<u8>> {
    B64.decode(text).map_err(|_| Error::Invalid("not base64".into()))
}

pub fn decode_key(text: &str) -> Result<Key> {
    decode(text)?.try_into().map_err(|_| Error::Invalid("key has the wrong length".into()))
}

const WRAP_CONTEXT: &[u8] = b"mysync v1 master key";

pub fn wrap_master_key(wrap_key: &Key, master_key: &Key) -> Result<String> {
    seal_text(wrap_key, WRAP_CONTEXT, master_key)
}

pub fn unwrap_master_key(wrap_key: &Key, wrapped: &str) -> Result<Key> {
    open_text(wrap_key, WRAP_CONTEXT, wrapped)?.try_into().map_err(|_| Error::Decrypt)
}

/// An id that follows from the given parts: the same parts, the same id.
pub fn derived_id(parts: &[&[u8]]) -> String {
    use sha2::Digest;
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    let mut b: [u8; 16] = hasher.finalize()[..16].try_into().expect("16 bytes");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kdf() -> KdfParams {
        KdfParams::with_salt(b"0123456789abcdef")
    }

    #[test]
    fn password_keys_are_stable_and_independent() {
        let a = derive_password_keys("correct horse", &kdf()).unwrap();
        let b = derive_password_keys("correct horse", &kdf()).unwrap();
        let c = derive_password_keys("correct horsf", &kdf()).unwrap();
        assert_eq!(a.auth_key, b.auth_key);
        assert_eq!(a.wrap_key, b.wrap_key);
        assert_ne!(a.auth_key, a.wrap_key);
        assert_ne!(a.auth_key, c.auth_key);
    }

    #[test]
    fn weak_parameters_are_refused() {
        // Anything below what accounts are made with, even a little.
        for weak in [
            KdfParams { memory_kib: 8, iterations: 1, ..kdf() },
            KdfParams { memory_kib: 19 * 1024, iterations: 2, ..kdf() },
            KdfParams { memory_kib: KdfParams::MEMORY_KIB - 1, ..kdf() },
            KdfParams { iterations: KdfParams::ITERATIONS - 1, ..kdf() },
        ] {
            assert!(derive_password_keys("x", &weak).is_err(), "{weak:?}");
        }
    }

    #[test]
    fn expensive_parameters_are_refused() {
        for expensive in [
            KdfParams { memory_kib: 1024 * 1024, ..kdf() },
            KdfParams { iterations: 16, ..kdf() },
            KdfParams { parallelism: 16, ..kdf() },
            KdfParams {
                memory_kib: 1024 * 1024,
                iterations: 16,
                parallelism: 16,
                ..kdf()
            },
        ] {
            assert!(derive_password_keys("x", &expensive).is_err(), "{expensive:?}");
        }
    }

    #[test]
    fn nonstandard_salts_are_refused() {
        for salt in [
            encode(&[0; KDF_SALT_LEN - 1]),
            encode(&[0; KDF_SALT_LEN + 1]),
            "A".repeat(1024),
        ] {
            let unsupported = KdfParams { salt, ..kdf() };
            assert!(derive_password_keys("x", &unsupported).is_err(), "{unsupported:?}");
        }
    }

    #[test]
    fn seal_round_trips_and_detects_tampering() {
        let key = generate_key().unwrap();
        let sealed = seal(&key, b"item-1", b"hello").unwrap();
        assert_eq!(open(&key, b"item-1", &sealed).unwrap(), b"hello");
        assert!(open(&key, b"item-2", &sealed).is_err(), "bound to its context");
        assert!(open(&generate_key().unwrap(), b"item-1", &sealed).is_err());
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(open(&key, b"item-1", &bad).is_err());
        assert_ne!(sealed, seal(&key, b"item-1", b"hello").unwrap(), "fresh nonce each time");
    }

    #[test]
    fn master_key_wraps_and_unwraps() {
        let keys = derive_password_keys("pw", &kdf()).unwrap();
        let master = generate_key().unwrap();
        let wrapped = wrap_master_key(&keys.wrap_key, &master).unwrap();
        assert_eq!(unwrap_master_key(&keys.wrap_key, &wrapped).unwrap(), master);
        let other = derive_password_keys("other", &kdf()).unwrap();
        assert!(unwrap_master_key(&other.wrap_key, &wrapped).is_err());
    }

    #[test]
    fn ids_are_uuids() {
        let id = new_id().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, new_id().unwrap());
    }
}
