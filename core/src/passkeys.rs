//! Passkeys kept in the vault.
//!
//! A passkey is a key pair made for one account on one site (WebAuthn): the
//! site keeps the public half, the vault the private one, and signing in is
//! signing what the site sends. It is stored beside the logins as an entry
//! of its own kind, so the bin, the history and the sync treat it like any
//! other, and it reaches every device of the account.
//!
//! What a site is told and what is signed is decided here, once: a device
//! only asks who is holding it, and carries the answer to the system. The
//! private key is omitted from login views and CSV. The explicit plaintext
//! vault JSON export includes it for independent recovery.
//!
//! The count of sign-ins a passkey may keep is always zero, as it is for
//! every passkey that lives on more than one device: two devices cannot
//! count together, and a site that sees a count go backwards takes the
//! passkey for a copy.

use crate::crypto;
use crate::merge::Fields;
use crate::vault::{Login, PASSKEY};
use crate::{Error, Replica, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The fields a passkey is kept in. The site and the account have names of
/// their own, not a login's `url` and `username`: a device that does not
/// know passkeys yet shows the entry as an empty login and leaves these alone.
pub(crate) const RP_ID: &str = "rpId";
pub(crate) const USER_NAME: &str = "userName";
const USER_HANDLE: &str = "userHandle";
pub(crate) const CREDENTIAL_ID: &str = "credentialId";
/// The private key: PKCS#8, as base64url. Its presence is what makes an entry a passkey.
const KEY: &str = "passkeyKey";

// What the site is told about a sign-in (the "flags" of WebAuthn).
/// Somebody was there.
const PRESENT: u8 = 0x01;
/// The device made sure who: Face ID, Touch ID or the passcode.
const VERIFIED: u8 = 0x04;
/// The passkey may live on several devices, and does.
const SYNCED: u8 = 0x08 | 0x10;
/// The public key comes along: when the passkey is made.
const WITH_KEY: u8 = 0x40;

/// What makes a passkey, as it is stored: all that is not for showing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Material {
    /// The site, as the site names itself: `example.org`.
    pub rp_id: String,
    /// The account, as the site wrote it for people to read.
    pub user_name: String,
    /// The account, as the site knows it.
    pub user_handle: Vec<u8>,
    /// What the site calls this passkey.
    pub credential_id: Vec<u8>,
    /// The private key, as PKCS#8.
    pub key: Vec<u8>,
}

