//! Storage: accounts, sessions and the encrypted items.
//!
//! The item store is append-only in spirit: `items` holds the current version
//! of each item, and every version ever accepted is also kept in `revisions`,
//! so a bad edit or an unwanted deletion can always be looked up again.

use crate::totp;
use mysync_core::crypto::{self, KdfParams};
use mysync_core::protocol::{
    Accepted, LoginRequest, LoginResponse, PasswordRequest, RegisterRequest, Revision, ServerItem, SessionEntry,
    SyncRequest, SyncResponse,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The request makes no sense (400).
    Invalid(&'static str),
    /// Wrong username, password or session (401).
    Unauthorized,
    /// The password was right; the code from the authenticator app is missing (401).
    CodeRequired,
    /// The code from the authenticator app is wrong, or was used before (401).
    WrongCode,
    /// Registration is closed (403).
    RegistrationClosed,
    /// The username is taken (409).
    UsernameTaken,
    /// A concurrent operation is already storing the same resource (503).
    Busy(&'static str),
    /// A persistent-storage quota would be exceeded (507).
    StorageLimit(&'static str),
    /// Something is wrong on the server (500).
    Internal(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Internal(e.to_string())
    }
}

type Result<T> = std::result::Result<T, StoreError>;

/// Who may create an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registration {
    /// Anyone who can reach the server.
    Open,
    /// Only while no account exists yet: the first person in owns the server.
    First,
    Closed,
}

pub struct Store {
    conn: Mutex<Connection>,
    registration: Registration,
    /// Names this database; see `SyncResponse::epoch`.
    epoch: String,
    /// The most one answer to a sync carries; see `Page`.
    page: Page,
    limits: StorageLimits,
}

/// Persistent-storage ceilings. Byte limits include object bytes, current
/// item blobs and revision blobs; the other limits cap rows whose contents
/// may be empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageLimits {
    pub account_bytes: u64,
    pub server_bytes: u64,
    pub account_objects: u64,
    pub server_objects: u64,
    pub account_items: u64,
    pub server_items: u64,
    pub account_revisions: u64,
    pub server_revisions: u64,
}

impl Default for StorageLimits {
    fn default() -> Self {
        Self {
            account_bytes: 10 * 1024 * 1024 * 1024,
            server_bytes: 100 * 1024 * 1024 * 1024,
            account_objects: 100_000,
            server_objects: 1_000_000,
            account_items: 100_000,
            server_items: 1_000_000,
            account_revisions: 1_000_000,
            server_revisions: 10_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ObjectReservation {
    Existing,
    New(String),
}

#[derive(Debug, Clone, Copy, Default)]
struct StorageUsage {
    bytes: u64,
    objects: u64,
    items: u64,
    revisions: u64,
}

/// How much of what is new one answer to a sync carries: so many items, or
/// so many bytes of them, whichever comes first, and always at least one.
/// The device asks again for the rest.
#[derive(Debug, Clone, Copy)]
pub struct Page {
    pub items: usize,
    pub bytes: usize,
}

impl Default for Page {
    fn default() -> Self {
        Page { items: 500, bytes: 4 * 1024 * 1024 }
    }
}

/// The newest layout of the tables this program knows; see `migrate`.
const SCHEMA_VERSION: i64 = 3;

/// How stale a session's "last used" may get before it is written again:
/// a write on every request would cost each sync a second trip to the disk.
const LAST_USED_STEP: i64 = 5 * 60 * 1000;

/// The most characters of a device's name that are kept.
const DEVICE_CHARS: usize = 60;

/// A crashed transfer stops consuming quota after this long. A live remote
/// transfer has a one-minute timeout and two retries, so it finishes sooner.
const OBJECT_RESERVATION_MS: i64 = 15 * 60 * 1000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    kdf TEXT NOT NULL,
    auth_hash BLOB NOT NULL,
    wrapped_master_key TEXT NOT NULL,
    seq INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    token_hash BLOB PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    created_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS file_objects (
    user_id INTEGER NOT NULL REFERENCES users(id),
    digest TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    PRIMARY KEY (user_id, digest)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS object_reservations (
    user_id INTEGER NOT NULL REFERENCES users(id),
    digest TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    token TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, digest)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS items (
    user_id INTEGER NOT NULL REFERENCES users(id),
    id TEXT NOT NULL,
    rev INTEGER NOT NULL,
    deleted INTEGER NOT NULL,
    blob BLOB NOT NULL,
    PRIMARY KEY (user_id, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS items_by_rev ON items (user_id, rev);
CREATE TABLE IF NOT EXISTS revisions (
    user_id INTEGER NOT NULL REFERENCES users(id),
    id TEXT NOT NULL,
    rev INTEGER NOT NULL,
    deleted INTEGER NOT NULL,
    blob BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, id, rev)
) WITHOUT ROWID;
";

impl Store {
    pub(crate) fn has_object(&self, user: i64, hash: &str) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM file_objects WHERE user_id=?1 AND digest=?2)",
            params![user, hash],
            |r| r.get(0),
        )?)
    }

    /// Reserves both account and server capacity before an object backend is
    /// allowed to persist bytes. The committed reservation makes concurrent
    /// processes include an in-flight upload in their quota decisions.
    pub(crate) fn reserve_object(&self, user: i64, hash: &str, size: usize) -> Result<ObjectReservation> {
        let size = u64::try_from(size).map_err(|_| StoreError::StorageLimit("object is too large"))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        clear_stale_reservations(&tx)?;
        let stored: Option<u64> = tx
            .query_row("SELECT bytes FROM file_objects WHERE user_id = ?1 AND digest = ?2", params![user, hash], |r| {
                r.get(0)
            })
            .optional()?;
        if stored.is_some() {
            tx.commit()?;
            return Ok(ObjectReservation::Existing);
        }
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM object_reservations WHERE user_id = ?1 AND digest = ?2)",
            params![user, hash],
            |r| r.get(0),
        )?;
        if pending {
            return Err(StoreError::Busy("this object is already being stored"));
        }

        let mut account = storage_usage(&tx, Some(user))?;
        let mut server = storage_usage(&tx, None)?;
        account.add_object(size)?;
        server.add_object(size)?;
        self.limits.check(account, server)?;

        let token = crypto::new_id().map_err(|e| StoreError::Internal(e.to_string()))?;
        tx.execute(
            "INSERT INTO object_reservations (user_id, digest, bytes, token, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![user, hash, size, token, now()],
        )?;
        tx.commit()?;
        Ok(ObjectReservation::New(token))
    }

    /// Turns an in-flight reservation into durable object metadata without
    /// changing the amount charged to either quota.
    pub(crate) fn complete_object(&self, user: i64, hash: &str, size: usize, token: &str) -> Result<()> {
        let size = u64::try_from(size).map_err(|_| StoreError::StorageLimit("object is too large"))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reservation: Option<(u64, String)> = tx
            .query_row(
                "SELECT bytes, token FROM object_reservations WHERE user_id = ?1 AND digest = ?2",
                params![user, hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match reservation {
            Some((reserved, owner)) if reserved == size && owner == token => {}
            Some(_) => return Err(StoreError::Busy("this object reservation changed")),
            None => {
                let stored: Option<u64> = tx
                    .query_row(
                        "SELECT bytes FROM file_objects WHERE user_id = ?1 AND digest = ?2",
                        params![user, hash],
                        |r| r.get(0),
                    )
                    .optional()?;
                return match stored {
                    Some(stored) if stored == size => Ok(()),
                    _ => Err(StoreError::Busy("this object reservation expired")),
                };
            }
        }
        tx.execute("INSERT INTO file_objects VALUES (?1, ?2, ?3)", params![user, hash, size])?;
        tx.execute(
            "DELETE FROM object_reservations WHERE user_id = ?1 AND digest = ?2 AND token = ?3",
            params![user, hash, token],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Releases capacity after a backend or integrity failure. Matching the
    /// token prevents an old request from cancelling a later reservation.
    pub(crate) fn cancel_object(&self, user: i64, hash: &str, token: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM object_reservations WHERE user_id = ?1 AND digest = ?2 AND token = ?3",
            params![user, hash, token],
        )?;
        Ok(())
    }

    pub fn open(path: &Path, registration: Registration) -> Result<Self> {
        Self::init(Connection::open(path)?, registration)
    }

    pub fn in_memory(registration: Registration) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, registration)
    }

    fn init(conn: Connection, registration: Registration) -> Result<Self> {
        // WAL with synchronous=FULL: a change the client was told is saved
        // survives a power cut.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        let secret = crypto::generate_key().map_err(|e| StoreError::Internal(e.to_string()))?;
        conn.execute("INSERT OR IGNORE INTO settings (name, value) VALUES ('secret', ?1)", params![secret.to_vec()])?;
        conn.execute("INSERT OR IGNORE INTO settings (name, value) VALUES ('epoch', ?1)", params![new_epoch()?])?;
        let epoch: Vec<u8> = conn.query_row("SELECT value FROM settings WHERE name = 'epoch'", [], |r| r.get(0))?;
        Ok(Self {
            conn: Mutex::new(conn),
            registration,
            epoch: crypto::encode(&epoch),
            page: Page::default(),
            limits: StorageLimits::default(),
        })
    }

    /// Another page size than the usual one; the tests use small ones.
    pub fn with_page(mut self, page: Page) -> Self {
        self.page = page;
        self
    }

    /// Applies deployment-specific storage ceilings.
    pub fn with_storage_limits(mut self, limits: StorageLimits) -> Self {
        self.limits = limits;
        self
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Writes a consistent copy of the whole database to `path`, in place of
    /// what was there. Safe while the server is running, from this or from
    /// another process.
    ///
    /// The copy gets a name of its own: if it is ever put back, devices see
    /// that the server is not the one they knew and send again what they have.
    pub fn backup(&self, path: &Path) -> Result<()> {
        let io = |e: std::io::Error| StoreError::Internal(e.to_string());
        let mut part = path.as_os_str().to_owned();
        part.push(".part");
        let part = Path::new(&part);
        if part.exists() {
            std::fs::remove_file(part).map_err(io)?;
        }
        self.conn().execute("VACUUM INTO ?1", params![part.to_str().ok_or(StoreError::Invalid("bad path"))?])?;
        let copy = Connection::open(part)?;
        copy.pragma_update(None, "synchronous", "FULL")?;
        // Reservations describe writes in this running process, not durable
        // objects, and must not become phantom usage after a restore.
        copy.execute("DELETE FROM object_reservations", [])?;
        copy.execute("INSERT OR REPLACE INTO settings (name, value) VALUES ('epoch', ?1)", params![new_epoch()?])?;
        copy.close().map_err(|(_, e)| e)?;
        std::fs::rename(part, path).map_err(io)
    }

    pub fn register(&self, request: &RegisterRequest) -> Result<()> {
        let username = normalize_username(&request.username)?;
        let (auth_key, kdf) = check_keys(&request.auth_key, &request.kdf, &request.wrapped_master_key)?;

        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let users: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        let allowed = match self.registration {
            Registration::Open => true,
            Registration::First => users == 0,
            Registration::Closed => false,
        };
        if !allowed {
            return Err(StoreError::RegistrationClosed);
        }
        let taken: Option<i64> =
            tx.query_row("SELECT id FROM users WHERE username = ?1", params![username], |r| r.get(0)).optional()?;
        if taken.is_some() {
            return Err(StoreError::UsernameTaken);
        }
        tx.execute(
            "INSERT INTO users (username, kdf, auth_hash, wrapped_master_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![username, kdf, hash(&auth_key).to_vec(), request.wrapped_master_key, now()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether a new account can be created right now.
    pub fn registration_open(&self) -> Result<bool> {
        Ok(match self.registration {
            Registration::Open => true,
            Registration::Closed => false,
            Registration::First => {
                self.conn().query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))? == 0
            }
        })
    }

    /// How a user's password is stretched. For a name nobody has, the answer
    /// is made up (the same each time), so the reply does not reveal which
    /// usernames exist.
    pub fn kdf_params(&self, username: &str) -> Result<KdfParams> {
        let username = normalize_username(username)?;
        let conn = self.conn();
        let stored: Option<String> =
            conn.query_row("SELECT kdf FROM users WHERE username = ?1", params![username], |r| r.get(0)).optional()?;
        if let Some(kdf) = stored {
            return serde_json::from_str(&kdf).map_err(|e| StoreError::Internal(e.to_string()));
        }
        let secret: Vec<u8> = conn.query_row("SELECT value FROM settings WHERE name = 'secret'", [], |r| r.get(0))?;
        let salt = Sha256::new().chain_update(&secret).chain_update(username.as_bytes()).finalize();
        Ok(KdfParams::with_salt(&salt[..16]))
    }

    pub fn login(&self, request: &LoginRequest) -> Result<LoginResponse> {
        let username = normalize_username(&request.username).map_err(|_| StoreError::Unauthorized)?;
        let auth_key = crypto::decode_key(&request.auth_key).map_err(|_| StoreError::Unauthorized)?;
        let conn = self.conn();
        type Row = (i64, Vec<u8>, String, Option<Vec<u8>>, u64);
        let user: Option<Row> = conn
            .query_row(
                "SELECT id, auth_hash, wrapped_master_key, totp_secret, totp_last_step FROM users WHERE username = ?1",
                params![username],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((user_id, auth_hash, wrapped_master_key, totp_secret, last_step)) = user else {
            return Err(StoreError::Unauthorized);
        };
        if !bool::from(hash(&auth_key).ct_eq(auth_hash.as_slice())) {
            return Err(StoreError::Unauthorized);
        }
        if let Some(secret) = totp_secret {
            let code =
                request.totp.as_deref().filter(|code| !code.trim().is_empty()).ok_or(StoreError::CodeRequired)?;
            let step = totp::verify(&secret, code, now_step(), last_step).ok_or(StoreError::WrongCode)?;
            conn.execute("UPDATE users SET totp_last_step = ?1 WHERE id = ?2", params![step, user_id])?;
        }
        let token = crypto::generate_key().map_err(|e| StoreError::Internal(e.to_string()))?;
        let id = crypto::random_bytes::<12>().map_err(|e| StoreError::Internal(e.to_string()))?;
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let now = now();
        conn.execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, id, device, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?3)",
            params![hash(&token).to_vec(), user_id, now, id, device_name(&request.device)],
        )?;
        Ok(LoginResponse { token: crypto::encode(&token), wrapped_master_key })
    }

    /// The account a session token belongs to.
    pub fn authenticate(&self, token: &str) -> Result<i64> {
        let token = hash(&crypto::decode_key(token).map_err(|_| StoreError::Unauthorized)?).to_vec();
        let conn = self.conn();
        let (user_id, last_used): (i64, i64) = conn
            .query_row("SELECT user_id, last_used_at FROM sessions WHERE token_hash = ?1", params![token], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or(StoreError::Unauthorized)?;
        let now = now();
        if now - last_used >= LAST_USED_STEP {
            conn.execute("UPDATE sessions SET last_used_at = ?1 WHERE token_hash = ?2", params![now, token])?;
        }
        Ok(user_id)
    }

    /// Every sign-in of the account: the one that asks, `token`, first, then
    /// the others, the most recently used first. A `device` name is taken
    /// for the one that asks if it has none yet, as those have that signed
    /// in before the server kept names.
    pub fn sessions(&self, user_id: i64, token: &str, device: &str) -> Result<Vec<SessionEntry>> {
        let token = hash(&crypto::decode_key(token).map_err(|_| StoreError::Unauthorized)?).to_vec();
        let conn = self.conn();
        let device = device_name(device);
        if !device.is_empty() {
            conn.execute(
                "UPDATE sessions SET device = ?1 WHERE token_hash = ?2 AND user_id = ?3 AND device = ''",
                params![device, token, user_id],
            )?;
        }
        let mut statement = conn.prepare(
            "SELECT id, device, created_at, last_used_at, token_hash = ?2 AS current FROM sessions
             WHERE user_id = ?1 ORDER BY current DESC, last_used_at DESC, created_at DESC",
        )?;
        let rows = statement.query_map(params![user_id, token], |r| {
            Ok(SessionEntry {
                id: r.get(0)?,
                device: r.get(1)?,
                created_at: r.get(2)?,
                last_used_at: r.get(3)?,
                current: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Ends one other sign-in of the account, the one the list calls `id`.
    /// Never the one that asks, `token`: that is what signing out is for,
    /// and a slip here must not lock the device that is being used.
    pub fn end_session(&self, user_id: i64, token: &str, id: &str) -> Result<()> {
        let token = hash(&crypto::decode_key(token).map_err(|_| StoreError::Unauthorized)?).to_vec();
        let conn = self.conn();
        let found: Option<bool> = conn
            .query_row(
                "SELECT token_hash = ?3 FROM sessions WHERE user_id = ?1 AND id = ?2",
                params![user_id, id, token],
                |r| r.get(0),
            )
            .optional()?;
        match found {
            Some(true) => Err(StoreError::Invalid("this is the sign-in you are using: sign out instead")),
            // One that is gone already is as ended as it was asked to be.
            None => Ok(()),
            Some(false) => {
                conn.execute(
                    "DELETE FROM sessions WHERE user_id = ?1 AND id = ?2 AND token_hash != ?3",
                    params![user_id, id, token],
                )?;
                Ok(())
            }
        }
    }

    /// The account's name, and whether two-step sign-in is on.
    pub fn account(&self, user_id: i64) -> Result<(String, bool)> {
        Ok(self.conn().query_row(
            "SELECT username, totp_secret IS NOT NULL FROM users WHERE id = ?1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// How many items the account holds on the server, those deleted left
    /// out. What they are is not the server's to know: notes, logins, tasks
    /// and contacts count alike.
    pub fn item_count(&self, user_id: i64) -> Result<u64> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM items WHERE user_id = ?1 AND deleted = 0",
            params![user_id],
            |r| r.get(0),
        )?)
    }

    /// Sets a new password. Every other session of the account ends; the one
    /// that asked, `token`, stays.
    pub fn change_password(&self, user_id: i64, token: &str, request: &PasswordRequest) -> Result<()> {
        let current = crypto::decode_key(&request.auth_key).map_err(|_| StoreError::Unauthorized)?;
        let (new_auth_key, kdf) = check_keys(&request.new_auth_key, &request.kdf, &request.wrapped_master_key)?;
        let token = crypto::decode_key(token).map_err(|_| StoreError::Unauthorized)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let auth_hash: Vec<u8> =
            tx.query_row("SELECT auth_hash FROM users WHERE id = ?1", params![user_id], |r| r.get(0))?;
        if !bool::from(hash(&current).ct_eq(auth_hash.as_slice())) {
            return Err(StoreError::Unauthorized);
        }
        tx.execute(
            "UPDATE users SET kdf = ?1, auth_hash = ?2, wrapped_master_key = ?3 WHERE id = ?4",
            params![kdf, hash(&new_auth_key).to_vec(), request.wrapped_master_key, user_id],
        )?;
        end_others(&tx, user_id, &token)?;
        tx.commit()?;
        Ok(())
    }

    /// Ends every session of the account but the one that asked, `token`.
    pub fn logout_others(&self, user_id: i64, token: &str) -> Result<()> {
        let token = crypto::decode_key(token).map_err(|_| StoreError::Unauthorized)?;
        end_others(&self.conn(), user_id, &token)
    }

    /// Starts turning two-step sign-in on: makes a secret for the
    /// authenticator app. It counts only once `totp_enable` saw a code made
    /// with it. Returns the secret as text, and as the address a QR code holds.
    pub fn totp_setup(&self, user_id: i64) -> Result<(String, String)> {
        let (username, enabled) = self.account(user_id)?;
        if enabled {
            return Err(StoreError::Invalid("two-step sign-in is already on"));
        }
        let secret = crypto::random_bytes::<{ totp::SECRET_LEN }>().map_err(|e| StoreError::Internal(e.to_string()))?;
        self.conn().execute("UPDATE users SET totp_pending = ?1 WHERE id = ?2", params![secret.to_vec(), user_id])?;
        Ok((totp::base32(&secret), totp::uri(&username, &secret)))
    }

    pub fn totp_enable(&self, user_id: i64, code: &str) -> Result<()> {
        let conn = self.conn();
        let pending: Option<Vec<u8>> =
            conn.query_row("SELECT totp_pending FROM users WHERE id = ?1", params![user_id], |r| r.get(0))?;
        let secret = pending.ok_or(StoreError::Invalid("two-step sign-in was not being set up"))?;
        let step = totp::verify(&secret, code, now_step(), 0).ok_or(StoreError::WrongCode)?;
        conn.execute(
            "UPDATE users SET totp_secret = ?1, totp_pending = NULL, totp_last_step = ?2 WHERE id = ?3",
            params![secret, step, user_id],
        )?;
        Ok(())
    }

    /// Turns two-step sign-in off, given a current code.
    pub fn totp_disable(&self, user_id: i64, code: &str) -> Result<()> {
        let conn = self.conn();
        let (secret, last_step): (Option<Vec<u8>>, u64) =
            conn.query_row("SELECT totp_secret, totp_last_step FROM users WHERE id = ?1", params![user_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let secret = secret.ok_or(StoreError::Invalid("two-step sign-in is not on"))?;
        totp::verify(&secret, code, now_step(), last_step).ok_or(StoreError::WrongCode)?;
        conn.execute("UPDATE users SET totp_secret = NULL, totp_last_step = 0 WHERE id = ?1", params![user_id])?;
        Ok(())
    }

    /// Turns two-step sign-in off without a code: for the person who runs the
    /// server, when the authenticator app is gone. Returns whether it was on.
    pub fn totp_reset(&self, username: &str) -> Result<bool> {
        let username = normalize_username(username)?;
        let changed = self.conn().execute(
            "UPDATE users SET totp_secret = NULL, totp_pending = NULL, totp_last_step = 0
             WHERE username = ?1 AND totp_secret IS NOT NULL",
            params![username],
        )?;
        Ok(changed > 0)
    }

    pub fn logout(&self, token: &str) -> Result<()> {
        if let Ok(token) = crypto::decode_key(token) {
            self.conn().execute("DELETE FROM sessions WHERE token_hash = ?1", params![hash(&token).to_vec()])?;
        }
        Ok(())
    }

    /// One round of sync, all or nothing.
    ///
    /// A change is applied only if the item is still at the revision the
    /// client based it on. Otherwise it is refused and the current version is
    /// returned, for the client to merge or to keep both.
    ///
    /// What is new comes a page at a time, oldest change first. An answer
    /// that is not the last says `more`, and its cursor is where it stopped.
    pub fn sync(&self, user_id: i64, request: &SyncRequest) -> Result<SyncResponse> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut seq: u64 = tx.query_row("SELECT seq FROM users WHERE id = ?1", params![user_id], |r| r.get(0))?;
        let mut response = SyncResponse::default();
        let mut usage = if request.changes.is_empty() {
            None
        } else {
            clear_stale_reservations(&tx)?;
            Some((storage_usage(&tx, Some(user_id))?, storage_usage(&tx, None)?))
        };

        {
            let mut newer = tx.prepare(
                "SELECT id, rev, deleted, blob FROM items WHERE user_id = ?1 AND rev > ?2 ORDER BY rev LIMIT ?3",
            )?;
            let limit = i64::try_from(self.page.items.max(1)).unwrap_or(i64::MAX).saturating_add(1);
            let rows = newer.query_map(params![user_id, request.since, limit], row_to_item)?;
            let mut bytes = 0usize;
            for item in rows {
                let item = item?;
                bytes = bytes.saturating_add(item.blob.len());
                let full = response.items.len() >= self.page.items.max(1) || bytes > self.page.bytes;
                if full && !response.items.is_empty() {
                    response.more = true;
                    break;
                }
                response.items.push(item);
            }
        }
        // Where this page stops; what was accepted below is numbered after it.
        let page_end = response.items.last().map(|item| item.rev).filter(|_| response.more);

        for change in &request.changes {
            if change.id.is_empty() || change.id.len() > 64 || !change.id.is_ascii() {
                return Err(StoreError::Invalid("bad item id"));
            }
            // A deletion comes with a blob too: the proof, sealed by the
            // device, that it was a device that deleted the item.
            let blob = if change.deleted && change.blob.is_empty() {
                Vec::new()
            } else {
                crypto::decode(&change.blob).map_err(|_| StoreError::Invalid("bad item blob"))?
            };
            let current: Option<(u64, bool, Vec<u8>)> = tx
                .query_row(
                    "SELECT rev, deleted, blob FROM items WHERE user_id = ?1 AND id = ?2",
                    params![user_id, change.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let current_rev = current.as_ref().map_or(0, |c| c.0);

            if current_rev == change.base_rev {
                let old_bytes = current.as_ref().map_or(0, |c| c.2.len());
                let new_item = current.is_none();
                let (account, server) = usage.as_mut().expect("changes have storage usage");
                account.add_revision(old_bytes, blob.len(), new_item)?;
                server.add_revision(old_bytes, blob.len(), new_item)?;
                self.limits.check(*account, *server)?;

                seq += 1;
                tx.execute(
                    "INSERT INTO items (user_id, id, rev, deleted, blob) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (user_id, id) DO UPDATE SET rev = ?3, deleted = ?4, blob = ?5",
                    params![user_id, change.id, seq, change.deleted, blob],
                )?;
                tx.execute(
                    "INSERT INTO revisions (user_id, id, rev, deleted, blob, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![user_id, change.id, seq, change.deleted, blob, now()],
                )?;
                response.accepted.push(Accepted { id: change.id.clone(), rev: seq });
                continue;
            }
            match current {
                // The very same change again: its first answer got lost.
                Some((rev, deleted, stored)) if deleted == change.deleted && stored == blob => {
                    response.accepted.push(Accepted { id: change.id.clone(), rev });
                }
                Some((rev, deleted, stored)) => {
                    let blob = crypto::encode(&stored);
                    response.conflicts.push(ServerItem { id: change.id.clone(), rev, deleted, blob });
                }
                // The client believes we have this item and we do not.
                None => response.conflicts.push(ServerItem {
                    id: change.id.clone(),
                    rev: 0,
                    deleted: true,
                    blob: String::new(),
                }),
            }
        }

        // An item accepted above is not news to the client that sent it.
        response.items.retain(|item| !response.accepted.iter().any(|a| a.id == item.id));
        tx.execute("UPDATE users SET seq = ?1 WHERE id = ?2", params![seq, user_id])?;
        tx.commit()?;
        response.cursor = page_end.unwrap_or(seq);
        response.epoch = self.epoch.clone();
        Ok(response)
    }

    /// Every version of an item the server has ever accepted, newest first.
    pub fn revisions(&self, user_id: i64, item_id: &str) -> Result<Vec<Revision>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT rev, deleted, blob, created_at FROM revisions WHERE user_id = ?1 AND id = ?2 ORDER BY rev DESC",
        )?;
        let rows = statement.query_map(params![user_id, item_id], |r| {
            Ok(Revision {
                rev: r.get(0)?,
                deleted: r.get(1)?,
                blob: crypto::encode(&r.get::<_, Vec<u8>>(2)?),
                created_at: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn row_to_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<ServerItem> {
    Ok(ServerItem {
        id: row.get(0)?,
        rev: row.get(1)?,
        deleted: row.get(2)?,
        blob: crypto::encode(&row.get::<_, Vec<u8>>(3)?),
    })
}

/// Later additions to the tables, applied once to a database made before them.
fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // An older program must not write to tables a newer one has changed.
    if version > SCHEMA_VERSION {
        return Err(StoreError::Internal(format!(
            "this database was last used by a newer mysync (layout {version}, this one knows {SCHEMA_VERSION}): \
             run the newer mysync, or put back a backup made before the update"
        )));
    }
    if version < 1 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE users ADD COLUMN totp_secret BLOB;
             ALTER TABLE users ADD COLUMN totp_pending BLOB;
             ALTER TABLE users ADD COLUMN totp_last_step INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version = 1;
             COMMIT;",
        )?;
    }
    if version < 2 {
        // Sessions get a name to be listed and ended by, the device's own
        // word for itself, and the time they were last used. Those that
        // exist already stay signed in, without a device name.
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE sessions ADD COLUMN id TEXT NOT NULL DEFAULT '';
             ALTER TABLE sessions ADD COLUMN device TEXT NOT NULL DEFAULT '';
             ALTER TABLE sessions ADD COLUMN last_used_at INTEGER NOT NULL DEFAULT 0;
             UPDATE sessions SET id = lower(hex(randomblob(12)));
             PRAGMA user_version = 2;
             COMMIT;",
        )?;
    }
    if version < 3 {
        // Object writes reserve quota before leaving SQLite for the disk or
        // remote backend. Existing objects are already complete and need no
        // reservation rows.
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS object_reservations (
                 user_id INTEGER NOT NULL REFERENCES users(id),
                 digest TEXT NOT NULL,
                 bytes INTEGER NOT NULL,
                 token TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 PRIMARY KEY (user_id, digest)
             ) WITHOUT ROWID;
             PRAGMA user_version = 3;
             COMMIT;",
        )?;
    }
    Ok(())
}

impl StorageLimits {
    fn check(&self, account: StorageUsage, server: StorageUsage) -> Result<()> {
        let checks = [
            (account.bytes, self.account_bytes, "account storage quota exceeded"),
            (server.bytes, self.server_bytes, "server storage quota exceeded"),
            (account.objects, self.account_objects, "account object quota exceeded"),
            (server.objects, self.server_objects, "server object quota exceeded"),
            (account.items, self.account_items, "account item quota exceeded"),
            (server.items, self.server_items, "server item quota exceeded"),
            (account.revisions, self.account_revisions, "account revision quota exceeded"),
            (server.revisions, self.server_revisions, "server revision quota exceeded"),
        ];
        checks
            .into_iter()
            .find(|(used, limit, _)| used > limit)
            .map_or(Ok(()), |(_, _, message)| Err(StoreError::StorageLimit(message)))
    }
}

impl StorageUsage {
    fn add_object(&mut self, bytes: u64) -> Result<()> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(StoreError::StorageLimit("storage quota exceeded"))?;
        self.objects = self.objects.checked_add(1).ok_or(StoreError::StorageLimit("object quota exceeded"))?;
        Ok(())
    }

    /// Replacing an item changes the current-item bytes and appends the same
    /// new blob to history. A first version also consumes an item row.
    fn add_revision(&mut self, old_bytes: usize, new_bytes: usize, new_item: bool) -> Result<()> {
        let old_bytes = u64::try_from(old_bytes).map_err(|_| StoreError::StorageLimit("storage quota exceeded"))?;
        let new_bytes = u64::try_from(new_bytes).map_err(|_| StoreError::StorageLimit("storage quota exceeded"))?;
        self.bytes = self
            .bytes
            .checked_sub(old_bytes)
            .and_then(|bytes| bytes.checked_add(new_bytes))
            .and_then(|bytes| bytes.checked_add(new_bytes))
            .ok_or(StoreError::StorageLimit("storage quota exceeded"))?;
        if new_item {
            self.items = self.items.checked_add(1).ok_or(StoreError::StorageLimit("item quota exceeded"))?;
        }
        self.revisions = self.revisions.checked_add(1).ok_or(StoreError::StorageLimit("revision quota exceeded"))?;
        Ok(())
    }
}

/// Counts every representation that consumes the bounded stores. Pending
/// objects are included so concurrent uploads cannot all pass the same check.
fn storage_usage(conn: &Connection, user: Option<i64>) -> Result<StorageUsage> {
    let (bytes, objects, items, revisions): (i64, i64, i64, i64) = conn.query_row(
        "SELECT
             COALESCE((SELECT SUM(bytes) FROM file_objects WHERE ?1 IS NULL OR user_id = ?1), 0) +
             COALESCE((SELECT SUM(bytes) FROM object_reservations WHERE ?1 IS NULL OR user_id = ?1), 0) +
             COALESCE((SELECT SUM(length(blob)) FROM items WHERE ?1 IS NULL OR user_id = ?1), 0) +
             COALESCE((SELECT SUM(length(blob)) FROM revisions WHERE ?1 IS NULL OR user_id = ?1), 0),
             (SELECT COUNT(*) FROM file_objects WHERE ?1 IS NULL OR user_id = ?1) +
             (SELECT COUNT(*) FROM object_reservations WHERE ?1 IS NULL OR user_id = ?1),
             (SELECT COUNT(*) FROM items WHERE ?1 IS NULL OR user_id = ?1),
             (SELECT COUNT(*) FROM revisions WHERE ?1 IS NULL OR user_id = ?1)",
        params![user],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let nonnegative =
        |value: i64| u64::try_from(value).map_err(|_| StoreError::Internal("negative persistent-storage usage".into()));
    Ok(StorageUsage {
        bytes: nonnegative(bytes)?,
        objects: nonnegative(objects)?,
        items: nonnegative(items)?,
        revisions: nonnegative(revisions)?,
    })
}

fn clear_stale_reservations(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM object_reservations WHERE created_at < ?1",
        params![now().saturating_sub(OBJECT_RESERVATION_MS)],
    )?;
    Ok(())
}

/// Checks what a client sends for a password: returns the auth key and the
/// parameters as stored.
fn check_keys(auth_key: &str, kdf: &KdfParams, wrapped_master_key: &str) -> Result<(crypto::Key, String)> {
    let auth_key = crypto::decode_key(auth_key).map_err(|_| StoreError::Invalid("bad auth key"))?;
    if kdf.algorithm != KdfParams::ALGORITHM || crypto::decode(&kdf.salt).is_err() {
        return Err(StoreError::Invalid("bad key derivation parameters"));
    }
    if wrapped_master_key.is_empty() || wrapped_master_key.len() > 1024 {
        return Err(StoreError::Invalid("bad wrapped key"));
    }
    let kdf = serde_json::to_string(kdf).map_err(|e| StoreError::Internal(e.to_string()))?;
    Ok((auth_key, kdf))
}

/// Ends every session of the account but the one whose token is given.
fn end_others(conn: &Connection, user_id: i64, token: &[u8]) -> Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token_hash != ?2",
        params![user_id, hash(token).to_vec()],
    )?;
    Ok(())
}

/// A device's name as it is kept: one short line.
fn device_name(said: &str) -> String {
    said.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(DEVICE_CHARS).collect()
}

fn new_epoch() -> Result<Vec<u8>> {
    Ok(crypto::generate_key().map_err(|e| StoreError::Internal(e.to_string()))?[..16].to_vec())
}

fn now_step() -> u64 {
    totp::step_at((now() / 1000) as u64)
}

fn normalize_username(username: &str) -> Result<String> {
    let name = username.trim().to_lowercase();
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-@+".contains(c);
    if name.is_empty() || name.len() > 64 || !name.chars().all(allowed) {
        return Err(StoreError::Invalid("bad username"));
    }
    Ok(name)
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mysync_core::protocol::Change;

    fn unlimited() -> StorageLimits {
        StorageLimits {
            account_bytes: u64::MAX,
            server_bytes: u64::MAX,
            account_objects: u64::MAX,
            server_objects: u64::MAX,
            account_items: u64::MAX,
            server_items: u64::MAX,
            account_revisions: u64::MAX,
            server_revisions: u64::MAX,
        }
    }

    fn account(store: &Store, username: &str) -> i64 {
        let request = RegisterRequest {
            username: username.into(),
            kdf: KdfParams::with_salt(b"0123456789abcdef"),
            auth_key: crypto::encode(&[1; 32]),
            wrapped_master_key: "wrapped".into(),
        };
        store.register(&request).unwrap();
        store.conn().query_row("SELECT id FROM users WHERE username = ?1", params![username], |r| r.get(0)).unwrap()
    }

    fn change(id: &str, base_rev: u64, bytes: &[u8]) -> Change {
        Change { id: id.into(), base_rev, deleted: false, blob: crypto::encode(bytes) }
    }

    #[test]
    fn object_count_is_reserved_before_persistence() {
        let mut limits = unlimited();
        limits.account_objects = 1;
        let store = Store::in_memory(Registration::Open).unwrap().with_storage_limits(limits);
        let user = account(&store, "ada");

        let ObjectReservation::New(token) = store.reserve_object(user, "first", 6).unwrap() else {
            panic!("a new object must reserve capacity")
        };
        assert!(matches!(
            store.reserve_object(user, "first", 6),
            Err(StoreError::Busy("this object is already being stored"))
        ));
        store.complete_object(user, "first", 6, &token).unwrap();
        assert_eq!(store.reserve_object(user, "first", 6).unwrap(), ObjectReservation::Existing);
        assert_eq!(
            store.reserve_object(user, "second", 1).unwrap_err(),
            StoreError::StorageLimit("account object quota exceeded")
        );
    }

    #[test]
    fn pending_objects_count_toward_global_bytes() {
        let mut limits = unlimited();
        limits.server_bytes = 10;
        let store = Store::in_memory(Registration::Open).unwrap().with_storage_limits(limits);
        let (first, second) = (account(&store, "ada"), account(&store, "grace"));
        let ObjectReservation::New(token) = store.reserve_object(first, "object", 6).unwrap() else {
            panic!("a new object must reserve capacity")
        };
        let request = SyncRequest { since: 0, changes: vec![change("note", 0, &[1, 2, 3])] };

        assert_eq!(
            store.sync(second, &request).unwrap_err(),
            StoreError::StorageLimit("server storage quota exceeded")
        );
        store.cancel_object(first, "object", &token).unwrap();
        assert_eq!(store.sync(second, &request).unwrap().accepted.len(), 1);
        assert_eq!(
            store.reserve_object(first, "object", 6).unwrap_err(),
            StoreError::StorageLimit("server storage quota exceeded")
        );
    }

    #[test]
    fn sync_quota_rejection_is_atomic_and_retries_work() {
        let mut limits = unlimited();
        limits.account_items = 1;
        limits.account_revisions = 1;
        let store = Store::in_memory(Registration::Open).unwrap().with_storage_limits(limits);
        let user = account(&store, "ada");
        let too_many = SyncRequest { since: 0, changes: vec![change("first", 0, &[1]), change("second", 0, &[2])] };

        assert_eq!(store.sync(user, &too_many).unwrap_err(), StoreError::StorageLimit("account item quota exceeded"));
        assert_eq!(store.item_count(user).unwrap(), 0);
        assert!(store.revisions(user, "first").unwrap().is_empty());

        let first = SyncRequest { since: 0, changes: vec![change("first", 0, &[1])] };
        assert_eq!(store.sync(user, &first).unwrap().accepted.len(), 1);
        assert_eq!(store.sync(user, &first).unwrap().accepted[0].rev, 1);
        assert_eq!(store.revisions(user, "first").unwrap().len(), 1);

        let update = SyncRequest { since: 1, changes: vec![change("first", 1, &[2])] };
        assert_eq!(store.sync(user, &update).unwrap_err(), StoreError::StorageLimit("account revision quota exceeded"));
        assert_eq!(store.revisions(user, "first").unwrap().len(), 1);
    }
}
