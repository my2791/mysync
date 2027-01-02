//! Only the authenticated account and the digest of the ciphertext enter a path.
//! A chunk goes only when a device asks for it, for a file it deleted for good
//! (`remove`), and not while a backup may still have to copy it. Backup
//! snapshots keep theirs.
use super::*;
use axum::body::Bytes;
use mysync_core::files::{digest, CHUNK};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::{fs, path::PathBuf};

pub(super) const LIMIT: usize = CHUNK + 41;
/// The most chunks one request may ask to have removed, and the room its
/// list of them takes.
pub(super) const REMOVED_AT_ONCE: usize = 1000;
pub(super) const REMOVAL_LIMIT: usize = 128 * 1024;
// Each queued upload already holds up to 4 MiB of ciphertext. Bound both
// queue memory and wait time while retaining four active storage operations.
static WAITERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// An account's chunk, as `(account, digest)`.
type Chunk = (i64, String);

/// A chunk that is written and one that is removed must not be the same
/// chunk half done, noted as stored and gone from where it is kept. So a
/// chunk is not taken from where it is kept while an upload brings it
/// (`arriving`), and not brought while it is being taken (`leaving`).
/// Nothing else waits for anything: every other chunk, of this account and
/// of all others, comes and goes meanwhile, however long a removal takes.
/// (A chunk leaves the account's list in the database first, in
/// `Store::queue_removals`: from then on no download asks for it.)
static BUSY: Mutex<Busy> = Mutex::new(Busy { arriving: BTreeMap::new(), leaving: BTreeSet::new() });

struct Busy {
    /// How many uploads of the chunk are under way.
    arriving: BTreeMap<Chunk, usize>,
    leaving: BTreeSet<Chunk>,
}

fn busy() -> std::sync::MutexGuard<'static, Busy> {
    BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// An upload under way, from before it looks whether the chunk is known
/// until it is noted as stored or has failed.
struct Arriving(Chunk);

impl Arriving {
    /// `None` while the chunk is being removed: the upload has to come again.
    fn begin(user: i64, digest: &str) -> Option<Self> {
        let chunk = (user, digest.to_owned());
        let mut busy = busy();
        if busy.leaving.contains(&chunk) {
            return None;
        }
        *busy.arriving.entry(chunk.clone()).or_default() += 1;
        Some(Self(chunk))
    }
}

impl Drop for Arriving {
    fn drop(&mut self) {
        let mut busy = busy();
        if let Some(uploads) = busy.arriving.get_mut(&self.0) {
            *uploads -= 1;
            if *uploads == 0 {
                busy.arriving.remove(&self.0);
            }
        }
    }
}

/// Chunks this removal has to itself until it is done with them.
struct Leaving(Vec<Chunk>);

impl Leaving {
    /// Takes those of the chunks that no upload is bringing and no other
    /// removal has taken; the rest are for a later try.
    fn begin(user: i64, digests: &[String]) -> Self {
        let mut busy = busy();
        let mut taken = Vec::new();
        for digest in digests {
            let chunk = (user, digest.clone());
            if !busy.arriving.contains_key(&chunk) && busy.leaving.insert(chunk.clone()) {
                taken.push(chunk);
            }
        }
        Self(taken)
    }

    /// Takes all of the chunks, or none of them where an upload is
    /// bringing one or another removal has one: then it is for the device
    /// to ask again.
    fn all(user: i64, digests: &[String]) -> Option<Self> {
        let chunks: BTreeSet<Chunk> = digests.iter().map(|digest| (user, digest.clone())).collect();
        let mut busy = busy();
        if chunks.iter().any(|chunk| busy.arriving.contains_key(chunk) || busy.leaving.contains(chunk)) {
            return None;
        }
        busy.leaving.extend(chunks.iter().cloned());
        Some(Self(chunks.into_iter().collect()))
    }