impl Material {
    /// The fields to store it in.
    pub(crate) fn fields(&self) -> [(&'static str, String); 5] {
        [
            (RP_ID, self.rp_id.clone()),
            (USER_NAME, self.user_name.clone()),
            (USER_HANDLE, encode(&self.user_handle)),
            (CREDENTIAL_ID, encode(&self.credential_id)),
            (KEY, encode(&self.key)),
        ]
    }

    fn read(fields: &Fields) -> Option<Material> {
        let string = |name: &str| fields.get(name).and_then(Value::as_str).unwrap_or_default();
        Some(Material {
            rp_id: string(RP_ID).into(),
            user_name: string(USER_NAME).into(),
            user_handle: decode(string(USER_HANDLE))?,
            credential_id: decode(string(CREDENTIAL_ID)).filter(|id| !id.is_empty())?,
            key: decode(string(KEY)).filter(|key| !key.is_empty())?,
        })
    }

    /// What Bitwarden's file has for one passkey of a login (`fido2Credentials`);
    /// nothing when it is not a key the vault can sign with.
    pub(crate) fn from_bitwarden(entry: &Value) -> Option<Material> {
        let string = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or_default().trim();
        let key = decode(string("keyValue"))?;
        signing_key(&key).ok()?;
        // Bitwarden names its own passkeys with a UUID, which stands for its
        // sixteen bytes; one it took over from elsewhere is written out.
        let id = string("credentialId");
        let credential_id = match id.strip_prefix("b64.") {
            Some(rest) => decode(rest)?,
            None => uuid_bytes(id).or_else(|| decode(id))?,
        };
        let rp_id = string("rpId");
        if rp_id.is_empty() || credential_id.is_empty() {
            return None;
        }
        Some(Material {
            rp_id: rp_id.into(),
            user_name: [string("userName"), string("userDisplayName")]
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or_default()
                .into(),
            user_handle: decode(string("userHandle"))?,
            credential_id,
            key,
        })
    }
}

/// What its site calls the passkey in these fields; empty when they hold none.
pub(crate) fn credential_id(fields: &Fields) -> Vec<u8> {
    Material::read(fields).map(|material| material.credential_id).unwrap_or_default()
}

/// Whether an entry of the vault is a passkey: it has a private key.
pub(crate) fn is_one(fields: &Fields) -> bool {
    fields.get(KEY).and_then(Value::as_str).is_some_and(|key| !key.is_empty())
}

fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Base64 as files write it: either alphabet, with or without padding.
fn decode(text: &str) -> Option<Vec<u8>> {
    let text: String = text
        .trim()
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// The sixteen bytes a UUID stands for.
fn uuid_bytes(text: &str) -> Option<Vec<u8>> {
    let shape = [8, 4, 4, 4, 12];
    let parts: Vec<&str> = text.split('-').collect();
    if parts.len() != shape.len() || parts.iter().zip(shape).any(|(part, length)| part.len() != length) {
        return None;
    }
    let hex = parts.concat();
    (0..16).map(|at| u8::from_str_radix(hex.get(at * 2..at * 2 + 2)?, 16).ok()).collect()
}

fn signing_key(pkcs8: &[u8]) -> Result<SigningKey> {
    SigningKey::from_pkcs8_der(pkcs8).map_err(|_| Error::Refused("the passkey's key cannot be read".into()))
}

/// A passkey, as much of it as a device tells the system so that it can be
/// offered on its site: nothing here is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passkey {
    /// The entry of the vault it is kept in.
    pub id: String,
    /// What to show as its name.
    pub title: String,
    pub rp_id: String,
    pub user_name: String,
    pub credential_id: Vec<u8>,
    pub user_handle: Vec<u8>,
}

/// A passkey that was just made: what the site is given of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    /// The entry of the vault it is kept in.
    pub id: String,
    pub credential_id: Vec<u8>,
    /// The public key and what it is for, as WebAuthn wraps it; not vouched
    /// for by anybody ("none" attestation), as with every synced passkey.
    pub attestation_object: Vec<u8>,
}

/// A sign-in with a passkey: what the site is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assertion {
    pub rp_id: String,
    pub credential_id: Vec<u8>,
    pub user_handle: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    /// Over the authenticator data and the hash the site's page was given.
    pub signature: Vec<u8>,
}

/// What every answer to a site starts with: which site, who was there, and the count.
fn authenticator_data(rp_id: &str, flags: u8) -> Vec<u8> {
    let mut data = Sha256::digest(rp_id.as_bytes()).to_vec();
    data.push(flags);
    data.extend([0u8; 4]);
    data
}

fn flags(user_verified: bool) -> u8 {
    PRESENT | SYNCED | if user_verified { VERIFIED } else { 0 }
}

/// A byte string of up to 65535 bytes, as CBOR writes one.
fn cbor_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    match bytes.len() {
        length @ 0..=23 => out.push(0x40 | length as u8),
        length @ 24..=255 => out.extend([0x58, length as u8]),
        length => {
            out.push(0x59);
            out.extend((length as u16).to_be_bytes());
        }
    }
    out.extend(bytes);
}

impl Replica {
    fn passkey_material(&self, id: &str) -> Result<Material> {
        self.get(id)
            .filter(|item| item.content.kind == "login" && !item.content.fields.contains_key(crate::merge::TRASHED))
            .and_then(|item| Material::read(&item.content.fields))
            .ok_or_else(|| Error::NotFound(id.into()))
    }

    /// Every passkey that is not in the bin.
    pub fn passkeys(&self) -> Vec<Passkey> {
        self.logins()
            .into_iter()
            .filter(|login: &Login| login.kind == PASSKEY)
            .filter_map(|login| {
                let material = self.passkey_material(&login.id).ok()?;
                Some(Passkey {
                    id: login.id,
                    title: login.title,
                    rp_id: material.rp_id,
                    user_name: material.user_name,
                    credential_id: material.credential_id,
                    user_handle: material.user_handle,
                })
            })
            .collect()
    }

