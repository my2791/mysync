//! Storage: accounts, sessions and the encrypted items.
//!
//! The item store is append-only in spirit: `items` holds the current version
//! of each item, and every version ever accepted is also kept in `revisions`,
//! so a bad edit or an unwanted deletion can always be looked up again.

use crate::totp;
use mysync_core::crypto::{self, KdfParams};
use mysync_core::protocol::{
    Accepted, LoginRequest, LoginResponse, PasswordRequest, RegisterRequest, Revision, RevisionPage, ServerItem,
    SessionEntry, SyncRequest, SyncResponse,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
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
    /// The password was right, but the account has signed in too often just now (429).
    LoginLimited(std::time::Duration),
    /// Registration is closed (403).
    RegistrationClosed,
    /// The username is taken (409).
    UsernameTaken,
    /// A limit on what is stored would be passed (507); see `StorageLimits`.
    StorageFull(&'static str),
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
    /// Only while no account exists yet; the server must enable this explicitly.
    First,
    Closed,
}

/// The name under which an item is put down as given up, among the
/// chunks, which go by their digests: no digest has a colon.
fn item_given_up(id: &str) -> String {
    format!("item:{id}")
}

/// What became of a request to remove chunks; see `Store::queue_removals`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Queued {
    Done,
    /// The file is not deleted.
    Live,
    /// The account has changed since the device last synced.
    Behind,
    /// The account has given up as much of what the server never had as
    /// is remembered (`GIVEN_UP_MOST`).
    Later,
}

pub struct Store {
    conn: Mutex<Connection>,
    registration: Registration,
    /// Names this database; see `SyncResponse::epoch`.
    epoch: String,
    /// The most stored data one sync or revision answer carries; see `Page`.
    page: Page,
    limits: StorageLimits,
    /// What each account stores, in bytes; kept only where there is a limit.
    usage: Mutex<HashMap<i64, u64>>,
    /// How long after a backup's copy of the database was made its chunks
    /// may still be on their way to the backup, in milliseconds.
    snapshot_hold: i64,
    /// How long what a device gave up is not taken again, in milliseconds,
    /// and how much of it is remembered; see `GIVEN_UP_HOLD`.
    given_up_hold: i64,
    given_up_most: usize,
}

/// What a device has asked to have removed is not taken again for this
/// long: the chunks it named, and the item it says they were for, where
/// the server has never had that item.
///
/// The request that brings a chunk, or the one that makes the item, may
/// still be on its way: sent before the device gave it up, and held up
/// since, as by a proxy that passes a request on only once it has all of
/// it. The server cannot see such a request, and the device has no way to
/// call it back. Arriving after the removal, the chunk would be stored
/// with nothing on any device to name it, and count toward the account's
/// limit for good; the item would be one whose data is gone. So the
/// removal itself, in its one transaction, puts down what it gave up, and
/// from then on neither is taken, whenever it arrives.
///
/// Nothing else ever sends either. A chunk is sealed with a key made for
/// its upload alone, so no other upload, not one of the same file either,
/// comes to the same digest. And a device names an item only where it
/// made the item itself, under an id drawn for it, and has nothing of it
/// left: no device holds that item, and none comes to that id again. (An
/// item is not given up just for having its chunks removed. A device
/// that still holds it, deleted, sends the deletion; and the copy kept of
/// a version after a conflict has an id that follows from its content,
/// which another device may come to as well.) A week is far longer than
/// anything keeps a request under way.
pub const GIVEN_UP_HOLD: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// The most one account is remembered to have given up of what the
/// server never had: chunks that were not stored when their removal was
/// asked, and items. As many as the chunks of four of the largest files
/// there can be; a device names few, those of an upload that were on
/// their way or refused when it stopped. Each costs a row and counts
/// toward no limit, and a request can name any number of them, so there
/// is an end to them. Past it nothing is forgotten early, or what was
/// given up could be taken after all: a removal waits until what is
/// remembered is old enough to go (`Queued::Later`).
///
/// A chunk that was stored is always remembered: there are only as many
/// of those as the account has stored and had removed, within the time.
pub const GIVEN_UP_MOST: usize = 4 * 65_536;

/// A backup is given this long to copy the chunks its database lists
/// before one of them is removed: see `Store::due_removals`.
pub const SNAPSHOT_HOLD: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// How much may be stored, in bytes: by one account, and by all together.
/// `None` is no limit, which is how a server starts unless it is told
/// otherwise: nothing is removed but the chunks of files deleted for good,
/// so an account that reached a limit nobody chose for it would stop
/// syncing until somebody raised it.
///
/// What counts is what the server keeps for good: every version of every
/// item, the current ones a second time, the files' chunks, and `ROW_BYTES`
/// for each of them, so that empty ones are not free.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageLimits {
    pub account: Option<u64>,
    pub server: Option<u64>,
}

