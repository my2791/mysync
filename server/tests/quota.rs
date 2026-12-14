//! Limits on what an account and the server store: what does not fit is
//! refused whole, and nothing that was stored before is touched.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use mysync_core::crypto::{self, KdfParams};
use mysync_core::protocol::{Change, SyncRequest};
use mysync_server::store::{Registration, StorageLimits, Store, StoreError};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

/// What a row counts as beside its contents (`ROW_BYTES` in the store).
const ROW: u64 = 128;

fn account(store: &Store, name: &str) -> i64 {
    let request = json!({
        "username": name,
        "kdf": KdfParams::with_salt(b"0123456789abcdef"),
        "auth_key": crypto::encode(&[1; 32]),
        "wrapped_master_key": "wrapped",
    });
    store.register(&serde_json::from_value(request).unwrap()).unwrap();
    let login = json!({ "username": name, "auth_key": crypto::encode(&[1; 32]) });
    let token = store.login(&serde_json::from_value(login).unwrap()).unwrap().token;
    store.authenticate(&token).unwrap()
}

fn change(id: &str, base_rev: u64, bytes: usize) -> Change {
    Change { id: id.into(), base_rev, deleted: false, blob: crypto::encode(&vec![7; bytes]) }
}

fn send(store: &Store, user: i64, changes: Vec<Change>) -> Result<usize, StoreError> {
    store.sync(user, &SyncRequest { since: 0, changes }).map(|answer| answer.accepted.len())
}

fn limited(account: Option<u64>, server: Option<u64>) -> Store {
    Store::in_memory(Registration::Open).unwrap().with_storage_limits(StorageLimits { account, server }).unwrap()
}

fn is_full(result: Result<usize, StoreError>) -> bool {
    matches!(result, Err(StoreError::StorageFull(_)))
}

#[test]
fn a_server_has_no_limit_unless_it_is_given_one() {
    let store = Store::in_memory(Registration::Open).unwrap();
    let ann = account(&store, "ann");
    assert_eq!(send(&store, ann, vec![change("a", 0, 1 << 20)]), Ok(1));
    assert_eq!(store.stored_bytes(ann), None);
}

#[test]
fn what_does_not_fit_is_refused_whole_and_what_was_there_stays() {
    // Room for one item of 100 bytes (kept twice, as the current version
    // and in the history), and for a few small changes to it.
    let store = limited(Some(600), None);
    let ann = account(&store, "ann");
    assert_eq!(send(&store, ann, vec![change("a", 0, 100)]), Ok(1));
    assert_eq!(store.stored_bytes(ann), Some(2 * 100 + 2 * ROW));

    // A second one does not fit; neither does a batch of which a part would.
    assert!(is_full(send(&store, ann, vec![change("b", 0, 100)])));
    assert!(is_full(send(&store, ann, vec![change("c", 0, 1), change("b", 0, 100)])));
    assert_eq!(store.stored_bytes(ann), Some(2 * 100 + 2 * ROW));
    let all = store.sync(ann, &SyncRequest::default()).unwrap();
    assert_eq!(all.items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["a"]);
    assert_eq!(all.cursor, 1, "nothing was numbered for what was refused");

    // What was accepted before and is sent again, its answer lost, is not counted twice.
    assert_eq!(send(&store, ann, vec![change("a", 0, 100)]), Ok(1));
    assert_eq!(store.stored_bytes(ann), Some(2 * 100 + 2 * ROW));

    // Reading goes on, and so does a change that makes the account no larger
    // than it may be: here the item, made shorter.
    assert_eq!(send(&store, ann, vec![]), Ok(0));
    assert_eq!(send(&store, ann, vec![change("a", 1, 10)]), Ok(1));
    assert_eq!(store.stored_bytes(ann), Some(100 + 2 * 10 + 3 * ROW));
    assert_eq!(
        store.revisions(ann, "a", None).unwrap().revisions.len(),
        2,
        "the longer version is still in the history"
    );
}

#[test]
fn the_server_as_a_whole_has_a_limit_of_its_own() {
    let one = 2 * 100 + 2 * ROW;
    let store = limited(None, Some(2 * one));
    let (ann, bob) = (account(&store, "ann"), account(&store, "bob"));
    assert_eq!(send(&store, ann, vec![change("a", 0, 100)]), Ok(1));
    assert_eq!(send(&store, bob, vec![change("a", 0, 100)]), Ok(1));
    assert!(is_full(send(&store, ann, vec![change("b", 0, 100)])));
    assert!(is_full(send(&store, bob, vec![change("b", 0, 1)])));
    assert_eq!((store.stored_bytes(ann), store.stored_bytes(bob)), (Some(one), Some(one)));
}

