//! mysync core: the data model, the encryption and the sync logic.
//!
//! Everything a client must get exactly right lives here, once, and is used
//! unchanged by the browser (as WebAssembly), by native apps and by the
//! server's tests. The server itself only ever sees opaque encrypted blobs.

pub mod books;
pub mod client;
pub mod contacts;
pub mod crypto;
pub mod export;
pub mod files;
pub mod finance;
pub mod import;
pub mod merge;
pub mod notes;
pub mod passkeys;
pub mod protocol;
pub mod recipes;
pub mod replica;
pub mod repo_update;
pub mod reports;
pub mod repos;
pub mod ssh;
pub mod tables;
pub mod tasks;
pub mod vault;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub use replica::{Content, Replica, SyncOutcome};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("wrong password or damaged data")]
    Decrypt,
    #[error("invalid data: {0}")]
    Invalid(String),
    #[error("no such item: {0}")]
    NotFound(String),
    #[error("a sync is already in progress")]
    SyncInProgress,
    #[error("no sync in progress")]
    NoSyncInProgress,
    #[error("no secure random numbers available")]
    Random,
    /// Why a file cannot be imported, in words fit to show.
    #[error("{0}")]
    Import(String),
    /// Why something that was typed is not taken, in words fit to show.
    #[error("{0}")]
    Refused(String),
}

pub type Result<T> = std::result::Result<T, Error>;