impl StorageLimits {
    fn any(&self) -> bool {
        self.account.is_some() || self.server.is_some()
    }
}

/// What a row is counted as beside its contents: its ids, its numbers and
/// its place in the index.
const ROW_BYTES: u64 = 128;

const ACCOUNT_FULL: &str = "the server has no more room for this account; nothing is lost on this device, \
     and it is sent once whoever runs the server allows more";
const SERVER_FULL: &str = "the server has no more room; nothing is lost on this device, \
     and it is sent once whoever runs the server allows more";

/// How much stored data one answer carries: so many items, or so many bytes
/// of them, whichever comes first, and always at least one. The device asks
/// again for the rest.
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

impl Page {
    fn full(&self, items: usize, bytes: usize, next_bytes: usize) -> bool {
        items >= self.items.max(1) || bytes.saturating_add(next_bytes) > self.bytes
    }
}

/// The newest layout of the tables this program knows; see `migrate`.
const SCHEMA_VERSION: i64 = 2;

/// How stale a session's "last used" may get before it is written again:
/// a write on every request would cost each sync a second trip to the disk.
const LAST_USED_STEP: i64 = 5 * 60 * 1000;

/// The most sign-ins one account keeps. One more ends the one that was used
/// longest ago, so the table cannot grow without end. Far more than anybody
/// has: every app on every device is one, and so is every browser.
pub const MAX_SESSIONS_PER_ACCOUNT: i64 = 100;

/// How long the code for a new authenticator app may take to come, after the
/// password that started setting it up.
const TOTP_SETUP_LIFETIME: i64 = 10 * 60 * 1000;

/// What marks a secret that waits for its first code as made after the
/// password was given; see `pending_secret`.
const PENDING_PROVED: u8 = 1;

/// The most characters of a device's name that are kept.
const DEVICE_CHARS: usize = 60;

