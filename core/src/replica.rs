//! A device's copy of the account, and the rules for syncing it.
//!
//! The rules exist to make one promise: **an edit is never silently lost.**
//!
//! * The server never overwrites on a hunch. A change is applied only if the
//!   item is still at the revision the edit started from; otherwise it comes
//!   back as a conflict, together with the version that got there first.
//! * A conflict is resolved here, on the device, where the data can be read:
//!   edits that touch different fields or different lines are merged; edits
//!   that collide are both kept, the losing one as a separate "conflict copy".
//! * An edit beats a deletion made elsewhere.
//! * The server is not taken at its word. A deletion counts only if it comes
//!   sealed by a device, and every version carries a sealed number that only
//!   goes up, so a deletion the server made up, or an older version it hands
//!   out again, is refused and this device's copy is sent back.
//! * Local changes stay marked as unsent until the server confirms them, so a
//!   lost connection or a crash at any point only means sending them again.
//! * A request that got no answer may have arrived all the same. Everything
//!   sent since the server last answered is remembered by a mark, so that
//!   this device knows its own change when the server hands it back, and
//!   does not take it for another device's.
//!
//! The replica does no input or output. The caller hands it the server's
//! response and stores the records it asks to have stored, which is what lets
//! the same code run in a browser, in a native app and in tests.

use crate::crypto::{self, Key};
use crate::merge::{merge_fields_later, Fields};
use crate::protocol::{Change, RevisionPage, ServerItem, SyncRequest, SyncResponse};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const THEME: &str = "theme";

/// The readable part of an item. This is what gets encrypted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Content {
    /// "note", "login", "task" and so on; each app reads only its own.
    #[serde(rename = "type")]
    pub kind: String,
    /// Milliseconds since 1970, by the clock of the device that wrote it.
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the item it collided with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_of: Option<String>,
    /// Goes up with every change, on whichever device. A device that has seen
    /// version 7 of an item knows that version 5 is not news. 0 in items
    /// written before versions existed.
    #[serde(default)]
    pub version: u64,
    pub fields: Fields,
}

/// What is sealed and sent in place of the content when an item is deleted:
/// proof that a device, and not the server, deleted it.
#[derive(Serialize, Deserialize)]
struct Tombstone {
    deleted: bool,
    version: u64,
}

/// What the server holds for an item, as far as this device can tell.
enum Remote {
    Live(Content),
    /// Deleted by a device, at this version.
    Gone(u64),
    /// Said to be deleted, with nothing to show for it.
    Unproven,
    Unreadable,
}

impl Content {
    /// Same meaning, ignoring timestamps.
    fn same_as(&self, other: &Content) -> bool {
        self.kind == other.kind && self.conflict_of == other.conflict_of && self.fields == other.fields
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    /// The server revision this entry is based on; 0 if never synced.
    server_rev: u64,
    /// For a deleted entry, the content it had (kept until the server knows).
    content: Content,
    deleted: bool,
    /// Changed here and not yet confirmed by the server.
    dirty: bool,
    /// While dirty: the content at `server_rev`, the common ancestor for a
    /// merge. `None` if the item did not exist there.
    base: Option<Content>,
    /// A mark (see `mark`) for everything sent for the item since the server
    /// last answered for it. The server may have applied any one of those
    /// requests all the same, so none is forgotten before it answers; what
    /// comes back from it bearing one of these marks is this device's own
    /// change and not somebody else's. Earlier versions of the app kept
    /// the versions themselves here, as `sent`: those are read as marks.
    #[serde(
        default,
        rename = "unanswered",
        alias = "sent",
        deserialize_with = "marks",
        skip_serializing_if = "Vec::is_empty"
    )]
    sent: Vec<String>,
}

/// What was sent for an item in a sync.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Pushed {
    content: Content,
    deleted: bool,
}

impl Pushed {
    /// What is sealed and sent: the content, or the proof of a deletion.
    fn plain(&self) -> Result<Vec<u8>> {
        if self.deleted {
            serde_json::to_vec(&Tombstone { deleted: true, version: self.content.version }).map_err(invalid)
        } else {
            serde_json::to_vec(&self.content).map_err(invalid)
        }
    }
}

/// Stands for something sent for an item: short, where the thing itself can
/// be as long as a note. `SEALED` marks what went out as it went out,
/// sealed. No other device's edit seals to the same, even one that reads
/// the same to the letter and the millisecond.
fn mark(of: &[u8], bytes: &[u8]) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(of);
    hasher.update(bytes);
    crypto::encode(&hasher.finalize()[..12])
}

const SEALED: &[u8] = b"mysync sent, sealed:";
/// A version as it read, from a record that kept the versions themselves.
const READ: &[u8] = b"mysync sent, read:";

/// Reads an entry's marks, also from a record that still holds the versions
/// themselves.
fn marks<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Sent {
        Mark(String),
        Version(Pushed),
    }
    let sent = Vec::<Sent>::deserialize(deserializer)?;
    let marks = sent.into_iter().map(|sent| match sent {
        Sent::Mark(mark) => Ok(mark),
        Sent::Version(pushed) => pushed.plain().map(|plain| mark(READ, &plain)),
    });
    marks.collect::<Result<_>>().map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemView {
    pub id: String,
    pub content: Content,
    /// Not yet on the server.
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Conflict {
    /// The item, which now holds the other device's version.
    pub id: String,
    /// A new item holding this device's version.
    pub copy_id: String,
}

/// What a sync changed, for the interface to show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncOutcome {
    /// Changes of ours the server confirmed.
    pub pushed: usize,
    /// Items whose content changed because of another device.
    pub changed: Vec<String>,
    /// Items edited on both sides and merged automatically.
    pub merged: Vec<String>,
    /// Items edited on both sides that could not be merged; both versions kept.
    pub conflicts: Vec<Conflict>,
    /// Items from the server that this device could not decrypt (left alone).
    pub unreadable: Vec<String>,
    /// Items for which the server offered a deletion no device made, or a
    /// version older than one this device has seen. This device's version was
    /// kept and sent back.
    pub refused: Vec<String>,
    /// The server knows less than it did last time, as after restoring an
    /// old backup. Nothing was removed here; everything is being sent again.
    pub server_rolled_back: bool,
    /// This sync did not do it all: changes are still waiting to be sent
    /// (made while it was under way, or too many for one request), or the
    /// server has more to give. Sync again at once. After a sync that only
    /// fetched (`Replica::begin_fetch`): the server has more to give.
    pub more: bool,
    /// What the notes app should tell the user about this sync; empty when
    /// nothing. Filled in by `Session::finish_sync`.
    pub note_notice: String,
    /// The same for the password vault.
    pub login_notice: String,
    /// The same for the tasks.
    pub task_notice: String,
    /// The same for the contacts.
    pub contact_notice: String,
    /// The same for the books.
    pub book_notice: String,
    /// The same for the recipes.
    pub recipe_notice: String,
}

/// A record for the device's own storage. `value: None` means remove it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PersistOp {
    pub key: String,
    pub value: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Meta {
    cursor: u64,
    /// Which database the server answered from last time; see `SyncResponse`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    epoch: String,
}

const META_KEY: &str = "meta";
const ITEM_PREFIX: &str = "item:";
/// A file deleted for good, whose chunks the server still has: see `files`.
const REMOVAL_PREFIX: &str = "removal:";
/// What this device alone keeps, by name: see `set_local`.
const LOCAL_PREFIX: &str = "local:";

/// Where an item is on its way out of this replica.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    /// Here, and not deleted.
    Live,
    /// Deleted here; the server has not taken the deletion yet.
    Leaving,
    /// Not here: the server took its deletion, or it never left this device.
    Gone,
}

pub struct Replica {
    key: Key,
    cursor: u64,
    epoch: String,
    skipped: usize,
    entries: BTreeMap<String, Entry>,
    /// Files deleted for good, by id, with the chunks each had then. Kept
    /// until the server has removed them; see `files`.
    removals: BTreeMap<String, Vec<String>>,
    removals_touched: BTreeSet<String>,
    /// What a layer keeps on this device alone, by name: see `set_local`.
    locals: BTreeMap<String, Value>,
    locals_touched: BTreeSet<String>,
    /// How often the providers were asked for their models, and which time
    /// each last answered; see `recipes::models`. Not kept.
    pub(crate) models_asked: u64,
    pub(crate) models_answered: BTreeMap<&'static str, u64>,
    /// Files whose removal was put off the last time it was prepared; see
    /// `put_off_removal`. Not kept.
    removals_put_off: BTreeSet<String>,
    /// Uploads under way: what they have sent is listed in `removals` in
    /// case they never finish, and is not to be removed while they run;
    /// see `files`. With each, how many lists it has filled so far: a long
    /// one is written down in several. Not kept: one that the app was
    /// closed on has stopped.
    uploads: BTreeMap<String, usize>,
    /// Items that were here and that the server has as deleted: it took
    /// this device's deletion, or handed out another's. Not kept. An item
    /// that is merely not here proves nothing: it may not be fetched yet.
    seen_deleted: BTreeSet<String>,
    pending: Option<BTreeMap<String, Pushed>>,
    /// The sync under way sends nothing: see `begin_fetch`. Not kept.
    fetching: bool,
    /// What last went out for an item that still waits for its answer, and
    /// how it was sealed: it goes out again just so for as long as the item
    /// stays as it is, and needs no new mark. Not kept.
    sealed: BTreeMap<String, (Pushed, String)>,
    touched: BTreeSet<String>,
    meta_touched: bool,
    /// Items whose last sync brought back something this device cannot
    /// read. Their changes go out last, and are no reason to sync again.
    stuck: BTreeSet<String>,
    push_limit: PushLimit,
}

/// The most one request to the server carries: so many changes, or so many
/// bytes of them, whichever comes first, and always at least one. The rest
/// goes with the next request.
#[derive(Debug, Clone, Copy)]
pub struct PushLimit {
    pub changes: usize,
    pub bytes: usize,
}

impl Default for PushLimit {
    fn default() -> Self {
        PushLimit { changes: 500, bytes: 4 * 1024 * 1024 }
    }
}

impl Replica {
    /// An empty replica, as on a device that has just signed in.
    pub fn new(key: Key) -> Self {
        Self {
            key,
            cursor: 0,
            epoch: String::new(),
            skipped: 0,
            entries: BTreeMap::new(),
            removals: BTreeMap::new(),
            removals_touched: BTreeSet::new(),
            locals: BTreeMap::new(),
            locals_touched: BTreeSet::new(),
            models_asked: 0,
            models_answered: BTreeMap::new(),
            removals_put_off: BTreeSet::new(),
            uploads: BTreeMap::new(),
            seen_deleted: BTreeSet::new(),
            pending: None,
            fetching: false,
            sealed: BTreeMap::new(),
            touched: BTreeSet::new(),
            meta_touched: false,
            stuck: BTreeSet::new(),
            push_limit: PushLimit::default(),
        }
    }

    /// Another limit than the usual one; the tests use small ones.
    pub fn set_push_limit(&mut self, limit: PushLimit) {
        self.push_limit = limit;
    }