    fn digests(&self) -> Vec<String> {
        self.0.iter().map(|(_, digest)| digest.clone()).collect()
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        let mut busy = busy();
        for chunk in &self.0 {
            busy.leaving.remove(chunk);
        }
    }
}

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
        // Never an rclone with an empty list of names: what it would take
        // that for is not to be found out on an account's folder.
        if digests.is_empty() {
            return Vec::new();
        }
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
            let taken = Leaving::begin(owner, &digests);
            // Looked up again now that no upload can bring one of them: an
            // upload that ended a moment ago made its chunk the account's
            // again, and that one stays.
            let going = store.still_due(owner, &taken.digests())?;
            let gone = backend.remove(owner, &going);
            store.confirm_removals(owner, &gone)?;
            drop(taken);
            skipped.extend(digests.into_iter().filter(|digest| !gone.contains(digest)).map(|digest| (owner, digest)));
        }
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Removal {
    digests: Vec<String>,
    /// The device's sync cursor, and the database it is from.
    seen: u64,
    #[serde(default)]
    epoch: String,
    /// An item the chunks were for, which the server is to give up with
    /// them: see `store::GIVEN_UP_HOLD`.
    #[serde(default)]
    gives_up: Option<String>,
}

/// Removes chunks of a file that was deleted for good: `id` is the file's
/// item, `digests` its chunks, as only a device can tell. Refused (409)
/// while the item is live here: an edit made on another device brought it
/// back, and it keeps its data. Refused (409) too when the account has
/// changed since the device synced (`seen`): what it names may be used by
/// a file that is back, so it has to sync and look again. The chunks are
/// off the account's list at once and for good; they are removed from
/// where they are kept, and stop counting toward a limit, as soon as that
/// works and no backup needs them.
///
/// Not while an upload is bringing one of them (503: ask again). Such a
/// chunk is not on the account's list yet, so there would be nothing to
/// take off it, and it would be on it a moment later, for good: the device
/// forgets what it was told is gone. A device asks this of chunks whose
/// upload it has given up, and the upload may have reached the server all
/// the same, as when the app was started again while a chunk was on its way.
///
/// An upload that has not reached the server yet, held up on its way, is
/// not seen here at all, and neither is a sync that is to make the item.
/// So what is named is put down as given up: the chunks, and the item
/// the device says they were for (`gives_up`), where the server has never
/// had it. An upload of such a chunk that arrives later is not taken
/// (410), and such an item is not made. See `store::GIVEN_UP_HOLD`. Where
/// an account has given up more than is remembered, the removal waits
/// (503).
pub(super) async fn remove(
    State(app): State<App>,
    SignedIn(user): SignedIn,
    Path(id): Path<String>,
    Json(removal): Json<Removal>,
) -> ApiResult {
    let Removal { digests, seen, epoch, gives_up } = removal;
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if digests.len() > REMOVED_AT_ONCE || digests.iter().any(|d| d.len() != 64 || !d.bytes().all(hex)) {
        return Err(StoreError::Invalid("invalid digests"));
    }
    // As a sync has it for the items it takes.
    if gives_up.as_ref().is_some_and(|id| id.is_empty() || id.len() > 64 || !id.is_ascii()) {
        return Err(StoreError::Invalid("bad item id"));
    }
    configured()?;
    tokio::task::spawn_blocking(move || {
        // The chunks are this request's alone while it looks at the
        // account's list: no upload of one begins meanwhile.
        let Some(held) = Leaving::all(user, &digests) else {
            return Ok(StatusCode::SERVICE_UNAVAILABLE.into_response());
        };
        let kept = match app.store.queue_removals(user, &id, gives_up.as_deref(), &digests, seen, &epoch)? {
            store::Queued::Done => None,
            store::Queued::Live => Some("this file is not deleted; its data is kept"),
            store::Queued::Behind => Some("the account has changed since this device synced; sync and ask again"),
            // Nothing was removed. The device keeps its list and asks again.
            store::Queued::Later => return Ok(StatusCode::SERVICE_UNAVAILABLE.into_response()),
        };
        drop(held);
        if let Some(error) = kept {
            return Ok((StatusCode::CONFLICT, Json(json!({ "error": error }))).into_response());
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

// iOS background sessions persist requests and follow redirects. Give the
// system one write of exactly this ciphertext, never the account credential.
// Restarting the server invalidates outstanding tickets. Clients can retry.
pub(super) struct Ticket {
    issued: Instant,
    session: [u8; 32],
    hash: String,
}

pub(super) async fn ticket(
    State(app): State<App>,
    _: SignedIn,
    Path(hash): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StoreError::Invalid("invalid digest"));
    }
    let session = Store::session_digest(token(&headers)?)?;
    let key = mysync_core::crypto::new_id().map_err(failed)?;
    let mut uploads = app.uploads.lock().unwrap_or_else(|e| e.into_inner());
    uploads.retain(|_, t| t.issued.elapsed() < TICKET_LIFETIME);
    if uploads.len() >= 4096 || uploads.values().filter(|t| t.session == session).count() >= 8 {
        return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
    }
    uploads.insert(key.clone(), Ticket { issued: Instant::now(), session, hash });
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(json!({"ticket": key}))).into_response())
}