/// How many of the places an account's devices were last seen at are kept.
const KNOWN_ADDRESSES: i64 = 16;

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
CREATE INDEX IF NOT EXISTS sessions_by_user ON sessions (user_id);
CREATE TABLE IF NOT EXISTS known_addresses (
    user_id INTEGER NOT NULL REFERENCES users(id),
    address BLOB NOT NULL,
    last_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, address)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS file_objects (
    user_id INTEGER NOT NULL REFERENCES users(id),
    digest TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    PRIMARY KEY (user_id, digest)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS object_removals (
    user_id INTEGER NOT NULL REFERENCES users(id),
    digest TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    queued_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, digest)
) WITHOUT ROWID;
-- What devices have asked to have removed; see GIVEN_UP_HOLD. `name` is a
-- chunk's digest, or `item:` and the id of an item. `stored` is 1 for a
-- chunk the account had; see GIVEN_UP_MOST.
CREATE TABLE IF NOT EXISTS given_up (
    user_id INTEGER NOT NULL REFERENCES users(id),
    name TEXT NOT NULL,
    given_up_at INTEGER NOT NULL,
    stored INTEGER NOT NULL,
    PRIMARY KEY (user_id, name)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS given_up_by_time ON given_up (given_up_at);
CREATE INDEX IF NOT EXISTS given_up_never_stored ON given_up (user_id) WHERE stored = 0;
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

    /// Notes that the account has the chunk `hash`. `charged` is what
    /// `charge_object` took for it; it is given back if the chunk was there
    /// already, as when two uploads of it ran at once. A chunk that was
    /// waiting to be removed is wanted again: it no longer waits, and is
    /// counted once.
    pub(crate) fn record_object(&self, user: i64, hash: &str, size: usize, charged: u64) -> Result<()> {
        let noted = (|| {
            let mut conn = self.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let added =
                tx.execute("INSERT OR IGNORE INTO file_objects VALUES (?1,?2,?3)", params![user, hash, size])?;
            let waiting =
                tx.execute("DELETE FROM object_removals WHERE user_id=?1 AND digest=?2", params![user, hash])?;
            tx.commit()?;
            Ok::<_, StoreError>((added == 1, waiting == 1))
        })();
        let (added, waiting) = noted.inspect_err(|_| self.refund(user, charged))?;
        // Counted already: as stored, or as waiting to be removed.
        if !added || waiting {
            self.refund(user, charged);
        }
        Ok(())
    }

    /// Takes chunks of a file that was deleted for good off the account's
    /// list and puts them down to be removed from where they are kept
    /// (`due_removals`). They count toward a limit until they are really
    /// gone.
    ///
    /// Which chunks a file has, and that no other file uses them, is the
    /// device's reading: the server cannot tell. So nothing is done unless
    /// the device has followed the account to this very moment: `seen` is
    /// its sync cursor and `epoch` the database it got it from. If anything
    /// has changed since, a file that shares one of the chunks may be back,
    /// restored on another device, and the device has to sync and look
    /// again (`Behind`). Checked and done in one transaction, as a sync is:
    /// no change slips in between. Likewise for an item that is live
    /// (`Live`): only one that is deleted here, or that never came, has no
    /// device holding it.
    ///
    /// `gives_up` is an item the chunks were for, which the device sent to
    /// the server without hearing back, and of which it kept nothing. The
    /// server gives it up with them: see `GIVEN_UP_HOLD`.
    pub(crate) fn queue_removals(
        &self,
        user: i64,
        item: &str,
        gives_up: Option<&str>,
        digests: &[String],
        seen: u64,
        epoch: &str,
    ) -> Result<Queued> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM items WHERE user_id=?1 AND id IN (?2, ?3) AND deleted=0)",
            params![user, item, gives_up.unwrap_or(item)],
            |r| r.get(0),
        )?;
        if live {
            return Ok(Queued::Live);
        }
        let seq: u64 = tx.query_row("SELECT seq FROM users WHERE id = ?1", params![user], |r| r.get(0))?;
        if seq != seen || epoch != self.epoch {
            return Ok(Queued::Behind);
        }
        // Read once the database is this request's alone: a backup that
        // wrote its time before sees the chunk as queued after it.
        let queued_at = now();
        // Which of them the account had: stored, or waiting to be removed.
        let mut stored = Vec::with_capacity(digests.len());
        for digest in digests {
            tx.execute(
                "INSERT OR IGNORE INTO object_removals (user_id, digest, bytes, queued_at)
                 SELECT user_id, digest, bytes, ?3 FROM file_objects WHERE user_id=?1 AND digest=?2",
                params![user, digest, queued_at],
            )?;
            tx.execute("DELETE FROM file_objects WHERE user_id=?1 AND digest=?2", params![user, digest])?;
            let had: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM object_removals WHERE user_id=?1 AND digest=?2)",
                params![user, digest],
                |r| r.get(0),
            )?;
            stored.push(had);
        }
        // Given up from here on, whether it was here or not: the chunks,
        // and the item the device names, where the server has never had
        // it. One it has had has a revision, and nothing makes it anew.
        // See `GIVEN_UP_HOLD`.
        let item = match gives_up {
            Some(id) => {
                let had: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM items WHERE user_id=?1 AND id=?2)",
                    params![user, id],
                    |r| r.get(0),
                )?;
                (!had).then(|| item_given_up(id))
            }
            None => None,
        };
        tx.execute(
            "DELETE FROM given_up WHERE given_up_at <= ?1",
            params![queued_at.saturating_sub(self.given_up_hold)],
        )?;
        let item = item.iter().map(|name| (name, false));
        for (name, stored) in digests.iter().zip(stored).chain(item) {
            // Asked once more, a chunk that was stored the first time still was.
            tx.execute(
                "INSERT INTO given_up (user_id, name, given_up_at, stored) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (user_id, name) DO UPDATE SET given_up_at = ?3, stored = MAX(stored, ?4)",
                params![user, name, queued_at, stored],
            )?;
        }
        let never_stored: usize =
            tx.query_row("SELECT COUNT(*) FROM given_up WHERE user_id=?1 AND stored = 0", params![user], |r| r.get(0))?;
        if never_stored > self.given_up_most {
            // Nothing of the above is done: the transaction ends here.
            return Ok(Queued::Later);
        }
        tx.commit()?;
        Ok(Queued::Done)
    }

    /// Whether a device has asked for this chunk of `user` to be removed,
    /// not long ago: then an upload of it is one that was given up, and is
    /// not taken (`GIVEN_UP_HOLD`).
    pub(crate) fn given_up(&self, user: i64, hash: &str) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM given_up WHERE user_id=?1 AND name=?2 AND given_up_at > ?3)",
            params![user, hash, now().saturating_sub(self.given_up_hold)],
            |r| r.get(0),
        )?)
    }

    /// Up to when a chunk must have been put down to be removed now. One
    /// that a backup under way may still have to copy waits: the backup's
    /// copy of the database, made at `snapshot_at`, lists every chunk that
    /// was queued after it.
    fn removable_before(&self, conn: &Connection) -> Result<i64> {
        let snapshot: Option<i64> =
            conn.query_row("SELECT value FROM settings WHERE name = 'snapshot_at'", [], |r| r.get(0)).optional()?;
        // Queued before this: on no backup's list, or on one that is done by now.
        Ok(match snapshot {
            Some(at) if now().saturating_sub(at) < self.snapshot_hold => at,
            _ => i64::MAX,
        })
    }

    /// Chunks that can be removed now, of `user` or of every account, at
    /// most `limit` of them.
    pub(crate) fn due_removals(&self, user: Option<i64>, limit: usize) -> Result<Vec<(i64, String)>> {
        let conn = self.conn();
        let before = self.removable_before(&conn)?;
        let mut statement = conn.prepare(
            "SELECT user_id, digest FROM object_removals
             WHERE (?1 IS NULL OR user_id = ?1) AND queued_at < ?2 ORDER BY user_id, digest LIMIT ?3",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = statement.query_map(params![user, before, limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Which of these chunks of `user` can still be removed now: one that
    /// was stored again since it was listed no longer waits.
    pub(crate) fn still_due(&self, user: i64, digests: &[String]) -> Result<Vec<String>> {
        let conn = self.conn();
        let before = self.removable_before(&conn)?;
        let mut statement = conn.prepare(
            "SELECT EXISTS(SELECT 1 FROM object_removals WHERE user_id=?1 AND digest=?2 AND queued_at < ?3)",
        )?;
        let mut due = Vec::new();
        for digest in digests {
            if statement.query_row(params![user, digest, before], |r| r.get(0))? {
                due.push(digest.clone());
            }
        }
        Ok(due)
    }

    /// The chunks are gone from where they were kept: they are forgotten,
    /// and the account has their room back.
    pub(crate) fn confirm_removals(&self, user: i64, digests: &[String]) -> Result<()> {
        let mut freed = 0u64;
        {
            let mut conn = self.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for digest in digests {
                let bytes: Option<u64> = tx
                    .query_row(
                        "SELECT bytes FROM object_removals WHERE user_id=?1 AND digest=?2",
                        params![user, digest],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(bytes) = bytes {
                    tx.execute("DELETE FROM object_removals WHERE user_id=?1 AND digest=?2", params![user, digest])?;
                    freed = freed.saturating_add(bytes).saturating_add(ROW_BYTES);
                }
            }
            tx.commit()?;
        }
        if self.limits.any() {
            self.refund(user, freed);
        }
        Ok(())
    }

    /// How many chunks wait to be removed, for all accounts.
    pub fn waiting_removals(&self) -> Result<u64> {
        Ok(self.conn().query_row("SELECT COUNT(*) FROM object_removals", [], |r| r.get(0))?)
    }

    /// Takes the room for a chunk of `size` bytes out of what the account
    /// and the server may store, before the chunk is written anywhere, so
    /// that uploads under way at the same time cannot all fit in the room
    /// left for one. Returns what was taken: `record_object` keeps it, and
    /// `refund` gives it back when the chunk was not stored after all.
    pub(crate) fn charge_object(&self, user: i64, size: usize) -> Result<u64> {
        if !self.limits.any() {
            return Ok(0);
        }
        let bytes = (size as u64).saturating_add(ROW_BYTES);
        let mut usage = self.usage();
        self.room(&usage, user, bytes as i128)?;
        let used = usage.entry(user).or_default();
        *used = used.saturating_add(bytes);
        Ok(bytes)
    }

    pub(crate) fn refund(&self, user: i64, bytes: u64) {
        if bytes > 0 {
            let mut usage = self.usage();
            let used = usage.entry(user).or_default();
            *used = used.saturating_sub(bytes);
        }
    }

    fn usage(&self) -> std::sync::MutexGuard<'_, HashMap<i64, u64>> {
        self.usage.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Whether `more` bytes for `user` still fit. What makes an account
    /// smaller always does, also for one that is over a limit set later.
    fn room(&self, usage: &HashMap<i64, u64>, user: i64, more: i128) -> Result<()> {
        if more <= 0 {
            return Ok(());
        }
        let fits = |used: u64, limit: Option<u64>| limit.is_none_or(|limit| used as i128 + more <= limit as i128);
        if !fits(usage.get(&user).copied().unwrap_or(0), self.limits.account) {
            return Err(StoreError::StorageFull(ACCOUNT_FULL));
        }
        if !fits(usage.values().fold(0u64, |sum, used| sum.saturating_add(*used)), self.limits.server) {
            return Err(StoreError::StorageFull(SERVER_FULL));
        }
        Ok(())
    }

    /// Sets how much may be stored. Where there is a limit, what each
    /// account stores is added up once, here, and kept up from then on:
    /// counting it again at every sync would read the whole database each time.
    pub fn with_storage_limits(mut self, limits: StorageLimits) -> Result<Self> {
        let mut usage = HashMap::new();
        if limits.any() {
            let conn = self.conn();
            let mut statement = conn.prepare(
                "SELECT user_id, SUM(bytes) FROM (
                     SELECT user_id, COALESCE(SUM(length(blob)), 0) + COUNT(*) * ?1 AS bytes FROM items GROUP BY user_id
                     UNION ALL
                     SELECT user_id, COALESCE(SUM(length(blob)), 0) + COUNT(*) * ?1 FROM revisions GROUP BY user_id
                     UNION ALL
                     SELECT user_id, COALESCE(SUM(bytes), 0) + COUNT(*) * ?1 FROM file_objects GROUP BY user_id
                     UNION ALL
                     SELECT user_id, COALESCE(SUM(bytes), 0) + COUNT(*) * ?1 FROM object_removals GROUP BY user_id
                 ) GROUP BY user_id",
            )?;
            let rows = statement.query_map(params![ROW_BYTES], |r| Ok((r.get(0)?, r.get(1)?)))?;
            usage = rows.collect::<rusqlite::Result<_>>()?;
        }
        self.limits = limits;
        self.usage = Mutex::new(usage);
        Ok(self)
    }

    /// What the account stores, as it counts toward a limit; `None` where
    /// there is no limit and so no count.
    pub fn stored_bytes(&self, user: i64) -> Option<u64> {
        self.limits.any().then(|| self.usage().get(&user).copied().unwrap_or(0))
    }

    /// Opens the database at `path`, making it if there is none. It holds
    /// what signs an account in, so it is the server's alone to read: made
    /// that way, and one from before made so (`private`).
    pub fn open(path: &Path, registration: Registration) -> Result<Self> {
        private(path, true).map_err(|e| StoreError::Internal(format!("{}: {e}", path.display())))?;
        // What SQLite keeps beside the database it makes with the database's
        // own permissions; what is there already may be older than that.
        for beside in ["-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_owned();
            name.push(beside);
            let _ = private(Path::new(&name), false);
        }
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
        maintain_all_sessions(&conn)?;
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
            usage: Mutex::default(),
            snapshot_hold: SNAPSHOT_HOLD.as_millis() as i64,
            given_up_hold: GIVEN_UP_HOLD.as_millis() as i64,
            given_up_most: GIVEN_UP_MOST,
        })
    }

    /// Another time during which what was given up is not taken again, and
    /// another number of things remembered, than `GIVEN_UP_HOLD` and
    /// `GIVEN_UP_MOST`: for the tests.
    pub fn with_given_up(mut self, hold: std::time::Duration, most: usize) -> Self {
        self.given_up_hold = i64::try_from(hold.as_millis()).unwrap_or(i64::MAX);
        self.given_up_most = most;
        self
    }

    /// Another time for a backup to copy its chunks than the usual one; the
    /// tests use none.
    pub fn with_snapshot_hold(mut self, hold: std::time::Duration) -> Self {
        self.snapshot_hold = i64::try_from(hold.as_millis()).unwrap_or(i64::MAX);
        self
    }

    /// Another page size than the usual one; the tests use small ones.
    pub fn with_page(mut self, page: Page) -> Self {
        self.page = page;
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
        // The copy lists the chunks a backup goes on to fetch. Those are
        // not removed while it may be at it: the running server reads here
        // when the copy was made (`due_removals`).
        self.conn()
            .execute("INSERT OR REPLACE INTO settings (name, value) VALUES ('snapshot_at', ?1)", params![now()])?;
        Self::copy_database(&self.conn(), path)
    }

    /// Database-only recovery before an upgrade. Avoid Store::open, which
    /// would migrate the original using the incoming server's schema.
    pub fn backup_before_update(data: &Path, path: &Path) -> Result<()> {
        let conn = Connection::open_with_flags(data, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Self::copy_database(&conn, path)
    }

    fn copy_database(conn: &Connection, path: &Path) -> Result<()> {
        let io = |e: std::io::Error| StoreError::Internal(e.to_string());
        let mut part = path.as_os_str().to_owned();
        part.push(".part");
        let part = Path::new(&part);
        if part.exists() {
            std::fs::remove_file(part).map_err(io)?;
        }
        // The copy holds all the database does. SQLite fills a file that is
        // there and empty, and would make one anybody may read.
        private(part, true).map_err(io)?;
        conn.execute("VACUUM INTO ?1", params![part.to_str().ok_or(StoreError::Invalid("bad path"))?])?;
        let copy = Connection::open(part)?;
        copy.pragma_update(None, "synchronous", "FULL")?;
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
        self.login_permitted(request, || None).map(|(_, login)| login)
    }

    /// Signs in, unless `limited` says to wait, and says which account it
    /// was. `limited` is asked only once the password and the code were
    /// right, so wrong guesses do not use up what the account may sign in,
    /// and before anything is written, so a code that was refused this way
    /// can be given again.
    pub fn login_permitted(
        &self,
        request: &LoginRequest,
        limited: impl FnOnce() -> Option<std::time::Duration>,
    ) -> Result<(i64, LoginResponse)> {
        let username = normalize_username(&request.username).map_err(|_| StoreError::Unauthorized)?;
        let auth_key = crypto::decode_key(&request.auth_key).map_err(|_| StoreError::Unauthorized)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        type Row = (i64, Vec<u8>, String, Option<Vec<u8>>, u64);
        let user: Option<Row> = tx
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
        let totp_step = if let Some(secret) = totp_secret {
            let code =
                request.totp.as_deref().filter(|code| !code.trim().is_empty()).ok_or(StoreError::CodeRequired)?;
            Some(totp::verify(&secret, code, now_step(), last_step).ok_or(StoreError::WrongCode)?)
        } else {
            None
        };
        if let Some(wait) = limited() {
            return Err(StoreError::LoginLimited(wait));
        }
        if let Some(step) = totp_step {
            tx.execute("UPDATE users SET totp_last_step = ?1 WHERE id = ?2", params![step, user_id])?;
        }
        let token = crypto::generate_key().map_err(|e| StoreError::Internal(e.to_string()))?;
        let id = crypto::random_bytes::<12>().map_err(|e| StoreError::Internal(e.to_string()))?;
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let timestamp = now();
        maintain_user_sessions(&tx, user_id)?;
        tx.execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, id, device, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?3)",
            params![hash(&token).to_vec(), user_id, timestamp, id, device_name(&request.device)],
        )?;
        tx.commit()?;
        Ok((user_id, LoginResponse { token: crypto::encode(&token), wrapped_master_key }))
    }

    /// Notes that a device of the account signed in from `network`, or is
    /// signed in and talks from there. Only the newest few are kept, and
    /// not the address itself: what is stored is of use to this server only.
    pub fn remember_address(&self, user_id: i64, network: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO known_addresses (user_id, address, last_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (user_id, address) DO UPDATE SET last_at = ?3",
            params![user_id, place(&conn, network)?, now()],
        )?;
        conn.execute(
            "DELETE FROM known_addresses WHERE user_id = ?1 AND address NOT IN
             (SELECT address FROM known_addresses WHERE user_id = ?1 ORDER BY last_at DESC LIMIT ?2)",
            params![user_id, KNOWN_ADDRESSES],
        )?;
        Ok(())
    }

    /// Whether a device of the account was signed in at `network` since the
    /// password was last set: see `remember_address`.
    pub fn known_address(&self, username: &str, network: &str) -> Result<bool> {
        let Ok(username) = normalize_username(username) else {
            return Ok(false);
        };
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM known_addresses a JOIN users u ON u.id = a.user_id
             WHERE u.username = ?1 AND a.address = ?2)",
            params![username, place(&conn, network)?],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn session_digest(token: &str) -> Result<[u8; 32]> {
        Ok(hash(&crypto::decode_key(token).map_err(|_| StoreError::Unauthorized)?))
    }

    /// The account a session token belongs to.
    pub fn authenticate(&self, token: &str) -> Result<i64> {
        self.authenticate_digest(Self::session_digest(token)?)
    }

    pub(crate) fn authenticate_digest(&self, token: [u8; 32]) -> Result<i64> {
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
             WHERE user_id = ?1 ORDER BY current DESC, last_used_at DESC, created_at DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(params![user_id, token, MAX_SESSIONS_PER_ACCOUNT], |r| {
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
    /// authenticator app. The session alone is not enough for that: the
    /// current password is asked for, as it is for a new password, so that
    /// whoever got hold of a session cannot put their own authenticator in
    /// front of the account. The secret counts only once `totp_enable` saw
    /// a code made with it, soon after. Returns the secret as text, and as
    /// the address a QR code holds.
    pub fn totp_setup(&self, user_id: i64, auth_key: &str) -> Result<(String, String)> {
        if auth_key.is_empty() {
            // An app from before the password was asked for.
            return Err(StoreError::Invalid("the current password is needed for this: update this app"));
        }
        let auth_key = crypto::decode_key(auth_key).map_err(|_| StoreError::Unauthorized)?;
        let conn = self.conn();
        let (username, auth_hash, enabled): (String, Vec<u8>, bool) = conn.query_row(
            "SELECT username, auth_hash, totp_secret IS NOT NULL FROM users WHERE id = ?1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if !bool::from(hash(&auth_key).ct_eq(auth_hash.as_slice())) {
            return Err(StoreError::Unauthorized);
        }
        if enabled {
            return Err(StoreError::Invalid("two-step sign-in is already on"));
        }
        let secret = crypto::random_bytes::<{ totp::SECRET_LEN }>().map_err(|e| StoreError::Internal(e.to_string()))?;
        let pending = [&[PENDING_PROVED][..], &now().to_be_bytes(), &secret].concat();
        conn.execute("UPDATE users SET totp_pending = ?1 WHERE id = ?2", params![pending, user_id])?;
        Ok((totp::base32(&secret), totp::uri(&username, &secret)))
    }

    pub fn totp_enable(&self, user_id: i64, code: &str) -> Result<()> {
        let conn = self.conn();
        let pending: Option<Vec<u8>> =
            conn.query_row("SELECT totp_pending FROM users WHERE id = ?1", params![user_id], |r| r.get(0))?;
        let pending = pending.ok_or(StoreError::Invalid("two-step sign-in was not being set up"))?;
        let Some(secret) = pending_secret(&pending, now()) else {
            conn.execute("UPDATE users SET totp_pending = NULL WHERE id = ?1", params![user_id])?;
            return Err(StoreError::Invalid("setting up two-step sign-in took too long: start again"));
        };
        let step = totp::verify(secret, code, now_step(), 0).ok_or(StoreError::WrongCode)?;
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

    /// One round of sync. Its processed prefix is committed atomically; if
    /// conflict responses fill the page, the client retries the unsent rest.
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
        // Held until the changes are in, where there is a limit: what an
        // upload takes meanwhile must not fit in the same room.
        let mut usage = self.limits.any().then(|| self.usage());
        // By how much the changes accepted so far make the account larger.
        let mut more: i128 = 0;
        // `items` and `conflicts` both carry stored blobs. Account for them
        // together so stale changes cannot multiply a small request into an
        // answer containing every current blob they name.
        let mut response_items = 0usize;
        let mut response_bytes = 0usize;

        {
            let mut newer = tx.prepare(
                "SELECT id, rev, deleted, blob FROM items WHERE user_id = ?1 AND rev > ?2 ORDER BY rev LIMIT ?3",
            )?;
            let limit = i64::try_from(self.page.items.max(1)).unwrap_or(i64::MAX).saturating_add(1);
            let rows = newer.query_map(params![user_id, request.since, limit], row_to_item)?;
            for item in rows {
                let item = item?;
                let item_bytes = item.id.len().saturating_add(item.blob.len());
                if self.page.full(response_items, response_bytes, item_bytes) && response_items > 0 {
                    response.more = true;
                    break;
                }
                response_items += 1;
                response_bytes = response_bytes.saturating_add(item_bytes);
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
            // An item that a device gave up before the server ever had it:
            // this is the request that was to make it, arriving late, when
            // its data is gone. It is not made. See `GIVEN_UP_HOLD`.
            let given_up = current.is_none()
                && !change.deleted
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM given_up WHERE user_id=?1 AND name=?2 AND given_up_at > ?3)",
                    params![user_id, item_given_up(&change.id), now().saturating_sub(self.given_up_hold)],
                    |r| r.get(0),
                )?;

            if current_rev == change.base_rev && !given_up {
                if let Some(usage) = &usage {
                    // The version is kept for good, and is the current one
                    // in place of the one before.
                    let (new, old) = (blob.len() as i128, current.as_ref().map(|c| c.2.len() as i128));
                    let rows = if old.is_some() { 1 } else { 2 };
                    more += 2 * new - old.unwrap_or(0) + rows * ROW_BYTES as i128;
                    // All or nothing: the device keeps what it sent, and sends it again.
                    self.room(usage, user_id, more)?;
                }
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
                    let conflict = ServerItem { id: change.id.clone(), rev, deleted, blob };
                    let item_bytes = conflict.id.len().saturating_add(conflict.blob.len());
                    if self.page.full(response_items, response_bytes, item_bytes) && response_items > 0 {
                        response.more = true;
                        break;
                    }
                    response_items += 1;
                    response_bytes = response_bytes.saturating_add(item_bytes);
                    response.conflicts.push(conflict);
                }
                // The client believes we have this item and we do not. Or
                // it is one that was given up: we do not have it either.
                None => {
                    let conflict = ServerItem { id: change.id.clone(), rev: 0, deleted: true, blob: String::new() };
                    let item_bytes = conflict.id.len();
                    if self.page.full(response_items, response_bytes, item_bytes) && response_items > 0 {
                        response.more = true;
                        break;
                    }
                    response_items += 1;
                    response_bytes = response_bytes.saturating_add(item_bytes);
                    response.conflicts.push(conflict);
                }
            }
        }

        // An item accepted above is not news to the client that sent it.
        response.items.retain(|item| !response.accepted.iter().any(|a| a.id == item.id));
        tx.execute("UPDATE users SET seq = ?1 WHERE id = ?2", params![seq, user_id])?;
        tx.commit()?;
        if let Some(usage) = &mut usage {
            let used = usage.entry(user_id).or_default();
            *used = (*used as i128 + more).clamp(0, u64::MAX as i128) as u64;
        }
        response.cursor = page_end.unwrap_or(seq);
        response.epoch = self.epoch.clone();
        Ok(response)
    }

    /// One page of versions the server accepted, newest first. `before` is
    /// the oldest revision returned by the preceding page.
    pub fn revisions(&self, user_id: i64, item_id: &str, before: Option<u64>) -> Result<RevisionPage> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT rev, deleted, blob, created_at FROM revisions
             WHERE user_id = ?1 AND id = ?2 AND (?3 IS NULL OR rev < ?3) ORDER BY rev DESC LIMIT ?4",
        )?;
        // A cursor above SQLite's integer range is the first page sentinel.
        let before = before.and_then(|before| i64::try_from(before).ok());
        let limit = i64::try_from(self.page.items.max(1)).unwrap_or(i64::MAX).saturating_add(1);
        let rows = statement.query_map(params![user_id, item_id, before, limit], |r| {
            Ok(Revision {
                rev: r.get(0)?,
                deleted: r.get(1)?,
                blob: crypto::encode(&r.get::<_, Vec<u8>>(2)?),
                created_at: r.get(3)?,
            })
        })?;
        let mut page = RevisionPage::default();
        let mut bytes = 0usize;
        for revision in rows {
            let revision = revision?;
            if self.page.full(page.revisions.len(), bytes, revision.blob.len()) && !page.revisions.is_empty() {
                page.more = true;
                page.before = page.revisions.last().map_or(0, |revision| revision.rev);
                break;
            }
            bytes = bytes.saturating_add(revision.blob.len());
            page.revisions.push(revision);
        }
        Ok(page)
    }
}