    /// Makes a passkey for an account on a site and keeps it. `user_verified`
    /// says whether the device made sure who is holding it.
    pub fn create_passkey(
        &mut self,
        rp_id: &str,
        user_name: &str,
        user_handle: &[u8],
        user_verified: bool,
        now: i64,
    ) -> Result<Registered> {
        let rp_id = rp_id.trim();
        if rp_id.is_empty() {
            return Err(Error::Refused("a passkey is for a site, and none was named".into()));
        }
        // Not every 32 bytes are a key; nearly all are.
        let key = loop {
            if let Ok(key) = SigningKey::from_slice(&crypto::random_bytes::<32>()?) {
                break key;
            }
        };
        let pkcs8 = key.to_pkcs8_der().map_err(|_| Error::Refused("the passkey's key cannot be written".into()))?;
        let credential_id = crypto::random_bytes::<16>()?.to_vec();
        let material = Material {
            rp_id: rp_id.into(),
            user_name: user_name.trim().into(),
            user_handle: user_handle.to_vec(),
            credential_id: credential_id.clone(),
            key: pkcs8.as_bytes().to_vec(),
        };
        let typed =
            crate::vault::Typed { kind: PASSKEY.into(), passkey: Some(material), ..crate::vault::Typed::default() };
        let id = self.save_login(None, &typed, now)?;

        // The public key, as COSE writes one: an elliptic-curve key (1: 2)
        // for ES256 (3: -7) on P-256 (-1: 1), with its x (-2) and y (-3).
        let point = key.verifying_key().to_encoded_point(false);
        let (x, y) = (point.x().expect("not compressed"), point.y().expect("not compressed"));
        let mut cose = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21];
        cbor_bytes(&mut cose, x);
        cose.push(0x22);
        cbor_bytes(&mut cose, y);

        let mut data = authenticator_data(rp_id, flags(user_verified) | WITH_KEY);
        // Which make of authenticator this is: none in particular.
        data.extend([0u8; 16]);
        data.extend((credential_id.len() as u16).to_be_bytes());
        data.extend(&credential_id);
        data.extend(cose);

