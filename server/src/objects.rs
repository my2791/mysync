//! Only the authenticated account and the digest of the ciphertext enter a path.
//! A chunk goes only when a device asks for it, for a file it deleted for good
//! (`remove`), and not while a backup may still have to copy it. Backup
//! snapshots keep theirs.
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
/// noted as stored and gone from where it is kept. A chunk leaves the
/// account's list in the database first (`Store::queue_removals`), which
/// needs no gate; only taking it from where it is kept does.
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
    /// Removes an account's chunks, and says which are gone now. One that
    /// was not there is gone too: it went with an earlier try. The rest
    /// stay put down to be removed and are tried again later.
    fn remove(&self, user: i64, digests: &[String]) -> Vec<String> {
        match self {
            Self::Disk(root) => {
                let gone = |digest: &&String| match fs::remove_file(root.join(format!("{user}/{digest}"))) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        eprintln!("object storage: a chunk could not be removed: {e}");
                        false
                    }
                    _ => true,
                };
                digests.iter().filter(gone).cloned().collect()
            }
            Self::Remote(remote) => {
                // One rclone for all of them: it looks up each name it is
                // given and passes over those that are not there. When it
                // fails there is no telling which went, so none is counted.
                let run = || -> io::Result<bool> {
                    let mut cmd = rclone("delete", &format!("{remote}/{user}"));
                    let mut child = cmd.args(["--files-from", "-"]).stdin(Stdio::piped()).spawn()?;
                    let result = child.stdin.take().unwrap().write_all(digests.join("\n").as_bytes());
                    let status = child.wait()?;
                    result?;
                    Ok(status.success())
                };
                match run() {
                    Ok(true) => digests.to_vec(),
                    Ok(false) => {
                        eprintln!("object storage: chunks could not be removed (may the storage key delete?)");
                        Vec::new()
                    }
                    Err(e) => {
                        eprintln!("object storage: chunks could not be removed: {e}");
                        Vec::new()
                    }
                }
            }
        }
    }
}

/// Removes the chunks that are put down for it and can go now, of `user`
/// or of every account, and gives their room back as each is really gone.
/// What fails stays put down, counted, and is tried again: with the
/// account's next request, when the server starts, and every hour.
pub(super) fn finish_removals(store: &Store, user: Option<i64>) -> Result<(), StoreError> {
    let backend = configured()?;
    let _gate = GATE.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    // A chunk that will not go comes up again: stop at the first batch
    // that brings nothing, and go on past one that brings something.
    let mut skipped = std::collections::HashSet::new();
    loop {
        let due = store.due_removals(user, REMOVED_AT_ONCE + skipped.len())?;
        let mut batches: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
        for (owner, digest) in due {
            if !skipped.contains(&(owner, digest.clone())) {
                batches.entry(owner).or_default().push(digest);
            }
        }
        if batches.is_empty() {
            return Ok(());
        }
        for (owner, digests) in batches {
            let gone = backend.remove(owner, &digests);
            store.confirm_removals(owner, &gone)?;
            skipped.extend(digests.into_iter().filter(|digest| !gone.contains(digest)).map(|digest| (owner, digest)));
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
/// back, and it keeps its data. The chunks are off the account's list at
/// once and for good; they are removed from where they are kept, and stop
/// counting toward a limit, as soon as that works and no backup needs them.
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
    configured()?;
    tokio::task::spawn_blocking(move || {
        if !app.store.queue_removals(user, &id, &digests)? {
            let body = json!({ "error": "this file is not deleted; its data is kept" });
            return Ok((StatusCode::CONFLICT, Json(body)).into_response());
        }
        // The device has done its part. What cannot be removed now is the
        // server's to try again, and is no failure of this request.
        if let Err(error) = finish_removals(&app.store, Some(user)) {
            eprintln!("object storage: removal put off: {error:?}");
        }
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
