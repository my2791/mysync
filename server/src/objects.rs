//! Only the authenticated account and the digest of the ciphertext enter a path.
//! No delete operation: old revisions and backup snapshots may still use a chunk.
use super::*;
use crate::store::ObjectReservation;
use axum::body::Bytes;
use mysync_core::files::{digest, CHUNK};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::{fs, path::PathBuf};

pub(super) const LIMIT: usize = CHUNK + 41;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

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
    transfer(app, user, hash, Some(bytes)).await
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
        let path = format!("{user}/{hash}");
        let reservation =
            upload.as_ref().map(|bytes| app.store.reserve_object(user, &hash, bytes.len())).transpose()?;
        if upload.is_none() && !app.store.has_object(user, &hash)? {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
        let result: ApiResult = (|| {
            if let (Some(bytes), Some(ObjectReservation::New(_))) = (&upload, &reservation) {
                store.write(&path, bytes).map_err(failed)?;
            }
            let bytes = store.read(&path).map_err(failed)?;
            if digest(&bytes) != hash {
                return Err(failed("object integrity check failed"));
            }
            if let Some(ObjectReservation::New(token)) = &reservation {
                app.store.complete_object(user, &hash, bytes.len(), token)?;
            }
            if upload.is_some() {
                Ok(StatusCode::NO_CONTENT.into_response())
            } else {
                Ok((
                    [(header::CACHE_CONTROL, "private, no-store"), (header::CONTENT_TYPE, "application/octet-stream")],
                    bytes,
                )
                    .into_response())
            }
        })();
        if result.is_err() {
            if let Some(ObjectReservation::New(token)) = &reservation {
                let _ = app.store.cancel_object(user, &hash, token);
            }
        }
        result
    })
    .await
    .map_err(failed)?
}
