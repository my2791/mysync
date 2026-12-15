//! A file deleted for good: its chunks go from the server, and the room
//! they took comes back. One that an edit brought back keeps them.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use mysync_core::crypto::{self, KdfParams};
use mysync_core::files::digest;
use mysync_server::store::{Registration, StorageLimits, Store};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

/// What a row counts as beside its contents (`ROW_BYTES` in the store).
const ROW: u64 = 128;

/// Where the chunks are kept is the process's one setting: a test at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn objects(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mysync-removal-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("MYSYNC_OBJECTS", dir.join("objects"));
    dir
}

fn chunk(fill: u8) -> Vec<u8> {
    vec![fill; 1000]
}

fn object(hash: &str) -> String {
    format!("/v1/objects/{hash}")
}

fn removal(item: &str, digests: &[&String]) -> (String, Vec<u8>) {
    (format!("/v1/items/{item}/objects/remove"), json!({ "digests": digests }).to_string().into_bytes())
}

const LIMITS: StorageLimits = StorageLimits { account: Some(1 << 20), server: None };

fn account(store: &Store, name: &str) -> (i64, String) {
    let request = json!({
        "username": name,
        "kdf": KdfParams::with_salt(b"0123456789abcdef"),
        "auth_key": crypto::encode(&[1; 32]),
        "wrapped_master_key": "wrapped",
    });
    store.register(&serde_json::from_value(request).unwrap()).unwrap();
    let login = json!({ "username": name, "auth_key": crypto::encode(&[1; 32]) });
    let token = store.login(&serde_json::from_value(login).unwrap()).unwrap().token;
    (store.authenticate(&token).unwrap(), token)
}