    /// Rebuilds a replica from the records `drain_persist` produced earlier.
    ///
    /// One damaged record must not take the rest with it: it is passed over,
    /// and everything is asked of the server again, which brings back what
    /// the server has of it. Only when nothing at all can be read (the wrong
    /// key, most likely) is that an error.
    pub fn load<'a>(key: Key, records: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self> {
        let mut replica = Self::new(key);
        let (mut read, mut failure) = (0, None);
        for (name, value) in records {
            match replica.take_record(name, value) {
                Ok(()) => read += 1,
                Err(error) => {
                    replica.skipped += 1;
                    failure.get_or_insert(error);
                }
            }
        }
        if let Some(error) = failure {
            if read == 0 {
                return Err(error);
            }
            replica.cursor = 0;
            replica.meta_touched = true;
        }
        Ok(replica)
    }

    fn take_record(&mut self, name: &str, value: &str) -> Result<()> {
        let plain = crypto::open_text(&self.key, name.as_bytes(), value)?;
        if name == META_KEY {
            let meta: Meta = serde_json::from_slice(&plain).map_err(invalid)?;
            self.cursor = meta.cursor;
            self.epoch = meta.epoch;
        } else if let Some(id) = name.strip_prefix(ITEM_PREFIX) {
            self.entries.insert(id.to_string(), serde_json::from_slice(&plain).map_err(invalid)?);
        } else if let Some(id) = name.strip_prefix(REMOVAL_PREFIX) {
            self.removals.insert(id.to_string(), serde_json::from_slice(&plain).map_err(invalid)?);
        } else if let Some(id) = name.strip_prefix(LOCAL_PREFIX) {
            self.locals.insert(id.to_string(), serde_json::from_slice(&plain).map_err(invalid)?);
        }
        Ok(())
    }

    /// The list a stored record holds of chunks the server is to remove,
    /// with the name it goes by; `None` for a record of another kind.
    pub(crate) fn read_removal(&self, name: &str, value: &str) -> Result<Option<(String, Vec<String>)>> {
        let Some(id) = name.strip_prefix(REMOVAL_PREFIX) else { return Ok(None) };
        let plain = crypto::open_text(&self.key, name.as_bytes(), value)?;
        Ok(Some((id.to_string(), serde_json::from_slice(&plain).map_err(invalid)?)))
    }

    /// Takes in what another program of the same app stored beside this
    /// replica's own records while it was running: on an iPhone, the passkey
    /// the vault's AutoFill extension made while the app was open behind it.
    /// Only an item that is new, never sent, and unknown here is taken; says
    /// how many were. Give it everything that is stored, and only when all
    /// of [`Replica::drain_persist`] is stored and no sync is under way: a
    /// record this replica is about to remove must not be taken for a new one.
    pub fn adopt<'a>(&mut self, records: impl IntoIterator<Item = (&'a str, &'a str)>) -> usize {
        let mut adopted = 0;
        for (name, value) in records {
            let Some(id) = name.strip_prefix(ITEM_PREFIX) else { continue };
            if self.entries.contains_key(id) {
                continue;
            }
            let Ok(plain) = crypto::open_text(&self.key, name.as_bytes(), value) else { continue };
            let Ok(entry) = serde_json::from_slice::<Entry>(&plain) else { continue };
            if entry.dirty && !entry.deleted && entry.server_rev == 0 && entry.sent.is_empty() {
                self.entries.insert(id.to_string(), entry);
                adopted += 1;
            }
        }
        adopted
    }

    pub fn skipped(&self) -> usize {
        self.skipped
    }

    /// The records to write to the device's storage since the last call.
    /// Write them together, in one transaction.
    pub fn drain_persist(&mut self) -> Result<Vec<PersistOp>> {
        let mut ops = Vec::new();
        for id in std::mem::take(&mut self.touched) {
            let key = format!("{ITEM_PREFIX}{id}");
            let value = match self.entries.get(&id) {
                Some(entry) => {
                    let plain = serde_json::to_vec(entry).map_err(invalid)?;
                    Some(crypto::seal_text(&self.key, key.as_bytes(), &plain)?)
                }
                None => None,
            };
            ops.push(PersistOp { key, value });
        }
        ops.extend(self.drain_removals()?);
        for id in std::mem::take(&mut self.locals_touched) {
            let Some(value) = self.locals.get(&id) else { continue };
            let key = format!("{LOCAL_PREFIX}{id}");
            let plain = serde_json::to_vec(value).map_err(invalid)?;
            let value = Some(crypto::seal_text(&self.key, key.as_bytes(), &plain)?);
            ops.push(PersistOp { key, value });
        }
        if std::mem::take(&mut self.meta_touched) {
            let plain =
                serde_json::to_vec(&Meta { cursor: self.cursor, epoch: self.epoch.clone() }).map_err(invalid)?;
            let value = Some(crypto::seal_text(&self.key, META_KEY.as_bytes(), &plain)?);
            ops.push(PersistOp { key: META_KEY.into(), value });
        }
        Ok(ops)
    }

    /// Those of [`Replica::drain_persist`]'s records that say which chunks
    /// the server is still to remove, since the last call of either, and
    /// none of the others. For a program that stores no copy of the account
    /// and works on one in memory, as the iOS Files extension does: what
    /// its uploads have sent is all it has to remember, and it must, as an
    /// upload it is stopped on leaves chunks that nothing else names (see
    /// `files`). A replica made from these records alone knows, once it has
    /// synced, which of them are left to remove.
    pub fn drain_removals(&mut self) -> Result<Vec<PersistOp>> {
        let mut ops = Vec::new();
        for id in std::mem::take(&mut self.removals_touched) {
            let key = format!("{REMOVAL_PREFIX}{id}");
            let value = match self.removals.get(&id) {
                Some(chunks) => {
                    let plain = serde_json::to_vec(chunks).map_err(invalid)?;
                    Some(crypto::seal_text(&self.key, key.as_bytes(), &plain)?)
                }
                None => None,
            };
            ops.push(PersistOp { key, value });
        }
        Ok(ops)
    }

    /// The account's key, for what an app keeps beside the records and
    /// wants sealed the same way.
    pub(crate) fn key(&self) -> &Key {
        &self.key
    }

    pub fn list(&self) -> Vec<ItemView> {
        self.entries.iter().filter(|(_, e)| !e.deleted).map(|(id, e)| view(id, e)).collect()
    }

    pub(crate) fn live_items(&self) -> impl Iterator<Item = (&str, &Content, bool)> {
        self.entries.iter().filter(|(_, e)| !e.deleted).map(|(id, e)| (id.as_str(), &e.content, e.dirty))
    }

    pub fn get(&self, id: &str) -> Option<ItemView> {
        self.entries.get(id).filter(|e| !e.deleted).map(|e| view(id, e))
    }

    /// Items deleted here whose deletion the server has not taken yet, as
    /// they were: an edit made on another device can still bring them back.
    pub(crate) fn leaving_items(&self) -> impl Iterator<Item = (&str, &Content)> {
        self.entries.iter().filter(|(_, e)| e.deleted).map(|(id, e)| (id.as_str(), &e.content))
    }

    pub(crate) fn presence(&self, id: &str) -> Presence {
        match self.entries.get(id) {
            Some(entry) if entry.deleted => Presence::Leaving,
            Some(_) => Presence::Live,
            None => Presence::Gone,
        }
    }

    /// How far this device has followed the server: the cursor of the last
    /// sync, and the name of the database that answered it.
    pub(crate) fn seen(&self) -> (u64, &str) {
        (self.cursor, &self.epoch)
    }

    /// Whether a file here is not as the server has it: changed or deleted
    /// on this device, and not yet confirmed by the server. What the server
    /// has of such a file, and with it the chunks its version there uses,
    /// is not what this device shows. A photo of a book counts as a file:
    /// it keeps its data the same way.
    pub(crate) fn unsent_files(&self) -> bool {
        self.entries.values().any(|entry| entry.dirty && crate::files::holds_data(&entry.content.kind))
    }

    /// Notes that the removal of a file's data was prepared and found not
    /// to be safe to ask for now (`true`), so that no requests were made
    /// for it: their absence then does not mean that nothing is left to
    /// remove. `false` takes the note back.
    pub(crate) fn put_off_removal(&mut self, id: &str, put_off: bool) {
        if put_off {
            self.removals_put_off.insert(id.into());
        } else {
            self.removals_put_off.remove(id);
        }
    }

    /// Whether the file's removal was put off, which this call forgets.
    pub(crate) fn take_put_off_removal(&mut self, id: &str) -> bool {
        self.removals_put_off.remove(id)
    }

    /// Whether an item that was on this device is deleted on the server,
    /// as far as this device has seen since it was opened: the server took
    /// its deletion from here, or handed out one made elsewhere. `false`
    /// says nothing: an item that is not here may be one that was deleted
    /// before this device was opened, or one that is not fetched yet.
    pub(crate) fn seen_deleted(&self, id: &str) -> bool {
        self.seen_deleted.contains(id) && !self.entries.contains_key(id)
    }

    /// How many lists an upload under way under this name has filled so
    /// far; nothing when none is under way: see `files`.
    pub(crate) fn uploading(&self, id: &str) -> Option<usize> {
        self.uploads.get(id).copied()
    }

    /// Notes that an upload is under way, with how many lists it has
    /// filled, or with `None` that it has stopped.
    pub(crate) fn set_uploading(&mut self, id: &str, filled: Option<usize>) {
        match filled {
            Some(filled) => self.uploads.insert(id.into(), filled),
            None => self.uploads.remove(id),
        };
    }

    /// The files deleted for good whose chunks the server may still have.
    pub(crate) fn removals(&self) -> &BTreeMap<String, Vec<String>> {
        &self.removals
    }

    /// Notes, or with `None` forgets, that the server still has the chunks
    /// of a file deleted for good.
    pub(crate) fn set_removal(&mut self, id: &str, chunks: Option<Vec<String>>) {
        let changed = match chunks {
            Some(chunks) => self.removals.insert(id.into(), chunks.clone()) != Some(chunks),
            None => self.removals.remove(id).is_some(),
        };
        if changed {
            self.removals_touched.insert(id.into());
        }
    }

    /// What a layer keeps under this name on this device alone.
    pub(crate) fn local(&self, name: &str) -> Option<&Value> {
        self.locals.get(name)
    }

    /// Keeps something on this device alone, sealed and stored with the
    /// items and never sent: what was last heard from elsewhere and can be
    /// asked for again. Says whether it is anything new.
    pub(crate) fn set_local(&mut self, name: &str, value: Value) -> bool {
        if self.locals.get(name) == Some(&value) {
            return false;
        }
        self.locals.insert(name.into(), value);
        self.locals_touched.insert(name.into());
        true
    }

    /// Number of changes not yet confirmed by the server.
    pub fn unsent(&self) -> usize {
        self.entries.values().filter(|e| e.dirty).count()
    }

    pub fn create(&mut self, kind: &str, fields: Fields, now: i64) -> Result<String> {
        let id = crypto::new_id()?;
        self.create_at(&id, kind, fields, now);
        Ok(id)
    }

    fn create_at(&mut self, id: &str, kind: &str, fields: Fields, now: i64) {
        let content =
            Content { kind: kind.into(), created_at: now, updated_at: now, conflict_of: None, version: 1, fields };
        self.entries.insert(
            id.into(),
            Entry { sent: Vec::new(), server_rev: 0, content, deleted: false, dirty: true, base: None },
        );
        self.touched.insert(id.into());
    }

    /// One encrypted preference, addressable even before the first sync.
    /// The account page can fetch just this item without copying every app's data.
    pub fn theme_id(&self) -> String {
        crypto::derived_id(&[b"mysync account theme", &self.key])
    }

    pub fn theme(&self) -> &str {
        match self
            .entries
            .get(&self.theme_id())
            .filter(|e| !e.deleted)
            .and_then(|e| e.content.fields.get(THEME))
            .and_then(|v| v.as_str())
        {
            Some("light") => "light",
            Some("dark") => "dark",
            _ => "system",
        }
    }

    pub fn theme_revision(&self) -> u64 {
        self.entries.get(&self.theme_id()).map_or(0, |entry| entry.server_rev)
    }

    pub fn set_theme(&mut self, theme: &str, now: i64) -> Result<()> {
        if !matches!(theme, "system" | "light" | "dark") {
            return Err(Error::Invalid("unknown theme".into()));
        }
        if self.theme() == theme {
            return Ok(());
        }
        let id = self.theme_id();
        let fields = [(THEME.into(), theme.into())].into_iter().collect();
        if self.entries.contains_key(&id) {
            self.update(&id, fields, now)?;
        } else {
            self.create_at(&id, THEME, fields, now);
        }
        Ok(())
    }

    /// Load the newest theme revision into the account page's temporary replica.
    pub fn load_theme(&mut self, page: RevisionPage) -> Result<()> {
        if let Some(latest) = page.revisions.into_iter().next() {
            let item = ServerItem { id: self.theme_id(), rev: latest.rev, deleted: latest.deleted, blob: latest.blob };
            let mut outcome = SyncOutcome::default();
            self.apply_remote(&item, &mut outcome)?;
            if !outcome.unreadable.is_empty() {
                return Err(Error::Decrypt);
            }
        }
        Ok(())
    }

    /// Replaces an item's fields. Returns whether anything changed.
    pub fn update(&mut self, id: &str, fields: Fields, now: i64) -> Result<bool> {
        let entry = self.entries.get_mut(id).ok_or_else(|| Error::NotFound(id.into()))?;
        if !entry.deleted && entry.content.fields == fields {
            return Ok(false);
        }
        if !entry.dirty {
            entry.base = Some(entry.content.clone());
            entry.dirty = true;
        }
        entry.deleted = false;
        entry.content.fields = fields;
        entry.content.updated_at = now;
        entry.content.version += 1;
        self.touched.insert(id.into());
        Ok(true)
    }

    pub fn delete(&mut self, id: &str, now: i64) -> Result<()> {
        let in_flight = self.pending.as_ref().is_some_and(|p| p.contains_key(id));
        let entry = self.entries.get_mut(id).ok_or_else(|| Error::NotFound(id.into()))?;
        if entry.server_rev == 0 && !in_flight && entry.sent.is_empty() {
            // The server has never heard of it; there is nothing to tell.
            // (One sent in a request that got no answer may have arrived:
            // that one is told, or the server would hand it back.)
            self.entries.remove(id);
        } else if !entry.deleted {
            if !entry.dirty {
                entry.base = Some(entry.content.clone());
                entry.dirty = true;
            }
            entry.deleted = true;
            entry.content.updated_at = now;
            entry.content.version += 1;
        }
        self.touched.insert(id.into());
        Ok(())
    }

    /// Starts a sync: returns what to send to the server. Follow with
    /// `finish_sync` (with the response) or `abort_sync` (if none came).
    ///
    /// What goes out for an item is remembered from here on, until the
    /// server answers for it: store `drain_persist` before sending, so that
    /// it is remembered even if the app is stopped before the answer.
    pub fn begin_sync(&mut self) -> Result<SyncRequest> {
        if self.pending.is_some() {
            return Err(Error::SyncInProgress);
        }
        let mut changes = Vec::new();
        let mut pending = BTreeMap::new();
        let mut bytes = 0usize;
        self.sealed.retain(|id, _| self.entries.get(id).is_some_and(|e| e.dirty && !e.sent.is_empty()));
        // What is stuck goes last, so that it never keeps the rest waiting.
        let (entries, stuck) = (&self.entries, &self.stuck);
        let dirty = |last: bool| entries.iter().filter(move |(id, e)| e.dirty && stuck.contains(*id) == last);
        for (id, entry) in dirty(false).chain(dirty(true)) {
            let pushed = Pushed { content: entry.content.clone(), deleted: entry.deleted };
            let blob = match self.sealed.get(id) {
                Some((before, blob)) if *before == pushed => blob.clone(),
                _ => crypto::seal_text(&self.key, id.as_bytes(), &pushed.plain()?)?,
            };
            bytes = bytes.saturating_add(blob.len());
            let full = changes.len() >= self.push_limit.changes.max(1) || bytes > self.push_limit.bytes;
            if full && !changes.is_empty() {
                break;
            }
            changes.push(Change { id: id.clone(), base_rev: entry.server_rev, deleted: entry.deleted, blob });
            pending.insert(id.clone(), pushed);
        }
        for change in &changes {
            let (Some(entry), Some(pushed)) = (self.entries.get_mut(&change.id), pending.get(&change.id)) else {
                continue;
            };
            let mark = mark(SEALED, &crypto::decode(&change.blob)?);
            if !entry.sent.contains(&mark) {
                entry.sent.push(mark);
                self.touched.insert(change.id.clone());
            }
            self.sealed.insert(change.id.clone(), (pushed.clone(), change.blob.clone()));
        }
        self.pending = Some(pending);
        self.fetching = false;
        Ok(SyncRequest { since: self.cursor, changes })
    }

    /// Starts a sync that only fetches: what the server has that is new
    /// comes in, and nothing that waits here goes out. Follow with
    /// `finish_sync` or `abort_sync` as after `begin_sync`.
    ///
    /// For where the server will not take what waits here, as when the
    /// account is full. It refuses such a sync whole, so the device never
    /// hears what the others did meanwhile; and what would make room, the
    /// removal of what an upload left behind, the server does only for a
    /// device that has seen it all (`Session::file_removal_requests`).
    ///
    /// What waits here stays unsent. The outcome's `more` then says only
    /// whether the server has more to give: when to send is for the
    /// caller to say, who knows why it held back.
    pub fn begin_fetch(&mut self) -> Result<SyncRequest> {
        if self.pending.is_some() {
            return Err(Error::SyncInProgress);
        }
        self.pending = Some(BTreeMap::new());
        self.fetching = true;
        Ok(SyncRequest { since: self.cursor, changes: Vec::new() })
    }

    /// The request got no usable answer. Nothing is lost: every change is
    /// still marked unsent and goes out again with the next sync. The server
    /// may have applied the request before the answer went missing; what was
    /// sent is remembered since `begin_sync`, to be recognised when it comes
    /// back.
    pub fn abort_sync(&mut self) {
        self.pending = None;
        self.fetching = false;
    }

    pub fn finish_sync(&mut self, response: &SyncResponse) -> Result<SyncOutcome> {
        let pending = self.pending.take().ok_or(Error::NoSyncInProgress)?;
        let fetching = std::mem::take(&mut self.fetching);
        let mut outcome = SyncOutcome::default();
        let seen = self.cursor;
        for id in pending.keys() {
            self.stuck.remove(id);
        }

        for accepted in &response.accepted {
            let (Some(pushed), Some(entry)) = (pending.get(&accepted.id), self.entries.get_mut(&accepted.id)) else {
                continue;
            };
            outcome.pushed += 1;
            entry.server_rev = accepted.rev;
            entry.sent.clear();
            let unchanged_since = entry.deleted == pushed.deleted && (entry.deleted || entry.content == pushed.content);
            if !unchanged_since {
                // Edited again while the request was under way: what the
                // server now has becomes the ancestor of the newer edit.
                entry.base = (!pushed.deleted).then(|| pushed.content.clone());
            } else if entry.deleted {
                self.entries.remove(&accepted.id);
                self.seen_deleted.insert(accepted.id.clone());
            } else {
                entry.dirty = false;
                entry.base = None;
            }
            self.touched.insert(accepted.id.clone());
        }

        let mut remote: BTreeMap<&str, &ServerItem> = BTreeMap::new();
        for item in response.conflicts.iter().chain(&response.items) {
            let newest = remote.entry(&item.id).or_insert(item);
            if item.rev > newest.rev {
                *newest = item;
            }
        }
        for item in remote.into_values() {
            self.apply_remote(item, &mut outcome)?;
        }

        let behind = |item: &ServerItem| self.entries.get(&item.id).is_some_and(|e| item.rev < e.server_rev);
        // The server's numbers only go up. One it hands out now that this
        // device has already seen means it lost what it had under it.
        let renumbered = response.accepted.iter().any(|accepted| accepted.rev <= seen);
        // Another database answers than last time: a backup put in its place.
        let replaced = !response.epoch.is_empty() && !self.epoch.is_empty() && response.epoch != self.epoch;
        if !response.epoch.is_empty() && response.epoch != self.epoch {
            self.epoch = response.epoch.clone();
            self.meta_touched = true;
        }
        if response.cursor < self.cursor || renumbered || replaced || response.conflicts.iter().any(behind) {
            outcome.server_rolled_back = true;
            self.offer_everything_again();
        } else if response.cursor != self.cursor {
            self.cursor = response.cursor;
            self.meta_touched = true;
        }
        // What waits behind something this device cannot read would only come
        // back the same way: it is left for a later sync, not sent at once.
        self.stuck.extend(outcome.unreadable.iter().cloned());
        let more_to_push = self.entries.iter().any(|(id, entry)| entry.dirty && !self.stuck.contains(id));
        // A page that moved the cursor on; one that did not would be asked
        // for again and again.
        let more_to_pull = response.more && self.cursor > seen;
        // A sync that only fetched held back what waits on purpose.
        outcome.more = more_to_pull || (more_to_push && !fetching);
        Ok(outcome)
    }

    /// The server has gone back in time. Forget what it was believed to know
    /// and send everything again; where it holds something different, the
    /// usual rules apply and both versions are kept.
    fn offer_everything_again(&mut self) {
        self.cursor = 0;
        self.meta_touched = true;
        for (id, entry) in self.entries.iter_mut() {
            entry.server_rev = 0;
            entry.dirty = true;
            entry.base = None;
            entry.sent.clear();
            self.touched.insert(id.clone());
        }
    }

    fn apply_remote(&mut self, item: &ServerItem, outcome: &mut SyncOutcome) -> Result<()> {
        let id = &item.id;
        if self.entries.get(id).is_some_and(|e| e.server_rev >= item.rev) {
            return Ok(());
        }
        let (theirs, their_marks) = match self.read_remote(item) {
            (Remote::Unreadable, _) => {
                outcome.unreadable.push(id.clone());
                return Ok(());
            }
            read => read,
        };
        let clean = |content: Content| Entry {
            sent: Vec::new(),
            server_rev: item.rev,
            content,
            deleted: false,
            dirty: false,
            base: None,
        };

        let Some(ours) = self.entries.get(id).cloned() else {
            if let Remote::Live(content) = theirs {
                self.entries.insert(id.clone(), clean(content));
                self.touched.insert(id.clone());
                outcome.changed.push(id.clone());
            }
            return Ok(());
        };
        self.touched.insert(id.clone());

        // This device's own change, from a request whose answer never came.
        if their_marks.iter().any(|mark| ours.sent.contains(mark)) {
            let (unchanged_since, sent) = match &theirs {
                Remote::Live(content) => (!ours.deleted && ours.content == *content, Some(content.clone())),
                _ => (ours.deleted, None),
            };
            let mut entry = Entry { server_rev: item.rev, sent: Vec::new(), ..ours.clone() };
            outcome.pushed += 1;
            if !unchanged_since {
                entry.base = sent;
                self.entries.insert(id.clone(), entry);
            } else if entry.deleted {
                self.entries.remove(id);
                self.seen_deleted.insert(id.clone());
            } else {
                entry.dirty = false;
                entry.base = None;
                self.entries.insert(id.clone(), entry);
            }
            return Ok(());
        }

        // This device's version stays, with a number above both, and goes back up.
        let stand = |ours: &Entry, their_version: u64, base: Option<Content>| {
            let content = Content { version: ours.content.version.max(their_version) + 1, ..ours.content.clone() };
            Entry { sent: Vec::new(), server_rev: item.rev, content, deleted: false, dirty: true, base }
        };

        if !ours.dirty {
            let known = ours.content.version;
            match theirs {
                // News, or the same thing again. (Before versions existed, anything was news.)
                Remote::Live(content)
                    if content.version > known
                        || content.same_as(&ours.content)
                        || (content.version, known) == (0, 0) =>
                {
                    // The same thing under a lower number is an old version
                    // handed out again, one whose fields a later change
                    // happened to bring back. Its number is not taken: with
                    // it, every version between the two would be news again.
                    let version = content.version.max(known);
                    self.entries.insert(id.clone(), clean(Content { version, ..content }));
                    outcome.changed.push(id.clone());
                }
                // Not newer than what this device has, yet different.
                Remote::Live(content) => {
                    self.entries.insert(id.clone(), stand(&ours, content.version, Some(content.clone())));
                    self.keep_aside(id, content)?;
                    outcome.refused.push(id.clone());
                }
                Remote::Gone(version) if version > known => {
                    self.entries.remove(id);
                    self.seen_deleted.insert(id.clone());
                    outcome.changed.push(id.clone());
                }
                // A deletion from before this version, or one nobody sealed.
                Remote::Gone(_) | Remote::Unproven => {
                    let version = if let Remote::Gone(version) = theirs { version } else { 0 };
                    self.entries.insert(id.clone(), stand(&ours, version, None));
                    outcome.refused.push(id.clone());
                }
                Remote::Unreadable => unreachable!("handled above"),
            }
            return Ok(());
        }

        // Changed here and on another device. What this device knows the
        // server to have had of the item is what the change started from.
        // Of an item the server never confirmed to it, that is nothing,
        // however often it was changed here since: it was made here, and
        // the answer to the request that took it there was lost, or the
        // server was put back to an older state and forgotten
        // (`offer_everything_again`). A version that stood against a
        // deletion is numbered above it (`stand`).
        let known = match &ours.base {
            Some(base) => base.version,
            None if ours.server_rev == 0 => 0,
            None => ours.content.version,
        };
        match (ours.deleted, theirs) {
            // Deleted on both sides.
            (true, Remote::Gone(_) | Remote::Unproven) => {
                self.entries.remove(id);
                self.seen_deleted.insert(id.clone());
            }
            // Deleted here, and the server is behind what was deleted: an
            // old version handed out again brings nothing back. It may as
            // well be an edit by an app from before versions existed, so
            // what differs from what was deleted is kept as a copy.
            (true, Remote::Live(theirs)) if ours.base.as_ref().is_some_and(|base| theirs.version < base.version) => {
                self.entries.insert(id.clone(), Entry { sent: Vec::new(), server_rev: item.rev, ..ours.clone() });
                if !ours.base.as_ref().is_some_and(|base| base.same_as(&theirs)) {
                    self.keep_aside(id, theirs)?;
                }
                outcome.refused.push(id.clone());
            }
            // Deleted here, edited there: the edit wins.
            (true, Remote::Live(theirs)) => {
                self.entries.insert(id.clone(), clean(theirs));
                outcome.changed.push(id.clone());
            }
            // Edited here, deleted there, and what was deleted keeps data
            // as a file does. Such an item is only ever deleted for good
            // (`delete_for_good`), and the device that did it has the
            // server remove the data, at once or soon. Brought back by
            // this edit, as below, it would name data that is gone: a
            // file every device lists and none can open. So the deletion
            // stands, where it is newer than what this device knows the
            // server to have had, and the edit goes with the file. (Where
            // the edit reached the server first, it is the deletion that
            // loses, further up, and the data stays.)
            (false, Remote::Gone(version)) if crate::files::gone_with_its_data(&ours.content, version, known) => {
                self.entries.remove(id);
                self.seen_deleted.insert(id.clone());
                // What this edit had of data that the server never saw.
                let left = crate::files::data_since(&ours.content, &ours.base);
                if !left.is_empty() {
                    self.set_removal(id, Some(left));
                }
                outcome.changed.push(id.clone());
            }
            // Edited here, deleted there: the edit wins, and goes back up.
            (false, Remote::Gone(version)) => {
                self.entries.insert(id.clone(), stand(&ours, version, None));
            }
            (false, Remote::Unproven) => {
                self.entries.insert(id.clone(), stand(&ours, 0, None));
            }
            (false, Remote::Live(theirs)) if ours.content.same_as(&theirs) => {
                // As above: the number an old version came with is not taken.
                let version = theirs.version.max(ours.base.as_ref().map_or(0, |base| base.version));
                self.entries.insert(id.clone(), clean(Content { version, ..theirs }));
            }
            // The server is behind what this edit started from.
            (false, Remote::Live(theirs)) if ours.base.as_ref().is_some_and(|base| theirs.version < base.version) => {
                self.entries.insert(id.clone(), stand(&ours, theirs.version, Some(theirs.clone())));
                self.keep_aside(id, theirs)?;
                outcome.refused.push(id.clone());
            }
            (false, Remote::Live(theirs)) => match merged(&ours, &theirs) {
                Some(content) if content.same_as(&theirs) => {
                    self.entries.insert(id.clone(), clean(theirs));
                    outcome.changed.push(id.clone());
                }
                Some(content) => {
                    let entry = Entry {
                        sent: Vec::new(),
                        server_rev: item.rev,
                        content,
                        deleted: false,
                        dirty: true,
                        base: Some(theirs),
                    };
                    self.entries.insert(id.clone(), entry);
                    outcome.merged.push(id.clone());
                    outcome.changed.push(id.clone());
                }
                None => {
                    let copy_id = crypto::new_id()?;
                    let content = Content { conflict_of: Some(id.clone()), version: 1, ..ours.content };
                    let copy =
                        Entry { sent: Vec::new(), server_rev: 0, content, deleted: false, dirty: true, base: None };
                    self.entries.insert(copy_id.clone(), copy);
                    self.touched.insert(copy_id.clone());
                    self.entries.insert(id.clone(), clean(theirs));
                    outcome.changed.push(id.clone());
                    outcome.conflicts.push(Conflict { id: id.clone(), copy_id });
                }
            },
            (_, Remote::Unreadable) => unreachable!("handled above"),
        }
        Ok(())
    }

    /// Opens what the server sent for an item. Its word that the item is
    /// deleted counts for nothing; only what a device sealed does.
    /// With it come the marks it would have here if this device sent it.
    fn read_remote(&self, item: &ServerItem) -> (Remote, Vec<String>) {
        let opened = crypto::decode(&item.blob)
            .and_then(|sealed| Ok((crypto::open(&self.key, item.id.as_bytes(), &sealed)?, sealed)));
        let Ok((plain, sealed)) = opened else {
            return (if item.deleted { Remote::Unproven } else { Remote::Unreadable }, Vec::new());
        };
        let remote = match serde_json::from_slice(&plain) {
            Ok(Tombstone { deleted: true, version }) => Remote::Gone(version),
            _ => serde_json::from_slice(&plain).map_or(Remote::Unreadable, Remote::Live),
        };
        (remote, vec![mark(SEALED, &sealed), mark(READ, &plain)])
    }

    /// The server offered a version that is not newer than this device's, and
    /// this device cannot tell where it comes from: an old version handed out
    /// again, or an edit by an app from before versions existed. It is not
    /// taken, but not thrown away either: it becomes a copy next to the item.
    /// The copy's id follows from its content, so that every device that
    /// meets the same version makes the same copy, once.
    pub(crate) fn keep_aside(&mut self, id: &str, theirs: Content) -> Result<()> {
        let plain = serde_json::to_vec(&Content { version: 0, ..theirs.clone() }).map_err(invalid)?;
        let copy_id = crypto::derived_id(&[b"mysync copy", id.as_bytes(), &plain]);
        if !self.entries.contains_key(&copy_id) {
            let content = Content { conflict_of: Some(id.into()), version: 1, ..theirs };
            self.entries.insert(
                copy_id.clone(),
                Entry { sent: Vec::new(), server_rev: 0, content, deleted: false, dirty: true, base: None },
            );
            self.touched.insert(copy_id);
        }
        Ok(())
    }

    /// Decrypts a blob as the server holds it (also used to read old revisions).
    pub fn decrypt(&self, id: &str, blob: &str) -> Result<Content> {
        let plain = crypto::open_text(&self.key, id.as_bytes(), blob)?;
        serde_json::from_slice(&plain).map_err(|_| Error::Decrypt)
    }
}