const TICKET_LIFETIME: Duration = Duration::from_secs(15 * 60);

pub(super) struct BackgroundChunk(i64, String);

impl FromRequestParts<App> for BackgroundChunk {
    type Rejection = StoreError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, StoreError> {
        let key = token(&parts.headers)?;
        let ticket = app
            .uploads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key)
            .filter(|t| t.issued.elapsed() < TICKET_LIFETIME)
            .ok_or(StoreError::Unauthorized)?;
        let user = app.store.authenticate_digest(ticket.session)?;
        Ok(Self(user, ticket.hash))
    }
}

pub(super) async fn background_upload(
    app: State<App>,
    BackgroundChunk(user, hash): BackgroundChunk,
    bytes: Bytes,
) -> ApiResult {
    upload(app, SignedIn(user), Path(hash), bytes).await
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
    let busy = || Ok(StatusCode::SERVICE_UNAVAILABLE.into_response());
    // Register an arriving chunk before queuing so removal cannot race
    // the wait. A chunk already being removed still returns 503 immediately.
    let arriving = match &upload {
        Some(_) => match Arriving::begin(user, &hash) {
            Some(arriving) => Some(arriving),
            None => return busy(),
        },
        None => None,
    };
    let Ok(waiter) = WAITERS.try_acquire() else { return busy() };
    // Tokio hands out permits in request order, so an importer cannot
    // repeatedly take the next free slot ahead of a waiting picture.
    let Ok(Ok(permit)) = tokio::time::timeout(Duration::from_secs(10), SLOTS.acquire()).await else {
        return busy();
    };
    drop(waiter);
    tokio::task::spawn_blocking(move || {
        let (_permit, _arriving) = (permit, arriving);
        let path = format!("{user}/{hash}");
        // A chunk a device has asked to have removed: this is the upload it
        // gave up, arriving late. Nobody waits for the answer, and nothing
        // on any device names the chunk any more. No removal of it runs
        // meanwhile: it is `_arriving`, which a removal waits for.
        if upload.is_some() && app.store.given_up(user, &hash)? {
            return Ok(StatusCode::GONE.into_response());
        }
        let known = app.store.has_object(user, &hash)?;
        let start = Instant::now();
        // The room for a new chunk is taken before it is written anywhere,
        // and given back if it does not get stored.
        let mut charged = 0;
        if let Some(bytes) = &upload {
            if !known {
                charged = app.store.charge_object(user, bytes.len())?;
                if let (Backend::Remote(remote), Ok(python)) = (&store, std::env::var("MYSYNC_S3_PYTHON")) {
                    let checksum = s3::upload(&python, remote, &path, bytes)
                        .map_err(failed)
                        .inspect_err(|_| app.store.refund(user, charged))?;
                    app.store.record_object(user, &hash, bytes.len(), charged)?;
                    if std::env::var_os("MYSYNC_UPLOAD_TIMING").is_some() {
                        eprintln!(
                            "upload: bytes={} s3_ms={} checksum={checksum}",
                            bytes.len(),
                            start.elapsed().as_millis()
                        );
                    }
                    return Ok(StatusCode::NO_CONTENT.into_response());
                }
                store.write(&path, bytes).map_err(failed).inspect_err(|_| app.store.refund(user, charged))?;
            }
        } else if !known {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
        let written = start.elapsed();
        let bytes = store
            .read(&path)
            .map_err(failed)
            .and_then(
                |bytes| if digest(&bytes) == hash { Ok(bytes) } else { Err(failed("object integrity check failed")) },
            )
            .inspect_err(|_| app.store.refund(user, charged))?;
        if upload.is_some() {
            if std::env::var_os("MYSYNC_UPLOAD_TIMING").is_some() {
                eprintln!(
                    "upload: bytes={} write_ms={} verify_ms={}",
                    bytes.len(),
                    written.as_millis(),
                    (start.elapsed() - written).as_millis()
                );
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use mysync_core::crypto::{self, KdfParams};
    use tower::ServiceExt;

    // An upload of a chunk is under way, in the hands of this server, when
    // the device asks for what that upload left to be removed: it gave the
    // upload up, as when the app is started again. Nothing is the
    // account's yet. An answer that all is gone would be forgotten there,
    // and the chunk, stored a moment later, would stay for good.
    #[tokio::test]
    async fn a_removal_is_asked_again_while_an_upload_brings_one_of_its_chunks() {
        let dir = std::env::temp_dir().join(format!("mysync-objects-arriving-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        std::env::remove_var("MYSYNC_OBJECTS_REMOTE");
        std::env::set_var("MYSYNC_OBJECTS", &dir);
        let store = Arc::new(Store::in_memory(store::Registration::Open).unwrap());
        let account = json!({
            "username": "ann",
            "kdf": KdfParams::with_salt(b"0123456789abcdef"),
            "auth_key": crypto::encode(&[1; 32]),
            "wrapped_master_key": "wrapped",
        });
        store.register(&serde_json::from_value(account).unwrap()).unwrap();
        let login = json!({ "username": "ann", "auth_key": crypto::encode(&[1; 32]) });
        let token = store.login(&serde_json::from_value(login).unwrap()).unwrap().token;
        let user = store.authenticate(&token).unwrap();
        let app = router(store.clone(), &[]);
        let call = |path: String, body: Vec<u8>| {
            let request = axum::http::Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body))
                .unwrap();
            let app = app.clone();
            async move {
                let response = app.oneshot(request).await.unwrap();
                let status = response.status();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                (status, serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default())
            }
        };
        let (sent, other) = (vec![7; 1000], vec![8; 1000]);
        let (hash, others) = (digest(&sent), digest(&other));
        let redeem = |key: String, bytes: Vec<u8>| {
            let app = app.clone();
            async move {
                let request = axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/background-upload")
                    .header("authorization", format!("Bearer {key}"))
                    .body(Body::from(bytes))
                    .unwrap();
                app.oneshot(request).await.unwrap().status()
            }
        };
        let issue = || call(format!("/v1/objects/{hash}/ticket"), vec![]);
        let key = issue().await.1["ticket"].as_str().unwrap().to_owned();
        assert!(store.authenticate(&key).is_err());
        assert_eq!(redeem(key.clone(), other.clone()).await, StatusCode::BAD_REQUEST);
        assert_eq!(redeem(key, sent.clone()).await, StatusCode::UNAUTHORIZED);
        let key = issue().await.1["ticket"].as_str().unwrap().to_owned();
        assert_eq!(redeem(key.clone(), sent.clone()).await, StatusCode::NO_CONTENT);
        assert_eq!(redeem(key, sent.clone()).await, StatusCode::UNAUTHORIZED);
        assert_eq!(call(format!("/v1/objects/{hash}"), sent.clone()).await.0, StatusCode::NO_CONTENT);
        // Simulate three importer slots and a picture in the fourth. A
        // second picture and an upload should wait, then share the freed slot.
        {
            let _import = SLOTS.acquire_many(3).await.unwrap();
            let picture = SLOTS.acquire().await.unwrap();
            let get = axum::http::Request::builder()
                .uri(format!("/v1/objects/{hash}"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            let download = app.clone().oneshot(get);
            let upload = call(format!("/v1/objects/{hash}"), sent.clone());
            tokio::pin!(download, upload);
            let delay = Duration::from_millis(20);
            assert!(tokio::time::timeout(delay, &mut download).await.is_err());
            assert!(tokio::time::timeout(delay, &mut upload).await.is_err());
            // Bound the backlog even when the storage backend stops responding.
            let rest = WAITERS.try_acquire_many(6).unwrap();
            assert_eq!(call(format!("/v1/objects/{hash}"), sent.clone()).await.0, StatusCode::SERVICE_UNAVAILABLE);
            drop(rest);
            drop(picture);
            assert_eq!(download.await.unwrap().status(), StatusCode::OK);
            assert_eq!(upload.await.0, StatusCode::NO_CONTENT);
        }

        let (_, seen) = call("/v1/sync".into(), br#"{"since":0,"changes":[]}"#.to_vec()).await;
        let removal =
            json!({ "digests": [&hash, &others], "seen": seen["cursor"], "epoch": seen["epoch"] }).to_string();
        let remove = || call("/v1/items/upload-1/objects/remove".into(), removal.clone().into_bytes());

        // The other chunk of the list is on its way in.
        let arriving = Arriving::begin(user, &others).unwrap();
        assert_eq!(remove().await.0, StatusCode::SERVICE_UNAVAILABLE);
        // Nothing was taken off the account's list meanwhile, and nothing
        // is held back for the next request.
        assert_eq!(store.has_object(user, &hash), Ok(true));
        assert!(Arriving::begin(user, &hash).is_some());
        drop(arriving);
        // It has arrived, or failed: asked again, both are gone.
        assert_eq!(call(format!("/v1/objects/{others}"), other).await.0, StatusCode::NO_CONTENT);
        assert_eq!(remove().await.0, StatusCode::NO_CONTENT);
        assert_eq!([store.has_object(user, &hash), store.has_object(user, &others)], [Ok(false), Ok(false)]);
        // An upload of one that arrives only now is the one that was given
        // up: it is not taken. Nor is one of a chunk that never came.
        let never = digest(&[9; 1000]);
        let unseen = json!({ "digests": [&never], "seen": seen["cursor"], "epoch": seen["epoch"] }).to_string();
        let asked = call("/v1/items/upload-2/objects/remove".into(), unseen.into_bytes()).await;
        assert_eq!(asked.0, StatusCode::NO_CONTENT);
        for (late, bytes) in [(&others, vec![8; 1000]), (&never, vec![9; 1000])] {
            assert_eq!(call(format!("/v1/objects/{late}"), bytes).await.0, StatusCode::GONE);
            assert_eq!(store.has_object(user, late), Ok(false));
            assert!(!dir.join(user.to_string()).join(late).exists());
        }
        // And while a removal has them, an upload of one comes again.
        let held = Leaving::all(user, &[hash.clone(), hash.clone()]).unwrap();
        assert!(Arriving::begin(user, &hash).is_none());
        assert!(Leaving::all(user, std::slice::from_ref(&hash)).is_none());
        drop(held);
        assert!(Arriving::begin(user, &hash).is_some());
        let key = issue().await.1["ticket"].as_str().unwrap().to_owned();
        store.logout(&token).unwrap();
        assert_eq!(redeem(key, sent).await, StatusCode::UNAUTHORIZED);
        let _ = fs::remove_dir_all(&dir);
    }
}