async fn call(app: &axum::Router, method: &str, path: &str, token: &str, body: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_chunks_of_a_file_deleted_for_good_are_removed_and_their_room_comes_back() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("basics");
    let objects = dir.join("objects");
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap().with_storage_limits(LIMITS).unwrap());
    let (ann, token) = account(&store, "ann");
    let (bob, bobs) = account(&store, "bob");
    let app = mysync_server::router(store.clone(), &[]);

    let (first, second) = (digest(&chunk(1)), digest(&chunk(2)));
    for (hash, fill) in [(&first, 1), (&second, 2)] {
        assert_eq!(call(&app, "POST", &object(hash), &token, chunk(fill)).await.0, StatusCode::NO_CONTENT);
    }
    // Another account's chunk with the same bytes is its own.
    assert_eq!(call(&app, "POST", &object(&first), &bobs, chunk(1)).await.0, StatusCode::NO_CONTENT);
    let sync = |base: u64, deleted: bool| {
        let change = json!({ "id": "file", "base_rev": base, "deleted": deleted, "blob": crypto::encode(&[7; 50]) });
        json!({ "since": 0, "changes": [change] }).to_string().into_bytes()
    };
    assert_eq!(call(&app, "POST", "/v1/sync", &token, sync(0, false)).await.0, StatusCode::OK);
    let before = store.stored_bytes(ann).unwrap();

    // While the file is there, its data stays: an edit made elsewhere may
    // have brought it back after this device deleted it.
    let remove = removal;
    let (path, body) = remove("file", &[&first]);
    let (status, said) = call(&app, "POST", &path, &token, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(said["error"].as_str().unwrap().contains("not deleted"));
    assert_eq!(call(&app, "GET", &object(&first), &token, vec![]).await.0, StatusCode::OK);
    assert_eq!(store.stored_bytes(ann), Some(before));

    // Deleted, it goes: the chunk that was named, and no other.
    assert_eq!(call(&app, "POST", "/v1/sync", &token, sync(1, true)).await.0, StatusCode::OK);
    let deleted = store.stored_bytes(ann).unwrap();
    assert_eq!(call(&app, "POST", &path, &token, body.clone()).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &object(&first), &token, vec![]).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "GET", &object(&second), &token, vec![]).await.0, StatusCode::OK);
    assert_eq!(call(&app, "GET", &object(&first), &bobs, vec![]).await.0, StatusCode::OK);
    assert_eq!(std::fs::read_dir(objects.join(ann.to_string())).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(objects.join(bob.to_string())).unwrap().count(), 1);
    assert_eq!(store.stored_bytes(ann), Some(deleted - 1000 - ROW));
    // Asked again, as after an answer that got lost: nothing more to do.
    assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.stored_bytes(ann), Some(deleted - 1000 - ROW));
    // The same chunk can be stored again, and is counted again.
    assert_eq!(call(&app, "POST", &object(&first), &token, chunk(1)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.stored_bytes(ann), Some(deleted));

    // A file that never reached the server left its chunks all the same.
    let (path, body) = remove("never-synced", &[&second]);
    assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &object(&second), &token, vec![]).await.0, StatusCode::NOT_FOUND);

    // Only digests name a chunk, and only a signed-in device asks.
    let odd = "../../../../../../../../../../../../../../../../../../../../etc/passwd".to_string();
    assert_eq!(odd.len(), 70);
    for bad in [odd, first.to_uppercase(), "0".repeat(63)] {
        let (path, body) = remove("file", &[&bad]);
        assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::BAD_REQUEST);
    }
    let many: Vec<String> = (0..1001).map(|_| first.clone()).collect();
    let (path, body) = remove("file", &many.iter().collect::<Vec<_>>());
    assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::BAD_REQUEST);
    let (path, body) = remove("file", &[&first]);
    assert_eq!(call(&app, "POST", &path, "no-such-session", body).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "GET", &object(&first), &token, vec![]).await.0, StatusCode::OK);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_chunk_that_could_not_be_removed_stays_counted_and_is_tried_again() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("retry");
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap().with_storage_limits(LIMITS).unwrap());
    let (ann, token) = account(&store, "ann");
    let app = mysync_server::router(store.clone(), &[]);
    let (first, second) = (digest(&chunk(1)), digest(&chunk(2)));
    for (hash, fill) in [(&first, 1), (&second, 2)] {
        assert_eq!(call(&app, "POST", &object(hash), &token, chunk(fill)).await.0, StatusCode::NO_CONTENT);
    }
    let before = store.stored_bytes(ann).unwrap();

    // The storage lets go of one chunk and not of the other.
    let stuck = dir.join("objects").join(ann.to_string()).join(&second);
    std::fs::remove_file(&stuck).unwrap();
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("in-the-way"), b"").unwrap();
    let (path, body) = removal("file", &[&first, &second]);
    assert_eq!(call(&app, "POST", &path, &token, body.clone()).await.0, StatusCode::NO_CONTENT);
    // Neither is the account's any more, but only what is gone gave its room back.
    for hash in [&first, &second] {
        assert_eq!(call(&app, "GET", &object(hash), &token, vec![]).await.0, StatusCode::NOT_FOUND);
    }
    assert!(!dir.join("objects").join(ann.to_string()).join(&first).exists());
    assert_eq!(store.stored_bytes(ann), Some(before - 1000 - ROW));
    assert_eq!(store.waiting_removals(), Ok(1));
    // Asking again, by the device or by the server itself, changes nothing while it fails.
    assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::NO_CONTENT);
    mysync_server::finish_removals(&store);
    assert_eq!(store.stored_bytes(ann), Some(before - 1000 - ROW));
    assert_eq!(store.waiting_removals(), Ok(1));

    // Once the storage works, the server finishes without the device.
    std::fs::remove_dir_all(&stuck).unwrap();
    std::fs::write(&stuck, chunk(2)).unwrap();
    mysync_server::finish_removals(&store);
    assert!(!stuck.exists());
    assert_eq!(store.stored_bytes(ann), Some(before - 2 * (1000 + ROW)));
    assert_eq!(store.waiting_removals(), Ok(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_chunk_a_backup_lists_is_not_removed_while_the_backup_may_be_copying_it() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("backup");
    std::fs::create_dir_all(&dir).unwrap();
    let data = dir.join("data.sqlite");
    let open = || Store::open(&data, Registration::Open).unwrap().with_storage_limits(LIMITS).unwrap();
    let store = Arc::new(open());
    let (ann, token) = account(&store, "ann");
    let app = mysync_server::router(store.clone(), &[]);
    let (early, listed) = (digest(&chunk(1)), digest(&chunk(2)));
    for (hash, fill) in [(&early, 1), (&listed, 2)] {
        assert_eq!(call(&app, "POST", &object(hash), &token, chunk(fill)).await.0, StatusCode::NO_CONTENT);
    }
    let before = store.stored_bytes(ann).unwrap();
    let kept = |hash: &String| dir.join("objects").join(ann.to_string()).join(hash);

    // One chunk is deleted before the backup, but the storage holds on to it for now.
    std::fs::remove_file(kept(&early)).unwrap();
    std::fs::create_dir(kept(&early)).unwrap();
    std::fs::write(kept(&early).join("in-the-way"), b"").unwrap();
    let (path, body) = removal("old", &[&early]);
    assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.waiting_removals(), Ok(1));

    // The backup copies the database, and then goes to fetch the chunks it lists.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let snapshot = dir.join("snapshot.sqlite");
    store.backup(&snapshot).unwrap();
    let inventory = || -> Vec<String> {
        let copy = rusqlite::Connection::open(&snapshot).unwrap();
        let mut rows = copy.prepare("SELECT digest FROM file_objects ORDER BY digest").unwrap();
        let digests = rows.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        digests
    };
    assert_eq!(inventory(), [listed.as_str()]);
    // Meanwhile the file is deleted for good: it is gone for the account,
    // but the chunk stays where the backup will look for it, and counted.
    let (path, body) = removal("file", &[&listed]);
    assert_eq!(call(&app, "POST", &path, &token, body.clone()).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &object(&listed), &token, vec![]).await.0, StatusCode::NOT_FOUND);
    mysync_server::finish_removals(&store);
    assert_eq!(digest(&std::fs::read(kept(&listed)).unwrap()), listed, "the backup can still copy it");
    assert_eq!(store.stored_bytes(ann), Some(before));
    assert_eq!(store.waiting_removals(), Ok(2));
    // What the backup does not list goes as soon as the storage lets it.
    std::fs::remove_dir_all(kept(&early)).unwrap();
    mysync_server::finish_removals(&store);
    assert_eq!(store.stored_bytes(ann), Some(before - 1000 - ROW));
    assert_eq!(store.waiting_removals(), Ok(1));

    // A chunk that waits and is stored again is wanted again, and counted once.
    assert_eq!(call(&app, "POST", &object(&listed), &token, chunk(2)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.waiting_removals(), Ok(0));
    assert_eq!(store.stored_bytes(ann), Some(before - 1000 - ROW));
    assert_eq!(call(&app, "GET", &object(&listed), &token, vec![]).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", &path, &token, body).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.waiting_removals(), Ok(1));
    assert!(kept(&listed).exists());

    // A server that starts again still counts what waits, and removes it
    // once the backup has had its time.
    drop(app);
    drop(store);
    let store = open().with_snapshot_hold(std::time::Duration::ZERO);
    assert_eq!(store.stored_bytes(ann), Some(before - 1000 - ROW));
    mysync_server::finish_removals(&store);
    assert!(!kept(&listed).exists());
    assert_eq!(store.stored_bytes(ann), Some(before - 2 * (1000 + ROW)));
    assert_eq!(store.waiting_removals(), Ok(0));
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}