/// Makes the file at `path` the server's alone to read and write (0600):
/// an empty one if there is none and `create` says so, and one that is
/// there if others may read it, as those made before this was looked after.
///
/// Where that cannot be done, because the file is somebody else's, the
/// server says so and goes on as before rather than not start.
#[cfg(unix)]
fn private(path: &Path, create: bool) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if create {
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path) {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    // A link to the file is followed: the file is what is opened.
    let metadata = match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => return Ok(()),
        other => other?,
    };
    if metadata.is_file() && metadata.permissions().mode() & 0o077 != 0 {
        if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            eprintln!(
                "{} can be read by other users of this machine, and that could not be changed: {e}",
                path.display()
            );
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn private(_path: &Path, _create: bool) -> std::io::Result<()> {
    Ok(())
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
    Ok(())
}

/// Ends the sign-ins beyond what an account keeps, those used longest ago
/// first: what an older server let pile up.
fn maintain_all_sessions(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE token_hash IN (
             SELECT token_hash FROM (
                 SELECT token_hash,
                        ROW_NUMBER() OVER (
                            PARTITION BY user_id ORDER BY last_used_at DESC, created_at DESC, token_hash DESC
                        ) AS position
                 FROM sessions
             ) WHERE position > ?1
         )",
        params![MAX_SESSIONS_PER_ACCOUNT],
    )?;
    Ok(())
}

