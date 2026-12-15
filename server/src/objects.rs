//! Only the authenticated account and the digest of the ciphertext enter a path.
//! A chunk goes only when a device asks for it, for a file it deleted for good
//! (`remove`). Backup snapshots keep theirs.
use super::*;
use axum::body::Bytes;
use mysync_core::files::{digest, CHUNK};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::{fs, path::PathBuf};

pub(super) const LIMIT: usize = CHUNK + 41;
/// The most chunks one request may ask to have removed, and the room its
/// list of them takes.
pub(super) const REMOVED_AT_ONCE: usize = 1000;
pub(super) const REMOVAL_LIMIT: usize = 128 * 1024;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
/// Chunks are removed while none is on its way in or out: one that is
/// written and one that is removed must not be the same chunk half done,
/// noted as stored and gone from where it is kept.
static GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());

enum Backend {
    Disk(PathBuf),
    Remote(String),
}

fn configured() -> Result<Backend, StoreError> {
    match (std::env::var("MYSYNC_OBJECTS"), std::env::var("MYSYNC_OBJECTS_REMOTE")) {
        (Ok(path), Err(_)) if !path.is_empty() => Ok(Backend::Disk(path.into())),
        (Err(_), Ok(remote)) if remote.contains(':') && !remote.starts_with('-') => Ok(Backend::Remote(remote)),
        _ => Err(StoreError::Internal("configure exactly one file storage backend".into())),
    }
}

fn failed(e: impl std::fmt::Display) -> StoreError {
    StoreError::Internal(format!("object storage: {e}"))
}

fn rclone(operation: &str, path: &str) -> Command {
    let mut cmd = Command::new("rclone");
    cmd.args([operation, path, "--timeout", "60s", "--retries", "2"]);
    cmd
}

impl Backend {
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        match self {
            Self::Disk(root) => {
                fs::File::open(root.join(path))?.take(LIMIT as u64 + 1).read_to_end(&mut out)?;
            }
            Self::Remote(remote) => {
                let mut child = rclone("cat", &format!("{remote}/{path}")).stdout(Stdio::piped()).spawn()?;
                let result = child.stdout.take().unwrap().take(LIMIT as u64 + 1).read_to_end(&mut out);
                let status = child.wait()?;
                result?;
                if !status.success() {
                    return Err(io::Error::other("object read failed"));
                }
            }
        }
        Ok(out)
    }
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Disk(root) => {
                let dest = root.join(path);
                let parent = dest.parent().unwrap();
                fs::create_dir_all(parent)?;
                let temp = parent.join(mysync_core::crypto::new_id().map_err(io::Error::other)?);
                let mut file = fs::File::create_new(&temp)?;
                let result: io::Result<()> = (|| {
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    drop(file);
                    fs::rename(&temp, &dest)?;
                    #[cfg(unix)]
                    fs::File::open(parent)?.sync_all()?;
                    Ok(())
                })();
                if result.is_err() {
                    let _ = fs::remove_file(temp);
                }
                result?;
            }
            Self::Remote(remote) => {
                let mut child = rclone("rcat", &format!("{remote}/{path}")).stdin(Stdio::piped()).spawn()?;
                let result = child.stdin.take().unwrap().write_all(bytes);
                let status = child.wait()?;
                result?;
                if !status.success() {
                    return Err(io::Error::other("object write failed"));
                }
            }
        }
        Ok(())
    }
    /// Removes an account's chunks. One that is not there is no error: it
    /// went with an earlier request whose answer got lost.
    fn remove(&self, user: i64, digests: &[String]) -> io::Result<()> {
        match self {
            Self::Disk(root) => {
                let mut failure = None;
                for digest in digests {
                    match fs::remove_file(root.join(format!("{user}/{digest}"))) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => failure = Some(e),
                        _ => {}
                    }
                }
                failure.map_or(Ok(()), Err)
            }
            Self::Remote(remote) => {
                // One rclone for all of them: it looks up each name it is
                // given and passes over those that are not there.
                let mut cmd = rclone("delete", &format!("{remote}/{user}"));
                let mut child = cmd.args(["--files-from", "-"]).stdin(Stdio::piped()).spawn()?;
                let result = child.stdin.take().unwrap().write_all(digests.join("\n").as_bytes());
                let status = child.wait()?;
                result?;
                if !status.success() {
                    return Err(io::Error::other("object removal failed"));
                }
                Ok(())
            }
        }
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Removal {
    digests: Vec<String>,
}