/// The fields of an item of this kind of which the later value is the right
/// one when both sides changed it. Each app says which are its own.
fn later(kind: &str) -> &'static [&'static str] {
    [crate::tasks::later(kind), crate::books::later(kind), crate::recipes::later(kind)]
        .into_iter()
        .find(|fields| !fields.is_empty())
        .unwrap_or_default()
}

/// Both sides edited: combine them if that takes no choosing.
fn merged(ours: &Entry, theirs: &Content) -> Option<Content> {
    if ours.content.kind != theirs.kind || ours.content.conflict_of != theirs.conflict_of {
        return None;
    }
    // Even two offline first choices refer to one preference. The most
    // recent choice wins, with the server's value breaking a timestamp tie.
    if theirs.kind == THEME {
        if ours.content.updated_at <= theirs.updated_at {
            return Some(theirs.clone());
        }
        return Some(Content { version: ours.content.version.max(theirs.version) + 1, ..ours.content.clone() });
    }
    let base = ours.base.as_ref()?;
    Some(Content {
        kind: theirs.kind.clone(),
        created_at: ours.content.created_at.min(theirs.created_at),
        updated_at: ours.content.updated_at.max(theirs.updated_at),
        conflict_of: theirs.conflict_of.clone(),
        version: ours.content.version.max(theirs.version) + 1,
        fields: merge_fields_later(&base.fields, &ours.content.fields, &theirs.fields, later(&theirs.kind))?,
    })
}