#[test]
fn what_is_stored_already_is_counted_when_the_server_starts() {
    let dir = std::env::temp_dir().join(format!("mysync-quota-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let data = dir.join("data.sqlite");
    // A server that ran without a limit...
    let store = Store::open(&data, Registration::Open).unwrap();
    let ann = account(&store, "ann");
    assert_eq!(send(&store, ann, vec![change("a", 0, 100), change("b", 0, 50)]), Ok(2));
    assert_eq!(send(&store, ann, vec![change("a", 1, 30)]), Ok(1));
    drop(store);
    // ...is given one that what it holds already is over: nothing is lost
    // or refused but what would make the account larger still.
    let counted = 30 + 50 + (100 + 50 + 30) + 5 * ROW;
    let limits = StorageLimits { account: Some(counted - 1), server: None };
    let store = Store::open(&data, Registration::Open).unwrap().with_storage_limits(limits).unwrap();
    assert_eq!(store.stored_bytes(ann), Some(counted));
    assert_eq!(store.sync(ann, &SyncRequest::default()).unwrap().items.len(), 2);
    assert!(is_full(send(&store, ann, vec![change("c", 0, 1)])));
    drop(store);
    // Raised, it goes on from the same count.
    let limits = StorageLimits { account: Some(counted + 2 + 2 * ROW), server: None };
    let store = Store::open(&data, Registration::Open).unwrap().with_storage_limits(limits).unwrap();
    assert_eq!(send(&store, ann, vec![change("c", 0, 1)]), Ok(1));
    assert!(is_full(send(&store, ann, vec![change("d", 0, 1)])));
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

async fn call(app: &axum::Router, path: &str, token: &str, body: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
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
async fn a_device_is_told_that_the_server_is_full_and_that_nothing_is_lost() {
    let objects = std::env::temp_dir().join(format!("mysync-quota-objects-{}", std::process::id()));
    std::env::set_var("MYSYNC_OBJECTS", &objects);
    let chunk = |fill: u8| {
        let bytes = vec![fill; 1000];
        (format!("/v1/objects/{}", mysync_core::files::digest(&bytes)), bytes)
    };
    // Room for one chunk of a file and a little more.
    let store = Arc::new(limited(Some(1000 + ROW + 400), None));
    let ann = account(&store, "ann");
    let login = json!({ "username": "ann", "auth_key": crypto::encode(&[1; 32]) });
    let token = store.login(&serde_json::from_value(login).unwrap()).unwrap().token;
    let app = mysync_server::router(store.clone(), &[]);

    let (first, second) = (chunk(1), chunk(2));
    assert_eq!(call(&app, &first.0, &token, first.1.clone()).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.stored_bytes(ann), Some(1000 + ROW));
    // The same chunk again is the same chunk: nothing more is counted.
    assert_eq!(call(&app, &first.0, &token, first.1).await.0, StatusCode::NO_CONTENT);
    assert_eq!(store.stored_bytes(ann), Some(1000 + ROW));
    // Another one does not fit, and is not written.
    let (status, body) = call(&app, &second.0, &token, second.1).await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    assert!(body["error"].as_str().unwrap().contains("nothing is lost on this device"));
    assert_eq!(std::fs::read_dir(objects.join(ann.to_string())).unwrap().count(), 1);
    assert_eq!(store.stored_bytes(ann), Some(1000 + ROW));

    // A note that fits still goes; one that does not is refused the same way.
    let sync = |bytes: usize| json!({ "since": 0, "changes": [change("note", 0, bytes)] }).to_string().into_bytes();
    let (status, body) = call(&app, "/v1/sync", &token, sync(500)).await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    assert!(body["error"].as_str().unwrap().contains("no more room for this account"));
    assert!(!body["error"].as_str().unwrap().contains("  "), "one sentence, without a gap in it");
    assert_eq!(call(&app, "/v1/sync", &token, sync(50)).await.0, StatusCode::OK);
    std::fs::remove_dir_all(&objects).unwrap();
}