        // { "fmt": "none", "attStmt": {}, "authData": … }
        let mut attestation_object = vec![0xa3, 0x63];
        attestation_object.extend(b"fmt");
        attestation_object.push(0x64);
        attestation_object.extend(b"none");
        attestation_object.push(0x67);
        attestation_object.extend(b"attStmt");
        attestation_object.push(0xa0);
        attestation_object.push(0x68);
        attestation_object.extend(b"authData");
        cbor_bytes(&mut attestation_object, &data);
        Ok(Registered { id, credential_id, attestation_object })
    }

    /// Signs in with the passkey kept in the entry `id`: signs what the site
    /// sent, of which the system hands over the hash. One in the bin signs nothing.
    pub fn passkey_assertion(&self, id: &str, client_data_hash: &[u8], user_verified: bool) -> Result<Assertion> {
        let material = self.passkey_material(id)?;
        let key = signing_key(&material.key)?;
        let authenticator_data = authenticator_data(&material.rp_id, flags(user_verified));
        let signature: Signature = key.sign(&[authenticator_data.as_slice(), client_data_hash].concat());
        Ok(Assertion {
            rp_id: material.rp_id,
            credential_id: material.credential_id,
            user_handle: material.user_handle,
            authenticator_data,
            signature: signature.to_der().as_bytes().to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{read_logins, Typed};
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::VerifyingKey;

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

    /// The public key in an attestation object, and the credential id before it.
    fn public_key(attestation_object: &[u8]) -> (Vec<u8>, VerifyingKey) {
        let at = attestation_object.windows(8).position(|part| part == b"authData").unwrap() + 8;
        assert_eq!(attestation_object[at], 0x58);
        let data = &attestation_object[at + 2..];
        assert_eq!(data.len(), attestation_object[at + 1] as usize);
        let length = u16::from_be_bytes([data[53], data[54]]) as usize;
        let id = data[55..55 + length].to_vec();
        let cose = &data[55 + length..];
        assert_eq!(cose[..10], [0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20]);
        assert_eq!(cose[42..45], [0x22, 0x58, 0x20]);
        assert_eq!(cose.len(), 77);
        let point = p256::EncodedPoint::from_affine_coordinates(cose[10..42].into(), cose[45..77].into(), false);
        (id, VerifyingKey::from_encoded_point(&point).unwrap())
    }

    #[test]
    fn a_passkey_is_made_kept_and_signs_what_its_site_can_check() {
        let mut vault = replica();
        let made = vault.create_passkey("example.org", "ada@example.org", b"user-1", true, 1).unwrap();
        let object = &made.attestation_object;
        assert!(object.starts_with(b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58"));
        let data = &object[object.len() - 148..];
        assert_eq!(data[..32], Sha256::digest(b"example.org")[..]);
        // Somebody was there and the device checked who; synced; the key comes along.
        assert_eq!(data[32], 0x5d);
        assert_eq!(data[33..53], [0u8; 20]);
        let (id, public) = public_key(object);
        assert_eq!((id.len(), &id), (16, &made.credential_id));

        // It is an entry of the vault like any other, named for its site and found by it.
        let login = vault.login(&made.id).unwrap();
        assert_eq!(
            (login.kind.as_str(), login.title.as_str(), login.subtitle.as_str()),
            ("passkey", "example.org", "Passkey · ada@example.org")
        );
        assert_eq!((login.username.as_str(), login.host.as_str()), ("ada@example.org", "example.org"));
        assert_eq!(login.link.as_deref(), Some("https://example.org"));
        assert_eq!(vault.find_logins("example ada").len(), 1);
        // Only the full JSON export exposes the private key.
        let stored = vault.get(&made.id).unwrap().content.fields[KEY].as_str().unwrap().to_string();
        assert!(!serde_json::to_string(&login).unwrap().contains(&stored));
        let file: serde_json::Value = serde_json::from_str(&vault.export_vault_json()).unwrap();
        let entry = &file["entries"][0];
        assert_eq!(entry["type"], "passkey");
        assert_eq!(entry["fields"][KEY], stored);
        assert_eq!(entry["fields"][RP_ID], "example.org");
        assert_eq!(entry["fields"][CREDENTIAL_ID], encode(&made.credential_id));
        assert_eq!(entry["fields"][USER_HANDLE], encode(b"user-1"));
        assert!(!vault.export_logins_csv().contains(&stored));
        let listed = vault.passkeys();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].rp_id.as_str(), listed[0].user_handle.as_slice()), ("example.org", &b"user-1"[..]));
        assert_eq!(listed[0].credential_id, made.credential_id);

        let hash = Sha256::digest(b"what the site sent");
        let signed = vault.passkey_assertion(&made.id, &hash, true).unwrap();
        assert_eq!(signed.authenticator_data.len(), 37);
        assert_eq!(signed.authenticator_data[32..], [0x1d, 0, 0, 0, 0]);
        assert_eq!((signed.user_handle.as_slice(), &signed.credential_id), (&b"user-1"[..], &made.credential_id));
        let signature = Signature::from_der(&signed.signature).unwrap();
        public.verify(&[signed.authenticator_data.as_slice(), &hash[..]].concat(), &signature).unwrap();
        // Without Face ID or a passcode the site is not told that anybody was checked.
        assert_eq!(vault.passkey_assertion(&made.id, &hash, false).unwrap().authenticator_data[32], 0x19);

        // Another one for the same site is another key.
        let other = vault.create_passkey("example.org", "bob", b"user-2", false, 2).unwrap();
        assert_ne!(other.credential_id, made.credential_id);
        assert_eq!(other.attestation_object[other.attestation_object.len() - 148 + 32], 0x59);
        assert!(vault.create_passkey(" ", "bob", b"user-2", true, 2).is_err());
    }

    #[test]
    fn a_passkey_stays_one_whatever_is_typed_and_signs_nothing_in_the_bin() {
        let mut vault = replica();
        let made = vault.create_passkey("example.org", "ada", b"u", true, 1).unwrap();
        // The form has a name and notes for it; whatever else it sends is not taken.
        let typed = Typed {
            kind: "login".into(),
            name: "Example".into(),
            username: "eve".into(),
            url: "evil.example".into(),
            notes: "On the phone since May".into(),
            ..Typed::default()
        };
        vault.save_login(Some(&made.id), &typed, 2).unwrap();
        let login = vault.login(&made.id).unwrap();
        assert_eq!(
            (login.kind.as_str(), login.title.as_str(), login.notes.as_str()),
            ("passkey", "Example", "On the phone since May")
        );
        assert_eq!((login.username.as_str(), login.host.as_str()), ("ada", "example.org"));
        assert!(vault.passkey_assertion(&made.id, b"hash", true).is_ok());

        // Nobody types a passkey: only a site makes one.
        assert!(vault.save_login(None, &Typed { kind: "passkey".into(), ..Typed::default() }, 3).is_err());
        // And a login does not become one.
        let plain = vault.save_login(None, &Typed { username: "ada".into(), ..Typed::default() }, 3).unwrap();
        assert!(vault.save_login(Some(&plain), &Typed { kind: "passkey".into(), ..Typed::default() }, 4).is_err());
        assert!(vault.passkey_assertion(&plain, b"hash", true).is_err());

        // It is no login to look through for weak or reused passwords, and no line of a CSV.
        assert!(vault.login_reports().iter().all(|report| report.groups.is_empty()));
        assert!(!vault.export_logins_csv().contains("example.org"));

        // Deleted, it goes to the bin, where it signs nothing; restored, it signs again.
        vault.trash_login(&made.id, 5).unwrap();
        assert_eq!((vault.login_bin().len(), vault.passkeys().len()), (1, 0));
        assert!(vault.passkey_assertion(&made.id, b"hash", true).is_err());
        vault.restore_login(&made.id, 6).unwrap();
        assert_eq!(vault.passkeys().len(), 1);
        assert!(vault.passkey_assertion(&made.id, b"hash", true).is_ok());
    }

    #[test]
    fn bitwarden_passkeys_are_imported_and_sign() {
        // A key as Bitwarden writes one, made here for the test.
        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let key_value = encode(key.to_pkcs8_der().unwrap().as_bytes());
        let file = serde_json::json!({
            "encrypted": false,
            "items": [{
                "type": 1,
                "name": "Example",
                "notes": null,
                "login": {
                    "uris": [{ "uri": "https://example.org/login" }],
                    "username": "ada",
                    "password": "",
                    "totp": null,
                    "fido2Credentials": [
                        {
                            "credentialId": "00112233-4455-6677-8899-aabbccddeeff",
                            "keyType": "public-key",
                            "keyAlgorithm": "ECDSA",
                            "keyCurve": "P-256",
                            "keyValue": key_value,
                            "rpId": "example.org",
                            "userHandle": "dXNlci0x",
                            "userName": "ada@example.org",
                            "counter": "0",
                            "rpName": "Example",
                            "userDisplayName": "Ada",
                            "discoverable": "true",
                            "creationDate": "2026-01-02T03:04:05.000Z"
                        },
                        { "credentialId": "b64.AQID", "keyValue": "bm90IGEga2V5", "rpId": "example.org", "userHandle": "" }
                    ]
                }
            }]
        })
        .to_string();
        let read = read_logins(file.as_bytes()).unwrap();
        let mut vault = replica();
        let summary = vault.login_import_summary(&read);
        assert_eq!(summary.headline, "1 login, 1 passkey in this file.");
        assert_eq!(summary.facts, ["1 passkey has a key that cannot be read and will be skipped."]);
        assert_eq!(summary.action, "Import 2 items");
        assert_eq!(vault.import_logins(&read, 1).unwrap(), 2);
        // The same file again brings nothing.
        assert_eq!(vault.import_logins(&read_logins(file.as_bytes()).unwrap(), 2).unwrap(), 0);

        let passkeys = vault.passkeys();
        assert_eq!(passkeys.len(), 1);
        let passkey = &passkeys[0];
        assert_eq!(
            (passkey.title.as_str(), passkey.rp_id.as_str(), passkey.user_name.as_str()),
            ("Example", "example.org", "ada@example.org")
        );
        assert_eq!(passkey.user_handle, b"user-1");
        assert_eq!(
            passkey.credential_id,
            [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]
        );
        let signed = vault.passkey_assertion(&passkey.id, b"hash", true).unwrap();
        let signature = Signature::from_der(&signed.signature).unwrap();
        key.verifying_key().verify(&[signed.authenticator_data.as_slice(), b"hash"].concat(), &signature).unwrap();
    }

    #[test]
    fn a_passkey_is_kept_in_fields_of_its_own() {
        let mut vault = replica();
        let made = vault.create_passkey("example.org", "ada", b"u", true, 1).unwrap();
        let fields = vault.get(&made.id).unwrap().content.fields;
        let material = Material::read(&fields).unwrap();
        assert_eq!(
            (material.rp_id.as_str(), material.credential_id.as_slice()),
            ("example.org", made.credential_id.as_slice())
        );
        assert!(is_one(&fields));
        assert_eq!(fields["type"], "passkey");
    }
}