fn view(id: &str, entry: &Entry) -> ItemView {
    ItemView { id: id.into(), content: entry.content.clone(), dirty: entry.dirty }
}

fn invalid(e: serde_json::Error) -> Error {
    Error::Invalid(e.to_string())
}

/// A minimal in-memory server with the real server's rules, for tests here
/// and in the crates that build on this one.
#[doc(hidden)]
pub mod testing {
    use crate::protocol::{Accepted, ServerItem, SyncRequest, SyncResponse};
    use std::collections::BTreeMap;

    #[derive(Default, Clone)]
    pub struct MemoryServer {
        pub seq: u64,
        /// Which database this is; a restored backup has another.
        pub epoch: String,
        pub items: BTreeMap<String, ServerItem>,
        /// Every version ever accepted, oldest first.
        pub history: Vec<ServerItem>,
        /// The most items one answer carries; 0 for all of them.
        pub page: usize,
    }

    impl MemoryServer {
        pub fn sync(&mut self, request: &SyncRequest) -> SyncResponse {
            let mut items: Vec<ServerItem> = self.items.values().filter(|i| i.rev > request.since).cloned().collect();
            items.sort_by_key(|i| i.rev);
            let more = self.page > 0 && items.len() > self.page;
            if more {
                items.truncate(self.page);
            }
            let page_end = items.last().map(|i| i.rev).filter(|_| more);
            let mut response = SyncResponse { items, more, ..Default::default() };
            for change in &request.changes {
                let current = self.items.get(&change.id);
                if current.map_or(0, |i| i.rev) == change.base_rev {
                    self.seq += 1;
                    let item = ServerItem {
                        id: change.id.clone(),
                        rev: self.seq,
                        deleted: change.deleted,
                        blob: change.blob.clone(),
                    };
                    self.history.push(item.clone());
                    self.items.insert(change.id.clone(), item);
                    response.accepted.push(Accepted { id: change.id.clone(), rev: self.seq });
                } else {
                    response.conflicts.push(current.cloned().unwrap_or(ServerItem {
                        id: change.id.clone(),
                        rev: 0,
                        deleted: true,
                        blob: String::new(),
                    }));
                }
            }
            response.items.retain(|item| !response.accepted.iter().any(|a| a.id == item.id));
            response.cursor = page_end.unwrap_or(self.seq);
            response.epoch = self.epoch.clone();
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::MemoryServer;
    use super::*;
    use serde_json::json;

    const KEY: Key = [7; 32];

    fn text(s: &str) -> Fields {
        json!({ "text": s }).as_object().unwrap().clone()
    }

    fn text_of(replica: &Replica, id: &str) -> String {
        replica.get(id).unwrap().content.fields["text"].as_str().unwrap().to_string()
    }

    fn sync(replica: &mut Replica, server: &mut MemoryServer) -> SyncOutcome {
        let request = replica.begin_sync().unwrap();
        let response = server.sync(&request);
        replica.finish_sync(&response).unwrap()
    }

    /// Syncs until nothing is left to send.
    fn settle(replica: &mut Replica, server: &mut MemoryServer) -> SyncOutcome {
        let mut total = sync(replica, server);
        while total.more {
            let next = sync(replica, server);
            total.more = next.more;
            total.conflicts.extend(next.conflicts);
            total.merged.extend(next.merged);
        }
        total
    }

    fn all_texts(replica: &Replica) -> Vec<String> {
        let mut texts: Vec<String> =
            replica.list().iter().map(|i| i.content.fields["text"].as_str().unwrap().to_string()).collect();
        texts.sort();
        texts
    }

    #[test]
    fn theme_is_one_encrypted_account_item_and_system_is_the_default() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        assert_eq!(a.theme(), "system");
        assert_ne!(a.theme_id(), Replica::new([8; 32]).theme_id());
        a.set_theme("system", 1).unwrap();
        assert!(a.set_theme("invalid", 2).is_err());
        assert_eq!(a.unsent(), 0);
        // First choices on two devices before either has synced.
        a.set_theme("light", 3).unwrap();
        b.set_theme("dark", 4).unwrap();
        settle(&mut a, &mut server);
        assert!(settle(&mut b, &mut server).conflicts.is_empty());
        settle(&mut a, &mut server);
        assert_eq!(a.theme(), "dark");
        assert_eq!(a.list().len(), 1);
        assert!(a.notes().is_empty());
        let newest = &server.items[&a.theme_id()];
        let mut page = Replica::new(KEY);
        page.load_theme(RevisionPage {
            revisions: vec![crate::protocol::Revision {
                rev: newest.rev,
                blob: newest.blob.clone(),
                deleted: false,
                created_at: 4,
            }],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(page.theme(), "dark");
        assert_eq!(page.theme_revision(), newest.rev);
        page.set_theme("system", 5).unwrap();
        settle(&mut page, &mut server);
        settle(&mut b, &mut server);
        assert_eq!(b.theme(), "system");
        assert_eq!(b.list().len(), 1);
    }

    #[test]
    fn a_note_travels_between_devices() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("hello"), 1).unwrap();
        assert_eq!(a.unsent(), 1);
        assert_eq!(sync(&mut a, &mut server).pushed, 1);
        assert_eq!(a.unsent(), 0);
        assert_eq!(sync(&mut b, &mut server).changed, vec![id.clone()]);
        assert_eq!(text_of(&b, &id), "hello");

        b.update(&id, text("hello world"), 2).unwrap();
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        assert_eq!(text_of(&a, &id), "hello world");
    }

