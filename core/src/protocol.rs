//! What clients and the server say to each other (JSON over HTTPS).

use crate::crypto::KdfParams;
use serde::{Deserialize, Serialize};

fn zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub kdf: KdfParams,
    pub auth_key: String,
    pub wrapped_master_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub auth_key: String,
    /// The code from the authenticator app, where two-step sign-in is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<String>,
    /// What to call the device that signs in, such as "Firefox on macOS" or
    /// "iPhone"; shown in the account's list of sign-ins.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
}

/// A new password: new keys derived from it, and the same master key wrapped
/// again. `auth_key` proves the current password.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordRequest {
    pub auth_key: String,
    pub kdf: KdfParams,
    pub new_auth_key: String,
    pub wrapped_master_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    pub token: String,
    pub wrapped_master_key: String,
}

/// One sign-in of the account, as its list of them shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionEntry {
    /// Names the sign-in when it is to be ended. Not the session's token.
    pub id: String,
    /// What the device called itself; empty when it never said.
    pub device: String,
    /// Milliseconds since 1970, by the server's clock.
    pub created_at: i64,
    /// When it last asked for anything, to within a few minutes; 0 when the
    /// server has not seen it since it began to keep track.
    pub last_used_at: i64,
    /// The one that asked for the list.
    pub current: bool,
}

/// One item as the server holds it: an id, a revision number and a blob it
/// cannot read. `rev` is the account-wide sequence number of the change that
/// produced this version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerItem {
    pub id: String,
    pub rev: u64,
    pub deleted: bool,
    pub blob: String,
}

/// A change a client wants to make. The server applies it only if the item is
/// still at `base_rev` (0 for an item it has never seen); otherwise somebody
/// else changed it first and the change comes back as a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub base_rev: u64,
    pub deleted: bool,
    pub blob: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncRequest {
    /// The cursor from the previous response; 0 the first time.
    pub since: u64,
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub id: String,
    pub rev: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncResponse {
    /// Changes that were applied, with their new revision.
    pub accepted: Vec<Accepted>,
    /// Changes that were refused, with the server's current version.
    pub conflicts: Vec<ServerItem>,
    /// Everything that changed since `since`, other than `accepted`.
    pub items: Vec<ServerItem>,
    /// Pass this as `since` next time.
    pub cursor: u64,
    /// Names the database the answer comes from. A copy made with
    /// `mysync backup` gets a name of its own, so when a backup is put back,
    /// devices see another name and send again everything they have.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub epoch: String,
    /// This answer reached its item or byte budget. Ask again for newer items
    /// after `cursor`; unsent changes are retried by the client too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision {
    pub rev: u64,
    pub deleted: bool,
    pub blob: String,
    /// Milliseconds since 1970, by the server's clock.
    pub created_at: i64,
}

/// One bounded part of an item's revisions, newest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RevisionPage {
    pub revisions: Vec<Revision>,
    /// Pass this as `before` to ask for the next, older page.
    #[serde(default, skip_serializing_if = "zero")]
    pub before: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}