/// Makes room for one more sign-in of the account: of those it has, the
/// ones used most recently stay. Called in the transaction that adds it.
fn maintain_user_sessions(conn: &Connection, user_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE token_hash IN (
             SELECT token_hash FROM sessions
             WHERE user_id = ?1
             ORDER BY last_used_at DESC, created_at DESC, token_hash DESC
             LIMIT -1 OFFSET ?2
         )",
        params![user_id, MAX_SESSIONS_PER_ACCOUNT - 1],
    )?;
    Ok(())
}

/// The secret that waits for its first code, out of what is stored for it:
/// a mark, when it was made (milliseconds, eight bytes) and the secret. No
/// secret comes out of one that is too old, nor out of a bare secret, which
/// is what a server from before the password was asked for stored: whoever
/// had only a session could have put that there.
fn pending_secret(stored: &[u8], now: i64) -> Option<&[u8]> {
    let (mark, rest) = stored.split_first()?;
    let (made, secret) = rest.split_first_chunk::<8>()?;
    let age = now.checked_sub(i64::from_be_bytes(*made))?;
    (*mark == PENDING_PROVED && secret.len() == totp::SECRET_LEN && (0..=TOTP_SETUP_LIFETIME).contains(&age))
        .then_some(secret)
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

/// Ends every session of the account but the one whose token is given. The
/// places the others were at are forgotten with them; the one that stays is
/// noted again as it goes on.
fn end_others(conn: &Connection, user_id: i64, token: &[u8]) -> Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token_hash != ?2",
        params![user_id, hash(token).to_vec()],
    )?;
    conn.execute("DELETE FROM known_addresses WHERE user_id = ?1", params![user_id])?;
    Ok(())
}

/// A network as `known_addresses` holds it: mixed with this server's secret,
/// so that a copy of the table does not list where the account's devices are.
fn place(conn: &Connection, network: &str) -> Result<Vec<u8>> {
    let secret: Vec<u8> = conn.query_row("SELECT value FROM settings WHERE name = 'secret'", [], |r| r.get(0))?;
    Ok(Sha256::new()
        .chain_update(&secret)
        .chain_update(b"address\0")
        .chain_update(network.as_bytes())
        .finalize()
        .to_vec())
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

pub(crate) fn normalize_username(username: &str) -> Result<String> {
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