    #[test]
    fn the_server_only_sees_ciphertext() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        a.create("note", text("a very secret sentence"), 1).unwrap();
        sync(&mut a, &mut server);
        let stored = serde_json::to_string(&server.items).unwrap();
        assert!(!stored.contains("secret") && !stored.contains("note"));
    }

    #[test]
    fn edits_to_different_lines_merge() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("one\ntwo\nthree\nfour\nfive\n"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        a.update(&id, text("ONE\ntwo\nthree\nfour\nfive\n"), 2).unwrap();
        b.update(&id, text("one\ntwo\nthree\nfour\nFIVE\n"), 3).unwrap();
        sync(&mut a, &mut server);
        let outcome = settle(&mut b, &mut server);
        assert_eq!(outcome.merged, vec![id.clone()]);
        assert!(outcome.conflicts.is_empty());
        sync(&mut a, &mut server);
        for replica in [&a, &b] {
            assert_eq!(text_of(replica, &id), "ONE\ntwo\nthree\nfour\nFIVE\n");
            assert_eq!(replica.list().len(), 1);
        }
    }

    #[test]
    fn colliding_edits_keep_both_versions() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("shopping: milk"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        a.update(&id, text("shopping: milk, eggs"), 2).unwrap();
        b.update(&id, text("shopping: bread"), 3).unwrap();
        sync(&mut a, &mut server);
        let outcome = settle(&mut b, &mut server);
        assert_eq!(outcome.conflicts.len(), 1);
        let copy_id = &outcome.conflicts[0].copy_id;
        assert_eq!(text_of(&b, &id), "shopping: milk, eggs");
        assert_eq!(text_of(&b, copy_id), "shopping: bread");
        assert_eq!(b.get(copy_id).unwrap().content.conflict_of, Some(id.clone()));

        sync(&mut a, &mut server);
        assert_eq!(all_texts(&a), all_texts(&b));
        assert_eq!(all_texts(&a), vec!["shopping: bread", "shopping: milk, eggs"]);
    }

    #[test]
    fn an_edit_beats_a_deletion_made_elsewhere() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("keep me"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // Deleted on A first, edited on B.
        a.delete(&id, 2).unwrap();
        b.update(&id, text("keep me, edited"), 3).unwrap();
        sync(&mut a, &mut server);
        settle(&mut b, &mut server);
        sync(&mut a, &mut server);
        assert_eq!(text_of(&a, &id), "keep me, edited");
        assert_eq!(text_of(&b, &id), "keep me, edited");

        // Edited on A first, deleted on B.
        a.update(&id, text("edited again"), 4).unwrap();
        b.delete(&id, 5).unwrap();
        sync(&mut a, &mut server);
        settle(&mut b, &mut server);
        assert_eq!(text_of(&b, &id), "edited again");
    }

    #[test]
    fn deleting_on_both_devices_is_not_a_conflict() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("x"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        a.delete(&id, 2).unwrap();
        b.delete(&id, 2).unwrap();
        sync(&mut a, &mut server);
        let outcome = settle(&mut b, &mut server);
        assert!(outcome.conflicts.is_empty());
        assert!(a.list().is_empty() && b.list().is_empty());
        assert_eq!(b.unsent(), 0);
    }

