//! A file deleted for good: its chunks go from the server, and the room
//! they took comes back. One that an edit brought back keeps them, and so
//! does one that shares them.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use mysync_core::client::{self, Request as Asked, Response as Answer, Session, SignIn};
use mysync_core::crypto::{self, KdfParams};
use mysync_core::files::{digest, Manifest};
use mysync_core::Replica;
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
    std::env::remove_var("MYSYNC_OBJECTS_REMOTE");
    std::env::set_var("MYSYNC_OBJECTS", dir.join("objects"));
    dir
}

fn chunk(fill: u8) -> Vec<u8> {
    vec![fill; 1000]
}

fn object(hash: &str) -> String {
    format!("/v1/objects/{hash}")
}

/// A request to remove chunks of `item`, from a device that has followed
/// the account up to `seen` (see `seen`).
fn removal(item: &str, digests: &[&String], seen: &Value) -> (String, Vec<u8>) {
    let body = json!({ "digests": digests, "seen": seen["cursor"], "epoch": seen["epoch"] });
    (format!("/v1/items/{item}/objects/remove"), body.to_string().into_bytes())
}

/// Where the account is now, as a device that has just synced knows it.
async fn seen(app: &axum::Router, token: &str) -> Value {
    let (status, answer) = call(app, "POST", "/v1/sync", token, br#"{"since":0,"changes":[]}"#.to_vec()).await;
    assert_eq!(status, StatusCode::OK);
    answer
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
    let earlier = seen(&app, &token).await;
    let (path, body) = removal("file", &[&first], &earlier);
    let (status, said) = call(&app, "POST", &path, &token, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(said["error"].as_str().unwrap().contains("not deleted"));
    assert_eq!(call(&app, "GET", &object(&first), &token, vec![]).await.0, StatusCode::OK);
    assert_eq!(store.stored_bytes(ann), Some(before));

    // Deleted, it still stays for a device that has not followed the
    // account that far, or that followed another database: what it takes
    // for this file's alone may be in use by a file it has not heard of.
    assert_eq!(call(&app, "POST", "/v1/sync", &token, sync(1, true)).await.0, StatusCode::OK);
    let deleted = store.stored_bytes(ann).unwrap();
    let now = seen(&app, &token).await;
    let elsewhere = json!({ "cursor": now["cursor"], "epoch": "another" });
    let ahead = json!({ "cursor": now["cursor"].as_u64().unwrap() + 1, "epoch": now["epoch"] });
    for behind in [&earlier, &elsewhere, &ahead] {
        let (path, body) = removal("file", &[&first], behind);
        let (status, said) = call(&app, "POST", &path, &token, body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(said["error"].as_str().unwrap().contains("sync and ask again"));
    }
    let unsaid = json!({ "digests": [&first] }).to_string().into_bytes();
    assert_eq!(call(&app, "POST", &path, &token, unsaid).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(call(&app, "GET", &object(&first), &token, vec![]).await.0, StatusCode::OK);
    assert_eq!(store.stored_bytes(ann), Some(deleted));

    // From a device that is up to date it goes: the chunk that was named,
    // and no other.
    let remove = |item, digests: &[&String]| removal(item, digests, &now);
    let (path, body) = remove("file", &[&first]);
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
    let (path, body) = removal("file", &[&first, &second], &seen(&app, &token).await);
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
    let now = seen(&app, &token).await;
    let (path, body) = removal("old", &[&early], &now);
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
    let (path, body) = removal("file", &[&listed], &now);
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

const SERVER: &str = "https://server.test";

/// What an app does with a request of the core's: carry it over, bring the answer back.
async fn send(app: &axum::Router, request: Asked) -> Answer {
    let mut http = Request::builder().method(request.method).uri(request.url.strip_prefix(SERVER).unwrap());
    if let Some(token) = &request.token {
        http = http.header("authorization", format!("Bearer {token}"));
    }
    if request.body.is_some() {
        http = http.header("content-type", "application/json");
    }
    let answer = app.clone().oneshot(http.body(Body::from(request.body.unwrap_or_default())).unwrap()).await.unwrap();
    let status = answer.status().as_u16();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    Answer { status, body: String::from_utf8(body.to_vec()).unwrap() }
}

/// A device of the account: signed in, with nothing on it yet.
async fn device(app: &axum::Router, username: &str, password: &str) -> (Session, Replica) {
    let mut steps = SignIn::new(SERVER, username, "Test device");
    let params = send(app, steps.params_request()).await;
    let login = send(app, steps.login_request(password, "", &params).unwrap()).await;
    let session = steps.session(&login).unwrap();
    let replica = Replica::new(crypto::decode_key(&session.master_key).unwrap());
    (session, replica)
}

/// Syncs as the apps do: again at once while there is more.
async fn sync(app: &axum::Router, session: &Session, replica: &mut Replica) {
    loop {
        let answer = send(app, session.sync_request(replica).unwrap()).await;
        if !session.finish_sync(replica, &answer).unwrap().more {
            return;
        }
    }
}

/// What the apps do after a sync that left nothing to fetch: have the
/// server remove the data of the files deleted for good. Says how the
/// server answered each request.
async fn remove_deleted(app: &axum::Router, session: &Session, replica: &mut Replica) -> Vec<u16> {
    let mut statuses = Vec::new();
    for id in replica.file_removals() {
        let history = send(app, session.history_request(&id)).await;
        let mut answers = Vec::new();
        for request in session.file_removal_requests(replica, &id, &history).unwrap() {
            let answer = send(app, request).await;
            statuses.push(answer.status);
            answers.push(answer);
            if !(200..300).contains(statuses.last().unwrap()) {
                break;
            }
        }
        assert!(session.finish_file_removal(replica, &id, &answers).unwrap());
    }
    statuses
}

// Two files share their one chunk, as a file and the copy kept of it after
// a conflict do. Both are deleted for good on one device, and the server
// has both deletions. Before that device asks for the data to be removed,
// another device brings one of the files back. The device that deleted
// them has not heard: by what it knows the chunk is nobody's. The server
// must not take its word for it.
#[tokio::test]
async fn a_file_restored_on_another_device_keeps_the_chunk_it_shares() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("shared");
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap());
    let app = mysync_server::router(store.clone(), &[]);
    send(&app, client::register_request(SERVER, "ann", "a long password").unwrap()).await.ok().unwrap();
    let (laptop, mut on_laptop) = device(&app, "ann", "a long password").await;
    let (phone, mut on_phone) = device(&app, "ann", "a long password").await;

    let mut manifest = Manifest::new(1000, String::new()).unwrap();
    let sealed = manifest.push(&chunk(1)).unwrap();
    let shared = manifest.chunks[0].clone();
    assert_eq!(call(&app, "POST", &object(&shared), &laptop.token, sealed).await.0, StatusCode::NO_CONTENT);
    let downloadable = || async { call(&app, "GET", &object(&shared), &laptop.token, vec![]).await.0 };
    let file = |name: &str, trashed: bool| {
        let mut fields = json!({ "name": name, "folder": false, "parent": "", "data": manifest });
        if trashed {
            fields["trashed"] = json!(1);
        }
        fields.as_object().unwrap().clone()
    };
    let one = on_laptop.save_file("", file("one", true), 1).unwrap();
    let two = on_laptop.save_file("", file("two", true), 1).unwrap();
    // The device asks about them in this order. The one it asks about
    // first leaves the shared chunk to the other, and is the one that
    // comes back.
    let (first, last) = if one < two { (one, two) } else { (two, one) };
    sync(&app, &laptop, &mut on_laptop).await;
    sync(&app, &phone, &mut on_phone).await;

    on_laptop.delete_binned_file(&first, 2).unwrap();
    on_laptop.delete_binned_file(&last, 2).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    assert_eq!(on_laptop.file_removals(), [first.as_str(), last.as_str()]);

    // The phone, which has not heard of the deletions, takes the first
    // file out of the bin, and it is an app from before such an edit lost
    // to a deletion for good: told of the deletion, it sends the edit
    // again, on top of it. The server cannot tell, and takes it.
    on_phone.save_file(&first, file("back", false), 3).unwrap();
    let mut request = phone.sync_request(&mut on_phone).unwrap();
    let told: Value = serde_json::from_str(&send(&app, request.clone()).await.body).unwrap();
    assert_eq!((told["accepted"].as_array().unwrap().len(), &told["conflicts"][0]["id"]), (0, &json!(first)));
    let mut again: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    again["changes"][0]["base_rev"] = told["conflicts"][0]["rev"].clone();
    request.body = Some(again.to_string());
    let taken: Value = serde_json::from_str(&send(&app, request).await.body).unwrap();
    assert_eq!(taken["accepted"][0]["id"], json!(first));
    on_phone.abort_sync();
    sync(&app, &phone, &mut on_phone).await;
    assert_eq!(on_phone.get(&first).unwrap().content.fields["name"], "back");
    assert_eq!(on_phone.unsent(), 0);
    assert!(on_phone.get(&last).is_none());

    // The laptop asks before it syncs again. The server keeps the chunk.
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [409]);
    assert_eq!(downloadable().await, StatusCode::OK);
    assert_eq!(store.waiting_removals(), Ok(0));
    // The next sync tells the laptop, and it no longer asks.
    sync(&app, &laptop, &mut on_laptop).await;
    assert_eq!(on_laptop.get(&first).unwrap().content.fields["name"], "back");
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [] as [u16; 0]);
    assert!(on_laptop.file_removals().is_empty());
    assert_eq!(downloadable().await, StatusCode::OK);

    // Once the file that came back is deleted for good too, by a device
    // that is up to date, the chunk goes.
    on_phone.save_file(&first, file("back", true), 4).unwrap();
    sync(&app, &phone, &mut on_phone).await;
    on_phone.delete_binned_file(&first, 5).unwrap();
    sync(&app, &phone, &mut on_phone).await;
    assert_eq!(remove_deleted(&app, &phone, &mut on_phone).await, [204]);
    assert_eq!(downloadable().await, StatusCode::NOT_FOUND);
    assert!(on_phone.file_removals().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

// A file is deleted for good on one device, the server has the deletion,
// and its data is removed. Another device, which has not heard, takes
// the file out of the bin. Were that edit to win, as an edit does over a
// deletion, the file would be back on every device with its data gone.
#[tokio::test]
async fn a_file_deleted_for_good_stays_deleted_when_another_device_restores_it_late() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("late-restore");
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap());
    let app = mysync_server::router(store.clone(), &[]);
    send(&app, client::register_request(SERVER, "ann", "a long password").unwrap()).await.ok().unwrap();
    let (laptop, mut on_laptop) = device(&app, "ann", "a long password").await;
    let (phone, mut on_phone) = device(&app, "ann", "a long password").await;

    let mut manifest = Manifest::new(1000, String::new()).unwrap();
    let sealed = manifest.push(&chunk(1)).unwrap();
    let hash = manifest.chunks[0].clone();
    assert_eq!(call(&app, "POST", &object(&hash), &laptop.token, sealed).await.0, StatusCode::NO_CONTENT);
    let downloadable = || async { call(&app, "GET", &object(&hash), &laptop.token, vec![]).await.0 };
    let file = |name: &str, trashed: bool| {
        let mut fields = json!({ "name": name, "folder": false, "parent": "", "data": manifest });
        if trashed {
            fields["trashed"] = json!(1);
        }
        fields.as_object().unwrap().clone()
    };
    let id = on_laptop.save_file("", file("one", true), 1).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    sync(&app, &phone, &mut on_phone).await;
    assert!(on_phone.get(&id).is_some());

    on_laptop.delete_binned_file(&id, 2).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [204]);
    assert_eq!(downloadable().await, StatusCode::NOT_FOUND);

    // The phone has not synced since. It takes the file out of the bin.
    on_phone.save_file(&id, file("back", false), 3).unwrap();
    sync(&app, &phone, &mut on_phone).await;
    // The file is gone there too, and nothing waits to be sent or removed.
    assert!(on_phone.get(&id).is_none() && on_phone.files().is_empty());
    assert_eq!(on_phone.unsent(), 0);
    assert_eq!(remove_deleted(&app, &phone, &mut on_phone).await, [] as [u16; 0]);
    // No device has a file whose data is gone.
    sync(&app, &laptop, &mut on_laptop).await;
    assert!(on_laptop.get(&id).is_none() && on_laptop.files().is_empty());

    // The same for a file the phone made, where the answer to the sync
    // that took it to the server never came. The server confirmed nothing
    // of it to the phone, whatever the phone has done to it since.
    let mut manifest = Manifest::new(1000, String::new()).unwrap();
    let sealed = manifest.push(&chunk(2)).unwrap();
    let hash = manifest.chunks[0].clone();
    assert_eq!(call(&app, "POST", &object(&hash), &phone.token, sealed).await.0, StatusCode::NO_CONTENT);
    let file = |name: &str, trashed: bool| {
        let mut fields = json!({ "name": name, "folder": false, "parent": "", "data": manifest });
        if trashed {
            fields["trashed"] = json!(1);
        }
        fields.as_object().unwrap().clone()
    };
    let id = on_phone.save_file("", file("made", false), 4).unwrap();
    let request = phone.sync_request(&mut on_phone).unwrap();
    let taken: Value = serde_json::from_str(&send(&app, request).await.body).unwrap();
    assert_eq!(taken["accepted"][0]["id"], json!(id));
    on_phone.abort_sync();
    sync(&app, &laptop, &mut on_laptop).await;
    on_laptop.save_file(&id, file("made", true), 5).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    on_laptop.delete_binned_file(&id, 6).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [204]);
    assert_eq!(call(&app, "GET", &object(&hash), &laptop.token, vec![]).await.0, StatusCode::NOT_FOUND);
    on_phone.save_file(&id, file("one", false), 7).unwrap();
    on_phone.save_file(&id, file("two", false), 8).unwrap();
    sync(&app, &phone, &mut on_phone).await;
    assert!(on_phone.get(&id).is_none() && on_phone.files().is_empty());
    assert_eq!(on_phone.unsent(), 0);
    // What the phone had of it is the phone's to have removed: the server
    // has none of it left, and the phone's list is done with.
    assert_eq!(remove_deleted(&app, &phone, &mut on_phone).await, [204]);
    assert_eq!(remove_deleted(&app, &phone, &mut on_phone).await, [] as [u16; 0]);
    sync(&app, &laptop, &mut on_laptop).await;
    assert!(on_laptop.files().is_empty());
    let (third, mut on_third) = device(&app, "ann", "a long password").await;
    sync(&app, &third, &mut on_third).await;
    assert!(on_third.files().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

// Two files share a chunk again, and one is deleted for good. While the
// device fetches that file's history, the other file's content is replaced
// on the device, and the replacement has not synced. By what the device
// shows, the shared chunk is nobody's now. On the server it is still the
// current version of the other file, the one every other device reads.
#[tokio::test]
async fn a_file_replaced_on_the_device_keeps_its_chunk_until_the_replacement_has_synced() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("replaced");
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap());
    let app = mysync_server::router(store.clone(), &[]);
    send(&app, client::register_request(SERVER, "ann", "a long password").unwrap()).await.ok().unwrap();
    let (laptop, mut on_laptop) = device(&app, "ann", "a long password").await;
    let (phone, mut on_phone) = device(&app, "ann", "a long password").await;

    let content = |fill: u8| {
        let mut manifest = Manifest::new(1000, String::new()).unwrap();
        let sealed = manifest.push(&chunk(fill)).unwrap();
        (manifest.chunks[0].clone(), manifest, sealed)
    };
    let file = |name: &str, data: &Manifest, trashed: bool| {
        let mut fields = json!({ "name": name, "folder": false, "parent": "", "data": data });
        if trashed {
            fields["trashed"] = json!(1);
        }
        fields.as_object().unwrap().clone()
    };
    let stored = |hash: &String| {
        let (app, path, token) = (app.clone(), object(hash), phone.token.clone());
        async move { call(&app, "GET", &path, &token, vec![]).await.0 }
    };
    let (shared, old, sealed) = content(1);
    assert_eq!(call(&app, "POST", &object(&shared), &laptop.token, sealed).await.0, StatusCode::NO_CONTENT);
    let gone = on_laptop.save_file("", file("gone", &old, true), 1).unwrap();
    let kept = on_laptop.save_file("", file("kept", &old, false), 1).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    on_laptop.delete_binned_file(&gone, 2).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    sync(&app, &phone, &mut on_phone).await;
    assert_eq!(on_laptop.file_removals(), [gone.as_str()]);

    // The cleanup has begun: the deleted file's history is on its way.
    // Meanwhile the other file gets new content, on this device only.
    let history = send(&app, laptop.history_request(&gone)).await;
    let (new_chunk, new, sealed) = content(2);
    assert_eq!(call(&app, "POST", &object(&new_chunk), &laptop.token, sealed).await.0, StatusCode::NO_CONTENT);
    on_laptop.save_file(&kept, file("kept", &new, false), 3).unwrap();
    // With the history in hand, nothing is asked of the server, and the
    // file stays put down to be asked about later.
    let requests = laptop.file_removal_requests(&mut on_laptop, &gone, &history).unwrap();
    assert!(requests.is_empty(), "the device asked to remove a chunk of a version the server still has");
    assert_eq!(laptop.finish_file_removal(&mut on_laptop, &gone, &[]), Ok(true));
    assert!(on_laptop.file_removals().is_empty());
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [] as [u16; 0]);
    // The phone reads the file as the server has it.
    let on_server = on_phone.get(&kept).unwrap().content.fields["data"]["chunks"][0].clone();
    assert_eq!(on_server, shared.as_str());
    assert_eq!(stored(&shared).await, StatusCode::OK);

    // Once the replacement has synced, the old chunk is no file's current
    // version, and the cleanup takes it.
    sync(&app, &laptop, &mut on_laptop).await;
    assert_eq!(on_laptop.file_removals(), [gone.as_str()]);
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [204]);
    assert!(on_laptop.file_removals().is_empty());
    assert_eq!(stored(&shared).await, StatusCode::NOT_FOUND);
    sync(&app, &phone, &mut on_phone).await;
    let on_server = on_phone.get(&kept).unwrap().content.fields["data"]["chunks"][0].clone();
    assert_eq!(on_server, new_chunk.as_str());
    assert_eq!(stored(&new_chunk).await, StatusCode::OK);
    std::fs::remove_dir_all(&dir).unwrap();
}