/// Removes chunks of a file that was deleted for good: `id` is the file's
/// item, `digests` its chunks, as only a device can tell. Refused (409)
/// while the item is live here: an edit made on another device brought it
/// back, and it keeps its data. What an account stores gets smaller by it.
pub(super) async fn remove(
    State(app): State<App>,
    SignedIn(user): SignedIn,
    Path(id): Path<String>,
    Json(removal): Json<Removal>,
) -> ApiResult {
    let digests = removal.digests;
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if digests.len() > REMOVED_AT_ONCE || digests.iter().any(|d| d.len() != 64 || !d.bytes().all(hex)) {
        return Err(StoreError::Invalid("invalid digests"));
    }
    let store = configured()?;
    tokio::task::spawn_blocking(move || {
        let _gate = GATE.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        // The chunks are forgotten first and removed second: one that is
        // listed and not there would stop the backups, one that is there
        // and not listed only waits for the device to ask again.
        if !app.store.forget_objects(user, &id, &digests)? {
            let body = json!({ "error": "this file is not deleted; its data is kept" });
            return Ok((StatusCode::CONFLICT, Json(body)).into_response());
        }
        store.remove(user, &digests).map_err(failed)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
    .map_err(failed)?
}

pub(super) async fn upload(
    State(app): State<App>,
    SignedIn(user): SignedIn,
    Path(hash): Path<String>,
    bytes: Bytes,
) -> ApiResult {
    if bytes.len() <= 41 || digest(&bytes) != hash {
        return Err(StoreError::Invalid("invalid encrypted chunk"));
    }
    let result = transfer(app.clone(), user, hash, Some(bytes)).await;
    app.noting_full(user, result)
}

pub(super) async fn download(State(app): State<App>, SignedIn(user): SignedIn, Path(hash): Path<String>) -> ApiResult {
    transfer(app, user, hash, None).await
}

async fn transfer(app: App, user: i64, hash: String, upload: Option<Bytes>) -> ApiResult {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StoreError::Invalid("invalid digest"));
    }
    let store = configured()?;
    let Ok(permit) = SLOTS.try_acquire() else { return Ok(StatusCode::SERVICE_UNAVAILABLE.into_response()) };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _gate = GATE.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        let path = format!("{user}/{hash}");
        let known = app.store.has_object(user, &hash)?;
        // The room for a new chunk is taken before it is written anywhere,
        // and given back if it does not get stored.
        let mut charged = 0;
        if let Some(bytes) = &upload {
            if !known {
                charged = app.store.charge_object(user, bytes.len())?;
                store.write(&path, bytes).map_err(failed).inspect_err(|_| app.store.refund(user, charged))?;
            }
        } else if !known {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
        let bytes = store
            .read(&path)
            .map_err(failed)
            .and_then(
                |bytes| if digest(&bytes) == hash { Ok(bytes) } else { Err(failed("object integrity check failed")) },
            )
            .inspect_err(|_| app.store.refund(user, charged))?;
        if upload.is_some() {
            app.store.record_object(user, &hash, bytes.len(), charged)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        } else {
            Ok((
                [(header::CACHE_CONTROL, "private, no-store"), (header::CONTENT_TYPE, "application/octet-stream")],
                bytes,
            )
                .into_response())
        }
    })
    .await
    .map_err(failed)?
}