    #[test]
    fn a_lost_response_does_not_create_a_conflict() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("v1"), 1).unwrap();
        sync(&mut a, &mut server);
        a.update(&id, text("v2"), 2).unwrap();

        // The server applies the change, but the answer never arrives.
        let request = a.begin_sync().unwrap();
        server.sync(&request);
        a.abort_sync();
        assert_eq!(a.unsent(), 1);

        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty());
        assert_eq!(a.unsent(), 0);
        assert_eq!(a.list().len(), 1);
        assert_eq!(text_of(&a, &id), "v2");
    }

    #[test]
    fn many_changes_go_out_a_few_at_a_time() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        a.set_push_limit(PushLimit { changes: 2, bytes: usize::MAX });
        for n in 0..5 {
            a.create("note", text(&format!("note {n}")), n).unwrap();
        }
        assert_eq!(a.begin_sync().unwrap().changes.len(), 2);
        a.abort_sync();
        let first = sync(&mut a, &mut server);
        assert!((first.pushed, a.unsent(), first.more) == (2, 3, true));
        settle(&mut a, &mut server);
        assert_eq!(a.unsent(), 0);
        sync(&mut b, &mut server);
        assert_eq!(b.list().len(), 5);

        // One change too big for the limit still goes, alone.
        a.set_push_limit(PushLimit { changes: 10, bytes: 1 });
        a.create("note", text("big"), 9).unwrap();
        a.create("note", text("big too"), 9).unwrap();
        assert_eq!(a.begin_sync().unwrap().changes.len(), 1);
    }

    #[test]
    fn what_is_new_comes_in_pages_until_there_is_no_more() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        for n in 0..5 {
            a.create("note", text(&format!("note {n}")), n).unwrap();
        }
        sync(&mut a, &mut server);
        server.page = 2;

        // Something of its own goes up with the first page, and is not
        // mistaken for news when a later page brings it back.
        let own = b.create("note", text("mine"), 9).unwrap();
        let first = sync(&mut b, &mut server);
        assert!((first.changed.len(), first.pushed, first.more) == (2, 1, true));
        let second = sync(&mut b, &mut server);
        assert!((second.changed.len(), second.more) == (2, true));
        let third = sync(&mut b, &mut server);
        // The last page: one more note, and its own, which is no news.
        assert!((third.changed.len(), third.more) == (1, false));
        assert_eq!((b.list().len(), b.unsent(), text_of(&b, &own)), (6, 0, "mine".to_string()));

        // An answer that says "more" without moving on is not asked again.
        let request = b.begin_sync().unwrap();
        let stalled = SyncResponse { more: true, ..server.sync(&request) };
        assert!(!b.finish_sync(&stalled).unwrap().more);
    }

    #[test]
    fn a_sync_that_only_fetches_takes_in_what_is_new_and_sends_nothing() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let shared = a.create("note", text("one\ntwo\nthree\nfour\nfive\n"), 1).unwrap();
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        // The other device goes on: three notes more, and a line in the one both have.
        for n in 0..3 {
            a.create("note", text(&format!("note {n}")), 2 + n).unwrap();
        }
        a.update(&shared, text("ONE\ntwo\nthree\nfour\nfive\n"), 5).unwrap();
        settle(&mut a, &mut server);
        server.page = 2;
        // This one has changes waiting: a note of its own, and another line in the shared one.
        let own = b.create("note", text("mine"), 6).unwrap();
        b.update(&shared, text("one\ntwo\nthree\nfour\nFIVE\n"), 7).unwrap();
        let (accepted, waiting) = (server.history.len(), b.unsent());

        let request = b.begin_fetch().unwrap();
        assert!(request.changes.is_empty());
        // One sync at a time, of whichever kind.
        assert!(b.begin_sync().is_err() && b.begin_fetch().is_err());
        let first = b.finish_sync(&server.sync(&request)).unwrap();
        // More to fetch is all that "more" says here: what waits is held back on purpose.
        assert!((first.changed.len(), first.pushed, first.more) == (2, 0, true));
        let request = b.begin_fetch().unwrap();
        let second = b.finish_sync(&server.sync(&request)).unwrap();
        assert!((second.pushed, second.more) == (0, false));
        // Nothing went out, and nothing that waited was lost or taken for sent.
        assert_eq!((server.history.len(), b.unsent()), (accepted, waiting));
        assert_eq!(text_of(&b, &own), "mine");
        // What came in for a note that is changed here was merged, as in any sync.
        assert_eq!(text_of(&b, &shared), "ONE\ntwo\nthree\nfour\nFIVE\n");
        assert_eq!(b.list().len(), 5);

        // A fetch that got no answer leaves the next sync a full one again.
        b.begin_fetch().unwrap();
        b.abort_sync();
        let last = settle(&mut b, &mut server);
        assert!(last.conflicts.is_empty() && !last.more);
        assert_eq!(b.unsent(), 0);
        settle(&mut a, &mut server);
        assert_eq!(text_of(&a, &shared), "ONE\ntwo\nthree\nfour\nFIVE\n");
        assert_eq!(a.list().len(), 5);
    }

    #[test]
    fn what_cannot_be_read_does_not_keep_the_rest_waiting() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let stuck = a.create("note", text("a"), 1).unwrap();
        sync(&mut a, &mut server);
        plant(&mut server, &stuck, false, "AAAA");
        a.update(&stuck, text("a, edited"), 2).unwrap();
        sync(&mut a, &mut server);
        a.set_push_limit(PushLimit { changes: 1, bytes: usize::MAX });
        let (one, two) = (a.create("note", text("b"), 3).unwrap(), a.create("note", text("c"), 3).unwrap());
        settle(&mut a, &mut server);
        assert!(server.items.contains_key(&one) && server.items.contains_key(&two));
        assert_eq!((a.unsent(), text_of(&a, &stuck)), (1, "a, edited".to_string()));
    }

    #[test]
    fn an_edit_made_during_a_sync_is_sent_by_the_next_one() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("v1"), 1).unwrap();
        let request = a.begin_sync().unwrap();
        a.update(&id, text("v2"), 2).unwrap();
        let outcome = a.finish_sync(&server.sync(&request)).unwrap();
        assert!(outcome.more);
        assert_eq!(text_of(&a, &id), "v2");
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        assert_eq!(text_of(&b, &id), "v2");
    }

    #[test]
    fn an_unsynced_item_can_be_deleted_without_a_trace() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("draft"), 1).unwrap();
        a.delete(&id, 2).unwrap();
        assert_eq!(a.unsent(), 0);
        sync(&mut a, &mut server);
        assert!(server.items.is_empty());
    }

    #[test]
    fn the_replica_survives_being_stored_and_reloaded() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let synced = a.create("note", text("synced"), 1).unwrap();
        sync(&mut a, &mut server);
        let unsent = a.create("note", text("unsent"), 2).unwrap();
        a.update(&synced, text("synced, then edited"), 3).unwrap();

        let mut disk: BTreeMap<String, String> = BTreeMap::new();
        for op in a.drain_persist().unwrap() {
            match op.value {
                Some(value) => disk.insert(op.key, value),
                None => disk.remove(&op.key),
            };
        }
        assert!(a.drain_persist().unwrap().is_empty());
        assert!(!serde_json::to_string(&disk).unwrap().contains("synced"), "stored encrypted");

        let mut reloaded = Replica::load(KEY, disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        assert_eq!(reloaded.unsent(), 2);
        assert_eq!(text_of(&reloaded, &unsent), "unsent");
        let outcome = settle(&mut reloaded, &mut server);
        assert!(outcome.conflicts.is_empty());
        assert_eq!(server.items.len(), 2);
        assert!(Replica::load([8; 32], disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).is_err());
    }

    #[test]
    fn what_another_program_stored_is_taken_in_and_sent() {
        let mut server = MemoryServer::default();
        let mut app = Replica::new(KEY);
        let known = app.create("note", text("the app's own"), 1).unwrap();
        sync(&mut app, &mut server);
        let mut disk: Vec<(String, String)> =
            app.drain_persist().unwrap().into_iter().filter_map(|op| Some((op.key, op.value?))).collect();

        // The extension reads the same records, adds an item and stores it.
        let mut extension = Replica::load(KEY, disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        let made = extension.create("note", text("made elsewhere"), 2).unwrap();
        let written = extension.drain_persist().unwrap();
        assert_eq!(written.len(), 1);
        disk.extend(written.into_iter().filter_map(|op| Some((op.key, op.value?))));

        let records = || disk.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        assert_eq!(app.adopt(records()), 1);
        assert_eq!(
            (text_of(&app, &made), text_of(&app, &known)),
            ("made elsewhere".to_string(), "the app's own".to_string())
        );
        assert_eq!(app.unsent(), 1);
        // Once is enough, and nothing needs storing: it is stored already.
        assert_eq!(app.adopt(records()), 0);
        assert!(app.drain_persist().unwrap().is_empty());
        sync(&mut app, &mut server);
        assert!(server.items.contains_key(&made));

        // What this replica deleted and has not yet taken off the disk does not come back.
        let gone = app.create("note", text("short-lived"), 3).unwrap();
        let stored: Vec<(String, String)> =
            app.drain_persist().unwrap().into_iter().filter_map(|op| Some((op.key, op.value?))).collect();
        sync(&mut app, &mut server);
        app.delete(&gone, 4).unwrap();
        assert_eq!(app.adopt(stored.iter().map(|(k, v)| (k.as_str(), v.as_str()))), 0);
    }

    #[test]
    fn a_crash_after_the_server_accepted_is_harmless() {
        // The device stores its state, syncs, and loses power before storing
        // the result: it restarts from the earlier state.
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("v1"), 1).unwrap();
        let ops = a.drain_persist().unwrap();
        sync(&mut a, &mut server);

        let records: Vec<(String, String)> = ops.into_iter().map(|op| (op.key, op.value.unwrap())).collect();
        let mut restarted = Replica::load(KEY, records.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        let outcome = settle(&mut restarted, &mut server);
        assert!(outcome.conflicts.is_empty());
        assert_eq!(restarted.list().len(), 1);
        assert_eq!(text_of(&restarted, &id), "v1");
        assert_eq!(restarted.unsent(), 0);
    }

    #[test]
    fn an_undecryptable_item_is_reported_and_left_alone() {
        let (mut server, mut a, mut stranger) = (MemoryServer::default(), Replica::new(KEY), Replica::new([9; 32]));
        a.create("note", text("mine"), 1).unwrap();
        sync(&mut a, &mut server);
        let outcome = sync(&mut stranger, &mut server);
        assert_eq!(outcome.unreadable.len(), 1);
        assert!(stranger.list().is_empty());
    }

    #[test]
    fn a_server_restored_from_an_old_backup_is_noticed() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        a.create("note", text("one"), 1).unwrap();
        sync(&mut a, &mut server);
        let backup = server.clone();
        a.create("note", text("two"), 2).unwrap();
        sync(&mut a, &mut server);

        let mut server = backup;
        let outcome = sync(&mut a, &mut server);
        assert!(outcome.server_rolled_back);
        assert_eq!(a.list().len(), 2, "nothing removed locally");
        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty());
        assert_eq!(server.items.len(), 2, "the server has everything again");
        assert_eq!((a.list().len(), a.unsent()), (2, 0));
    }

    /// What a server in the wrong hands can do: put anything it likes, or
    /// anything it has ever held, in an item's place.
    fn plant(server: &mut MemoryServer, id: &str, deleted: bool, blob: &str) {
        server.seq += 1;
        let item = ServerItem { id: id.into(), rev: server.seq, deleted, blob: blob.into() };
        server.items.insert(id.into(), item);
    }

    #[test]
    fn a_deletion_the_server_made_up_is_refused() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("keep me"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        plant(&mut server, &id, true, "");
        // The first device to notice says so, and puts the note back.
        assert_eq!(settle(&mut a, &mut server).refused, vec![id.clone()]);
        settle(&mut b, &mut server);
        for replica in [&a, &b] {
            assert_eq!(text_of(replica, &id), "keep me");
            assert_eq!(replica.unsent(), 0);
        }
        assert!(!server.items[&id].deleted);
        let mut c = Replica::new(KEY);
        sync(&mut c, &mut server);
        assert_eq!(text_of(&c, &id), "keep me");
    }

    #[test]
    fn a_deletion_by_a_device_goes_through_but_cannot_be_played_again() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("one"), 1).unwrap();
        let other = a.create("note", text("other"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // A real deletion reaches the other device.
        a.delete(&other, 2).unwrap();
        sync(&mut a, &mut server);
        assert!(server.items[&other].deleted && !server.items[&other].blob.is_empty());
        assert_eq!(sync(&mut b, &mut server).changed, vec![other.clone()]);
        assert!(b.get(&other).is_none());

        // A deletes, B edits meanwhile: the edit wins and the note is back.
        a.delete(&id, 3).unwrap();
        sync(&mut a, &mut server);
        let tombstone = server.items[&id].blob.clone();
        b.update(&id, text("one, edited"), 4).unwrap();
        settle(&mut b, &mut server);
        sync(&mut a, &mut server);
        assert_eq!(text_of(&a, &id), "one, edited");

        // The old deletion, handed out once more, deletes nothing.
        plant(&mut server, &id, true, &tombstone);
        assert_eq!(settle(&mut a, &mut server).refused, vec![id.clone()]);
        settle(&mut b, &mut server);
        for replica in [&a, &b] {
            assert_eq!(text_of(replica, &id), "one, edited");
        }
        assert!(!server.items[&id].deleted);
    }

    #[test]
    fn an_older_version_handed_out_again_is_refused_and_kept_aside_once() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("first"), 1).unwrap();
        sync(&mut a, &mut server);
        let first = server.items[&id].blob.clone();
        a.update(&id, text("second"), 2).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        plant(&mut server, &id, false, &first);
        let seen_by_a = sync(&mut a, &mut server);
        let seen_by_b = sync(&mut b, &mut server);
        assert_eq!((seen_by_a.refused, seen_by_b.refused), (vec![id.clone()], vec![id.clone()]));
        for _ in 0..2 {
            settle(&mut a, &mut server);
            settle(&mut b, &mut server);
        }
        for replica in [&a, &b] {
            assert_eq!(text_of(replica, &id), "second");
            // Both devices met the old version; it is kept as one copy, not two.
            assert_eq!(all_texts(replica), ["first", "second"]);
            assert_eq!(replica.unsent(), 0);
        }
        let copy = a.list().into_iter().find(|item| item.id != id).unwrap();
        assert_eq!(copy.content.conflict_of, Some(id.clone()));

        // The same goes for an edit under way when the server goes back.
        a.update(&id, text("third"), 3).unwrap();
        sync(&mut a, &mut server);
        a.update(&id, text("fourth"), 4).unwrap();
        plant(&mut server, &id, false, &first);
        assert_eq!(settle(&mut a, &mut server).refused, vec![id.clone()]);
        assert_eq!(all_texts(&a), ["first", "fourth"]);
        sync(&mut b, &mut server);
        assert_eq!(all_texts(&b), ["first", "fourth"]);
    }

    #[test]
    fn an_older_version_with_the_fields_of_today_does_not_open_the_way_back() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("kept"), 1).unwrap();
        sync(&mut a, &mut server);
        let first = server.items[&id].blob.clone();
        a.update(&id, text("dropped"), 2).unwrap();
        sync(&mut a, &mut server);
        let second = server.items[&id].blob.clone();
        // The change is undone: the newest version reads as the first did.
        a.update(&id, text("kept"), 3).unwrap();
        sync(&mut a, &mut server);

        // The first version changes nothing to see, and must not make the
        // second one news.
        plant(&mut server, &id, false, &first);
        assert!(settle(&mut a, &mut server).refused.is_empty());
        plant(&mut server, &id, false, &second);
        assert_eq!(settle(&mut a, &mut server).refused, vec![id.clone()]);
        assert_eq!(text_of(&a, &id), "kept");
        settle(&mut a, &mut server);
        assert_eq!(a.unsent(), 0);
        let mut b = Replica::new(KEY);
        sync(&mut b, &mut server);
        assert_eq!(text_of(&b, &id), "kept");
    }

    #[test]
    fn an_older_version_handed_out_again_does_not_undo_a_deletion() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("first"), 1).unwrap();
        sync(&mut a, &mut server);
        let first = server.items[&id].blob.clone();
        a.update(&id, text("second"), 2).unwrap();
        sync(&mut a, &mut server);

        // The server answers the deletion with a version from before it.
        a.delete(&id, 3).unwrap();
        plant(&mut server, &id, false, &first);
        assert_eq!(settle(&mut a, &mut server).refused, vec![id.clone()]);
        assert!(a.get(&id).is_none());
        settle(&mut a, &mut server);
        assert!(server.items[&id].deleted);
        assert_eq!(a.unsent(), 0);
        // What it held is not thrown away: it is a copy now.
        assert_eq!(all_texts(&a), ["first"]);

        // The deleted version itself, handed out again, leaves no copy.
        let kept = a.create("note", text("kept"), 4).unwrap();
        sync(&mut a, &mut server);
        let again = server.items[&kept].blob.clone();
        a.update(&kept, text("changed"), 5).unwrap();
        a.update(&kept, text("kept"), 6).unwrap();
        sync(&mut a, &mut server);
        a.delete(&kept, 7).unwrap();
        plant(&mut server, &kept, false, &again);
        settle(&mut a, &mut server);
        assert!(server.items[&kept].deleted);
        assert_eq!(all_texts(&a), ["first"]);

        // An edit by another device still beats a deletion.
        let other = a.create("note", text("one"), 8).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        b.update(&other, text("one, edited"), 9).unwrap();
        sync(&mut b, &mut server);
        a.delete(&other, 10).unwrap();
        settle(&mut a, &mut server);
        assert_eq!(text_of(&a, &other), "one, edited");
    }

    #[test]
    fn an_edit_by_an_app_from_before_versions_outlives_a_deletion_as_a_copy() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("first"), 1).unwrap();
        sync(&mut a, &mut server);
        a.update(&id, text("second"), 2).unwrap();
        sync(&mut a, &mut server);

        // Deleted here while an old app, which writes no version, saves new words.
        a.delete(&id, 3).unwrap();
        let content =
            json!({ "type": "note", "created_at": 1, "updated_at": 3, "fields": { "text": "edited by an old app" } });
        let edit = crypto::seal_text(&KEY, id.as_bytes(), content.to_string().as_bytes()).unwrap();
        plant(&mut server, &id, false, &edit);
        assert_eq!(settle(&mut a, &mut server).refused, vec![id.clone()]);
        settle(&mut a, &mut server);
        assert!(a.get(&id).is_none());
        assert!(server.items[&id].deleted);
        assert_eq!(a.unsent(), 0);

        // The words are not lost: every device finds them in a copy.
        assert_eq!(all_texts(&a), ["edited by an old app"]);
        settle(&mut b, &mut server);
        assert!(b.get(&id).is_none());
        assert_eq!(all_texts(&b), ["edited by an old app"]);
    }

    #[test]
    fn items_from_before_versions_still_arrive() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let old = |words: &str| {
            let content = json!({ "type": "note", "created_at": 1, "updated_at": 1, "fields": { "text": words } });
            crypto::seal_text(&KEY, b"legacy", content.to_string().as_bytes()).unwrap()
        };
        plant(&mut server, "legacy", false, &old("then"));
        // A deletion from then has no proof; of an item this device never had, it changes nothing.
        plant(&mut server, "long-gone", true, "");
        assert_eq!(sync(&mut a, &mut server).changed, vec!["legacy".to_string()]);
        assert_eq!(a.list().len(), 1);
        plant(&mut server, "legacy", false, &old("then, edited by an old app"));
        sync(&mut a, &mut server);
        assert_eq!(text_of(&a, "legacy"), "then, edited by an old app");

        // Once edited here it has a version, and the old ones are no longer news.
        a.update("legacy", text("now"), 2).unwrap();
        sync(&mut a, &mut server);
        plant(&mut server, "legacy", false, &old("then"));
        assert_eq!(settle(&mut a, &mut server).refused, vec!["legacy".to_string()]);
        assert_eq!(all_texts(&a), ["now", "then"]);
    }

    /// The request reaches the server; the answer does not come back.
    fn sync_losing_the_answer(replica: &mut Replica, server: &mut MemoryServer) {
        let request = replica.begin_sync().unwrap();
        server.sync(&request);
        replica.abort_sync();
    }

    #[test]
    fn a_restored_server_is_noticed_even_after_another_device_filled_it_up_again() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        server.epoch = "first".into();
        a.create("note", text("a1"), 1).unwrap();
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        // What `mysync backup` writes carries a name of its own.
        let backup = MemoryServer { epoch: "second".into(), ..server.clone() };
        a.create("note", text("a2"), 2).unwrap();
        a.create("note", text("a3"), 3).unwrap();
        settle(&mut a, &mut server);

        // The backup is put back, and B, which never saw a2 and a3, gets
        // there first with enough of its own to pass A's count.
        let mut server = backup;
        for n in 0..5 {
            b.create("note", text(&format!("b{n}")), 10 + n).unwrap();
        }
        assert!(settle(&mut b, &mut server).server_rolled_back);
        assert!(server.seq > 3);
        assert!(sync(&mut a, &mut server).server_rolled_back);
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        assert_eq!(server.items.len(), 8, "the server has everything again");
        assert_eq!(all_texts(&a), all_texts(&b));
        assert_eq!((a.list().len(), a.unsent(), b.unsent()), (8, 0, 0));
    }

    #[test]
    fn a_number_handed_out_twice_means_the_server_lost_something() {
        // No names here, as with a server from before they existed.
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        a.create("note", text("one"), 1).unwrap();
        sync(&mut a, &mut server);
        let backup = server.clone();
        a.create("note", text("two"), 2).unwrap();
        a.create("note", text("three"), 3).unwrap();
        sync(&mut a, &mut server);

        // Back to the backup; B adds one, A adds one. The server's count is
        // then where A left it, but the number A's note gets is not new.
        let mut server = backup;
        b.create("note", text("b"), 4).unwrap();
        settle(&mut b, &mut server);
        a.create("note", text("four"), 5).unwrap();
        let outcome = sync(&mut a, &mut server);
        assert_eq!(server.seq, 3);
        assert!(outcome.server_rolled_back);
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        assert_eq!(server.items.len(), 5, "the server has everything again");
        assert_eq!(all_texts(&a), all_texts(&b));
    }

    #[test]
    fn a_change_whose_answer_was_lost_is_not_taken_for_somebody_elses() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("hello"), 1).unwrap();
        sync(&mut a, &mut server);

        // Typing goes on while the answer is lost: one's own half sentence
        // must not come back as a conflict copy.
        a.update(&id, text("hello wor"), 2).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        a.update(&id, text("hello world"), 3).unwrap();
        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty() && outcome.merged.is_empty());
        assert_eq!(all_texts(&a), ["hello world"]);
        assert_eq!((server.items.len(), a.unsent()), (1, 0));

        // The same, twice in a row and across a restart.
        a.update(&id, text("hello world!"), 4).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        let records: Vec<(String, String)> =
            a.drain_persist().unwrap().into_iter().filter_map(|op| Some((op.key, op.value?))).collect();
        assert!(!records.is_empty(), "what was sent is stored");
        a.update(&id, text("hello world!!"), 5).unwrap();
        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty());
        assert_eq!(all_texts(&a), ["hello world!!"]);
    }

    #[test]
    fn own_changes_are_known_however_many_answers_were_lost() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("hello"), 1).unwrap();
        sync(&mut a, &mut server);

        // Typing goes on through one unanswered request after another. The
        // server takes the first and, the note having moved on, none after.
        for (n, typed) in ["hello w", "hello wo", "hello wor", "hello worl", "hello world"].into_iter().enumerate() {
            a.update(&id, text(typed), 2 + n as i64).unwrap();
            sync_losing_the_answer(&mut a, &mut server);
        }
        assert_eq!(server.history.len(), 2, "the note as it was made, and as it first went out again");
        assert_eq!(a.decrypt(&id, &server.items[&id].blob).unwrap().fields, text("hello w"));

        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty() && outcome.merged.is_empty() && outcome.changed.is_empty());
        assert_eq!((all_texts(&a), a.unsent()), (vec!["hello world".to_string()], 0));
        settle(&mut b, &mut server);
        assert_eq!(all_texts(&b), ["hello world"]);

        // Requests that never arrive hold nothing back: the first sync that
        // gets through leaves the server with the note as it is now.
        for (n, typed) in ["hello world,", "hello world, again"].into_iter().enumerate() {
            a.update(&id, text(typed), 10 + n as i64).unwrap();
            a.begin_sync().unwrap();
            a.abort_sync();
        }
        let outcome = sync(&mut a, &mut server);
        assert!((outcome.pushed, outcome.more, a.unsent()) == (1, false, 0));
        assert_eq!(a.decrypt(&id, &server.items[&id].blob).unwrap().fields, text("hello world, again"));
    }

    #[test]
    fn own_changes_are_known_after_any_number_of_unanswered_requests() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("typed: "), 1).unwrap();
        sync(&mut a, &mut server);

        // The server takes one more letter and its answer is lost. Then, for
        // a long time, a letter is typed before every request, and none of
        // them arrives.
        let mut typed = String::from("typed: a");
        a.update(&id, text(&typed), 2).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        for n in 0..1500 {
            typed.push(char::from(b'b' + (n % 25) as u8));
            a.update(&id, text(&typed), 3 + n).unwrap();
            a.begin_sync().unwrap();
            a.abort_sync();
        }
        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty() && outcome.merged.is_empty() && outcome.changed.is_empty());
        assert_eq!((all_texts(&a), a.unsent()), (vec![typed.clone()], 0));
        settle(&mut b, &mut server);
        assert_eq!(all_texts(&b), [typed]);
    }

    #[test]
    fn asking_again_with_nothing_changed_leaves_nothing_more_to_store() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("hello"), 1).unwrap();
        sync(&mut a, &mut server);
        a.update(&id, text("hello world"), 2).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        assert!(!a.drain_persist().unwrap().is_empty());

        // As when the app looks for a connection every few seconds: the
        // same request goes out again, and the record does not grow.
        for _ in 0..5 {
            let request = a.begin_sync().unwrap();
            assert_eq!(request.changes[0].blob, server.items[&id].blob);
            a.abort_sync();
            assert!(a.drain_persist().unwrap().is_empty());
        }
        let outcome = settle(&mut a, &mut server);
        assert!(outcome.conflicts.is_empty() && outcome.merged.is_empty() && outcome.changed.is_empty());
        assert_eq!((all_texts(&a), a.unsent(), server.history.len()), (vec!["hello world".to_string()], 0, 2));
    }

    #[test]
    fn another_devices_identical_edit_is_not_taken_for_the_request_under_way() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("Meet Monday"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // Both make the same change in the same millisecond, so that what
        // each seals reads the same. B's gets there first.
        a.update(&id, text("Meet Tuesday"), 2).unwrap();
        b.update(&id, text("Meet Tuesday"), 2).unwrap();
        assert_eq!(a.get(&id).unwrap().content, b.get(&id).unwrap().content);
        sync(&mut b, &mut server);

        // A's request is under way when A changes the line again. What the
        // server hands back is B's, not what A sent: both are kept.
        let request = a.begin_sync().unwrap();
        a.update(&id, text("Meet Friday"), 3).unwrap();
        let outcome = a.finish_sync(&server.sync(&request)).unwrap();
        assert_eq!((outcome.conflicts.len(), outcome.pushed), (1, 0));
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        assert_eq!(all_texts(&a), ["Meet Friday", "Meet Tuesday"]);
        assert_eq!(all_texts(&b), all_texts(&a));

        // The same when the answer to an earlier request of A's was lost.
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("Meet Monday"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        a.update(&id, text("Meet Tuesday"), 2).unwrap();
        b.update(&id, text("Meet Tuesday"), 2).unwrap();
        sync(&mut b, &mut server);
        sync_losing_the_answer(&mut a, &mut server);
        a.update(&id, text("Meet Friday"), 3).unwrap();
        assert_eq!(settle(&mut a, &mut server).conflicts.len(), 1);
        settle(&mut b, &mut server);
        assert_eq!(all_texts(&a), ["Meet Friday", "Meet Tuesday"]);
        assert_eq!(all_texts(&b), all_texts(&a));
    }

    #[test]
    fn what_an_earlier_version_of_the_app_remembered_is_still_known() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("hello"), 1).unwrap();
        sync(&mut a, &mut server);
        a.update(&id, text("hello wor"), 2).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        a.update(&id, text("hello world"), 3).unwrap();

        // The record as it was written then: the version sent, whole, as `sent`.
        let name = format!("{ITEM_PREFIX}{id}");
        let mut entry = serde_json::to_value(&a.entries[&id]).unwrap();
        let sent = a.decrypt(&id, &server.items[&id].blob).unwrap();
        entry.as_object_mut().unwrap().remove("unanswered").expect("the mark of what was sent");
        entry["sent"] = json!([{ "content": sent, "deleted": false }]);
        let record = crypto::seal_text(&KEY, name.as_bytes(), entry.to_string().as_bytes()).unwrap();

        let mut updated = Replica::load(KEY, [(name.as_str(), record.as_str())]).unwrap();
        let outcome = settle(&mut updated, &mut server);
        assert!(outcome.conflicts.is_empty() && outcome.merged.is_empty() && outcome.changed.is_empty());
        assert_eq!((all_texts(&updated), updated.unsent()), (vec!["hello world".to_string()], 0));
    }

    #[test]
    fn a_request_under_way_when_the_app_stops_is_not_forgotten() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("hello"), 1).unwrap();
        sync(&mut a, &mut server);
        let mut disk = BTreeMap::new();
        let mut store = |replica: &mut Replica| {
            disk.extend(replica.drain_persist().unwrap().into_iter().filter_map(|op| Some((op.key, op.value?))));
            disk.clone()
        };

        // What is about to go out is marked, and the mark stored, before it
        // goes. More is typed, the server takes the request, and the app is
        // stopped before the answer: only what is stored says what was sent.
        a.update(&id, text("hello wor"), 2).unwrap();
        let request = a.begin_sync().unwrap();
        store(&mut a);
        a.update(&id, text("hello world"), 3).unwrap();
        let disk = store(&mut a);
        server.sync(&request);

        let mut restarted = Replica::load(KEY, disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        let outcome = settle(&mut restarted, &mut server);
        assert!(outcome.conflicts.is_empty() && outcome.merged.is_empty() && outcome.changed.is_empty());
        assert_eq!((all_texts(&restarted), restarted.unsent()), (vec!["hello world".to_string()], 0));
        assert_eq!(restarted.decrypt(&id, &server.items[&id].blob).unwrap().fields, text("hello world"));
    }

    #[test]
    fn another_devices_edit_still_merges_or_collides_after_a_lost_answer() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("one\ntwo\nthree\n"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // A's request never arrives, and A types on. B changes another line.
        a.update(&id, text("ONE\ntwo\nthree\n"), 2).unwrap();
        a.begin_sync().unwrap();
        a.abort_sync();
        a.update(&id, text("ONE!\ntwo\nthree\n"), 3).unwrap();
        b.update(&id, text("one\ntwo\nTHREE\n"), 4).unwrap();
        sync(&mut b, &mut server);
        let outcome = settle(&mut a, &mut server);
        assert_eq!((outcome.merged, outcome.conflicts), (vec![id.clone()], vec![]));
        assert_eq!(all_texts(&a), ["ONE!\ntwo\nTHREE\n"]);
        settle(&mut b, &mut server);

        // The same line on both: A's newest text is the one kept as a copy.
        a.update(&id, text("ONE!\ntwo\nTHREE, says a\n"), 5).unwrap();
        a.begin_sync().unwrap();
        a.abort_sync();
        a.update(&id, text("ONE!\ntwo\nTHREE, says a!\n"), 6).unwrap();
        b.update(&id, text("ONE!\ntwo\nTHREE, says b\n"), 7).unwrap();
        sync(&mut b, &mut server);
        let outcome = settle(&mut a, &mut server);
        assert_eq!(outcome.conflicts.len(), 1);
        assert_eq!(text_of(&a, &id), "ONE!\ntwo\nTHREE, says b\n");
        assert_eq!(text_of(&a, &outcome.conflicts[0].copy_id), "ONE!\ntwo\nTHREE, says a!\n");
        settle(&mut b, &mut server);
        assert_eq!(all_texts(&a), all_texts(&b));
    }

    #[test]
    fn a_deletion_after_a_lost_answer_still_deletes() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("v1"), 1).unwrap();
        sync(&mut a, &mut server);
        a.update(&id, text("v2"), 2).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        a.delete(&id, 3).unwrap();
        settle(&mut a, &mut server);
        assert!(a.list().is_empty());
        assert_eq!(a.unsent(), 0);
        assert!(server.items[&id].deleted, "the deletion reached the server");
        settle(&mut b, &mut server);
        assert!(b.list().is_empty());

        // And a deletion whose own answer was lost.
        let id = a.create("note", text("again"), 4).unwrap();
        sync(&mut a, &mut server);
        a.delete(&id, 5).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        settle(&mut a, &mut server);
        assert_eq!((a.list().len(), a.unsent()), (0, 0));
    }

    #[test]
    fn a_new_item_deleted_after_a_lost_answer_does_not_come_back() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        // The server took the new note, but its answer never arrived.
        let id = a.create("note", text("typed by mistake"), 1).unwrap();
        sync_losing_the_answer(&mut a, &mut server);
        assert!(server.items.contains_key(&id));
        a.delete(&id, 2).unwrap();
        assert!(a.list().is_empty());
        settle(&mut a, &mut server);
        assert!(a.list().is_empty(), "the deleted note is not handed back by the server");
        assert_eq!(a.unsent(), 0);
        assert!(server.items[&id].deleted, "the deletion reached the server");
        settle(&mut b, &mut server);
        assert!(b.list().is_empty());

        // The same when the server never got the note at all.
        let id = a.create("note", text("never arrived"), 3).unwrap();
        a.begin_sync().unwrap();
        a.abort_sync();
        a.delete(&id, 4).unwrap();
        settle(&mut a, &mut server);
        assert_eq!((a.list().len(), a.unsent()), (0, 0));
        settle(&mut b, &mut server);
        assert!(b.list().is_empty());
    }

    #[test]
    fn one_damaged_record_does_not_take_the_others_with_it() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        a.create("note", text("one"), 1).unwrap();
        a.create("note", text("two"), 2).unwrap();
        sync(&mut a, &mut server);
        let mut records: Vec<(String, String)> =
            a.drain_persist().unwrap().into_iter().filter_map(|op| Some((op.key, op.value?))).collect();
        let damaged = records.iter().position(|(key, _)| key.starts_with(ITEM_PREFIX)).unwrap();
        records[damaged].1 = "AAAA".into();
        let load = |key| Replica::load(key, records.iter().map(|(k, v)| (k.as_str(), v.as_str())));

        let mut restarted = load(KEY).unwrap();
        assert_eq!((restarted.skipped(), restarted.list().len()), (1, 1));
        // The server still has the other one, and it comes back.
        settle(&mut restarted, &mut server);
        assert_eq!(all_texts(&restarted), ["one", "two"]);
        assert_eq!(restarted.unsent(), 0);
        // With the wrong key nothing can be read, and that is an error.
        assert!(load([9; 32]).is_err());
    }

    #[test]
    fn the_bin_merges() {
        let fields = |v: serde_json::Value| v.as_object().unwrap().clone();
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.create("note", text("x"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // Binned on both devices: one note in the bin, no copy.
        a.update(&id, fields(json!({ "text": "x", "trashed": 10 })), 10).unwrap();
        b.update(&id, fields(json!({ "text": "x", "trashed": 12 })), 12).unwrap();
        settle(&mut a, &mut server);
        assert!(settle(&mut b, &mut server).conflicts.is_empty());
        settle(&mut a, &mut server);
        assert_eq!((a.list().len(), b.list().len()), (1, 1));
        assert_eq!(a.get(&id).unwrap().content.fields["trashed"], json!(12));

        // Binned here, edited there: the edit wins, and it is out of the bin.
        let id = a.create("note", text("one\ntwo\n"), 20).unwrap();
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        a.update(&id, fields(json!({ "text": "one\ntwo\n", "trashed": 21 })), 21).unwrap();
        b.update(&id, text("one\ntwo\nthree\n"), 22).unwrap();
        settle(&mut a, &mut server);
        settle(&mut b, &mut server);
        settle(&mut a, &mut server);
        for replica in [&a, &b] {
            let fields = replica.get(&id).unwrap().content.fields;
            assert_eq!((fields["text"].as_str(), fields.get("trashed")), (Some("one\ntwo\nthree\n"), None));
        }
    }

    #[test]
    fn an_edit_behind_something_unreadable_waits_instead_of_going_round() {
        let (mut server, mut a) = (MemoryServer::default(), Replica::new(KEY));
        let id = a.create("note", text("mine"), 1).unwrap();
        sync(&mut a, &mut server);
        // Somebody puts something this device cannot read in the note's place.
        plant(&mut server, &id, false, "AAAA");
        a.update(&id, text("mine, edited"), 2).unwrap();
        let outcome = sync(&mut a, &mut server);
        assert_eq!(outcome.unreadable, vec![id.clone()]);
        assert!(!outcome.more, "nothing to gain from asking again at once");
        // The edit is not gone, and other changes still go out.
        assert_eq!((text_of(&a, &id), a.unsent()), ("mine, edited".to_string(), 1));
        a.create("note", text("another"), 3).unwrap();
        assert_eq!(sync(&mut a, &mut server).pushed, 1);
    }
}
