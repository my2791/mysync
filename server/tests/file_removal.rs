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
    let objects = std::env::temp_dir().join(format!("mysync-removal-objects-{}", std::process::id()));
    std::env::set_var("MYSYNC_OBJECTS", &objects);
    let limits = StorageLimits { account: Some(1 << 20), server: None };
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap().with_storage_limits(limits).unwrap());
    let (ann, token) = account(&store, "ann");
    let (bob, bobs) = account(&store, "bob");
    let app = mysync_server::router(store.clone(), &[]);

    let chunk = |fill: u8| vec![fill; 1000];
    let (first, second) = (digest(&chunk(1)), digest(&chunk(2)));
    let object = |hash: &str| format!("/v1/objects/{hash}");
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
    let remove = |item: &str, digests: &[&String]| {
        (format!("/v1/items/{item}/objects/remove"), json!({ "digests": digests }).to_string().into_bytes())
    };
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
    std::fs::remove_dir_all(&objects).unwrap();
}