// An upload stopped on a device and left a chunk, and that chunk is what
// leaves the account no room for the change that waits there. Another
// device has synced meanwhile. The sync that would tell the first one so
// is refused for what it carries (507), and the server removes nothing for
// a device that has not seen all of the account (409): asked again, both
// answer the same, for good. The device fetches without sending, and then
// the chunk goes and the change is taken, with the limit as it was.
#[tokio::test]
async fn a_device_that_is_behind_fetches_before_it_makes_room_for_what_waits() {
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("behind");
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap().with_storage_limits(LIMITS).unwrap());
    let app = mysync_server::router(store.clone(), &[]);
    send(&app, client::register_request(SERVER, "ann", "a long password").unwrap()).await.ok().unwrap();
    let (laptop, mut on_laptop) = device(&app, "ann", "a long password").await;
    let (phone, mut on_phone) = device(&app, "ann", "a long password").await;
    let ann = store.authenticate(&laptop.token).unwrap();
    let note = |text: String| json!({ "text": text }).as_object().unwrap().clone();
    sync(&app, &laptop, &mut on_laptop).await;
    sync(&app, &phone, &mut on_phone).await;

    // The phone goes on: the account is past what the laptop has seen.
    let elsewhere = on_phone.create("note", note("written on the phone".into()), 1).unwrap();
    sync(&app, &phone, &mut on_phone).await;

    // On the laptop an upload sends a chunk, more than half of what the
    // account may hold, and stops before there is a file to name it.
    let upload = on_laptop.begin_upload().unwrap();
    let mut manifest = Manifest::new(600_000, String::new()).unwrap();
    let sealed = manifest.push(&vec![1; 600_000]).unwrap();
    let left = manifest.chunks[0].clone();
    on_laptop.upload_sends(&upload, &left).unwrap();
    assert_eq!(call(&app, "POST", &object(&left), &laptop.token, sealed).await.0, StatusCode::NO_CONTENT);
    on_laptop.end_upload(&upload, false);
    let stored = || async { call(&app, "GET", &object(&left), &laptop.token, vec![]).await.0 };
    // A note waits there that fits only once that chunk is gone. No two
    // of its lines are alike: it is as long on the server as it is here.
    let long: String = (0..12_000).map(|line| format!("line {line} of a long note\n")).collect();
    let waiting = on_laptop.create("note", note(long), 2).unwrap();
    let full = store.stored_bytes(ann).unwrap();

    // Sync and cleanup as the apps did: neither gets anywhere, however often.
    for _ in 0..3 {
        let refused = send(&app, laptop.sync_request(&mut on_laptop).unwrap()).await;
        assert_eq!(refused.status, 507);
        assert!(laptop.finish_sync(&mut on_laptop, &refused).is_err());
        assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [409]);
        assert_eq!(on_laptop.file_removals(), [upload.as_str()]);
    }
    assert!(on_laptop.get(&elsewhere).is_none());
    assert_eq!((stored().await, store.stored_bytes(ann)), (StatusCode::OK, Some(full)));

    // What is new is fetched, and nothing sent: the server has room for that.
    loop {
        let answer = send(&app, laptop.fetch_request(&mut on_laptop).unwrap()).await;
        assert_eq!(answer.status, 200);
        if !laptop.finish_sync(&mut on_laptop, &answer).unwrap().more {
            break;
        }
    }
    assert!(on_laptop.get(&elsewhere).is_some());
    assert_eq!((on_laptop.unsent(), store.stored_bytes(ann)), (1, Some(full)));

    // Now the laptop has seen it all: the chunk goes, and its room comes back.
    assert_eq!(remove_deleted(&app, &laptop, &mut on_laptop).await, [204]);
    assert!(on_laptop.file_removals().is_empty());
    assert_eq!(stored().await, StatusCode::NOT_FOUND);
    assert!(store.stored_bytes(ann).unwrap() < full - 600_000);
    // And what waited is taken, and reaches the other device.
    sync(&app, &laptop, &mut on_laptop).await;
    assert_eq!(on_laptop.unsent(), 0);
    sync(&app, &phone, &mut on_phone).await;
    assert!(on_phone.get(&waiting).is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

// The storage takes its time over one account's removal: an rclone that
// does not come back. Nobody else waits for it. Only an upload of the very
// chunk that is being removed is told to come again.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_removal_keeps_no_other_transfer_waiting() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;
    let _one = ONE_AT_A_TIME.lock().await;
    let dir = objects("slow");
    let (tools, remote) = (dir.join("tools"), dir.join("remote"));
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::create_dir_all(&remote).unwrap();
    // A stand-in for rclone that keeps chunks in a folder. Its `delete`
    // says that it has begun, waits to be let go (half a minute at most)
    // and then answers that all went well. It takes nothing away: what
    // this test is about is who waits meanwhile.
    let rclone = r#"#!/bin/sh
path=${2#slow:}
case $1 in
cat) exec cat "$path" ;;
rcat) mkdir -p "${path%/*}" && exec cat > "$path" ;;
delete)
    cat > /dev/null
    : > "$path.begun"
    tries=0
    while [ ! -e "$path.go" ] && [ $tries -lt 600 ]; do sleep 0.05; tries=$((tries + 1)); done ;;
*) exit 1 ;;
esac
"#;
    std::fs::write(tools.join("rclone"), rclone).unwrap();
    std::fs::set_permissions(tools.join("rclone"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut with_tools = vec![tools.clone()];
    with_tools.extend(std::env::split_paths(&path));
    std::env::set_var("PATH", std::env::join_paths(with_tools).unwrap());
    std::env::remove_var("MYSYNC_OBJECTS");
    std::env::set_var("MYSYNC_OBJECTS_REMOTE", format!("slow:{}", remote.display()));

    let store = Arc::new(Store::in_memory(Registration::Open).unwrap().with_storage_limits(LIMITS).unwrap());
    let (ann, token) = account(&store, "ann");
    let (_, bobs) = account(&store, "bob");
    let app = mysync_server::router(store.clone(), &[]);
    let (going, staying) = (digest(&chunk(1)), digest(&chunk(2)));
    for (hash, fill) in [(&going, 1), (&staying, 2)] {
        assert_eq!(call(&app, "POST", &object(hash), &token, chunk(fill)).await.0, StatusCode::NO_CONTENT);
    }
    let before = store.stored_bytes(ann).unwrap();

    // Ann's removal reaches the storage, and stays there.
    let (path_of_removal, body) = removal("file", &[&going], &seen(&app, &token).await);
    let removing = tokio::spawn({
        let (app, token) = (app.clone(), token.clone());
        async move { call(&app, "POST", &path_of_removal, &token, body).await.0 }
    });
    let account_folder = remote.join(ann.to_string());
    let begun = std::path::PathBuf::from(format!("{}.begun", account_folder.display()));
    // An answer that does not wait for the removal to end.
    let prompt = |what: &'static str, method: &'static str, hash: &String, token: &String, body: Vec<u8>| {
        let (app, path, token) = (app.clone(), object(hash), token.clone());
        async move {
            let answer = tokio::time::timeout(Duration::from_secs(20), call(&app, method, &path, &token, body));
            answer.await.unwrap_or_else(|_| panic!("{what} is kept waiting by the removal")).0
        }
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        while !begun.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the removal reaches the storage");
    assert!(!removing.is_finished());

    // Bob stores and fetches more chunks than there are transfers at a time.
    for fill in 10..16 {
        let hash = digest(&chunk(fill));
        assert_eq!(prompt("another account's upload", "POST", &hash, &bobs, chunk(fill)).await, StatusCode::NO_CONTENT);
        assert_eq!(prompt("another account's download", "GET", &hash, &bobs, vec![]).await, StatusCode::OK);
    }
    // So does Ann, with her other chunks.
    assert_eq!(prompt("the account's own download", "GET", &staying, &token, vec![]).await, StatusCode::OK);
    let new = digest(&chunk(3));
    assert_eq!(prompt("the account's own upload", "POST", &new, &token, chunk(3)).await, StatusCode::NO_CONTENT);
    // The chunk that is on its way out is gone for her, and storing it
    // anew has to wait its turn: that upload is told to come again.
    assert_eq!(prompt("a download of the chunk", "GET", &going, &token, vec![]).await, StatusCode::NOT_FOUND);
    let again = prompt("an upload of the chunk", "POST", &going, &token, chunk(1)).await;
    assert_eq!(again, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!removing.is_finished());
    assert_eq!(store.waiting_removals(), Ok(1));
    assert_eq!(store.stored_bytes(ann), Some(before + 1000 + ROW));

    // Let go, the removal ends: the room is back, and the chunk can be
    // stored again.
    std::fs::write(format!("{}.go", account_folder.display()), b"").unwrap();
    assert_eq!(removing.await.unwrap(), StatusCode::NO_CONTENT);
    assert_eq!(store.waiting_removals(), Ok(0));
    assert_eq!(store.stored_bytes(ann), Some(before));
    assert_eq!(call(&app, "POST", &object(&going), &token, chunk(1)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &object(&going), &token, vec![]).await.0, StatusCode::OK);
    assert_eq!(store.stored_bytes(ann), Some(before + 1000 + ROW));

    std::env::set_var("PATH", path);
    std::env::remove_var("MYSYNC_OBJECTS_REMOTE");
    std::fs::remove_dir_all(&dir).unwrap();
}
