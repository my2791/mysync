//! The HTTP interface, end to end, without a network.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use mysync_core::crypto::{self, KdfParams};
use mysync_core::Replica;
use mysync_server::store::{Page, Registration, Store};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(app: &axum::Router, method: &str, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    call_from(app, None, method, path, token, body).await
}

/// The same, as a request that comes from `address`.
async fn call_from(
    app: &axum::Router,
    address: Option<&str>,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(address) = address {
        let peer = std::net::SocketAddr::new(address.parse().unwrap(), 40000);
        request = request.extension(axum::extract::ConnectInfo(peer));
    }
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let body = if method == "GET" { Body::empty() } else { Body::from(body.to_string()) };
    let response = app.clone().oneshot(request.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn app(registration: Registration) -> axum::Router {
    mysync_server::router(Arc::new(Store::in_memory(registration).unwrap()), &[])
}

fn registration(username: &str, auth_key: &[u8; 32]) -> Value {
    json!({
        "username": username,
        "kdf": KdfParams::with_salt(b"0123456789abcdef"),
        "auth_key": crypto::encode(auth_key),
        "wrapped_master_key": "wrapped",
    })
}

#[tokio::test]
async fn register_sign_in_and_sync() {
    let app = app(Registration::First);
    let (status, info) = call(&app, "GET", "/v1/info", None, Value::Null).await;
    assert_eq!((status, &info["registration_open"]), (StatusCode::OK, &json!(true)));
    assert_eq!(info["object_transfer_queue"], true);

    let (status, _) = call(&app, "POST", "/v1/register", None, registration("Davide", &[1; 32])).await;
    assert_eq!(status, StatusCode::OK);

    // The name is case-insensitive, and the parameters come back as stored.
    let (_, kdf) = call(&app, "GET", "/v1/auth/params?username=DAVIDE", None, Value::Null).await;
    assert_eq!(kdf, json!(KdfParams::with_salt(b"0123456789abcdef")));

    let wrong = json!({ "username": "davide", "auth_key": crypto::encode(&[2; 32]) });
    assert_eq!(call(&app, "POST", "/v1/login", None, wrong).await.0, StatusCode::UNAUTHORIZED);

    let right = json!({ "username": "davide", "auth_key": crypto::encode(&[1; 32]) });
    let (status, login) = call(&app, "POST", "/v1/login", None, right).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(login["wrapped_master_key"], "wrapped");
    let token = login["token"].as_str().unwrap();

    let mut device = Replica::new([5; 32]);
    let fields = json!({ "text": "over http" }).as_object().unwrap().clone();
    let id = device.create("note", fields, 1).unwrap();
    let request = serde_json::to_value(device.begin_sync().unwrap()).unwrap();
    let (status, response) = call(&app, "POST", "/v1/sync", Some(token), request).await;
    assert_eq!(status, StatusCode::OK);
    let outcome = device.finish_sync(&serde_json::from_value(response).unwrap()).unwrap();
    assert_eq!(outcome.pushed, 1);

    let path = format!("/v1/items/{id}/revisions");
    let (status, history) = call(&app, "GET", &path, Some(token), Value::Null).await;
    assert_eq!((status, history.as_array().unwrap().len()), (StatusCode::OK, 1));
    let (_, page) = call(&app, "GET", &format!("{path}?before={}", u64::MAX), Some(token), Value::Null).await;
    assert_eq!(page["revisions"].as_array().unwrap().len(), 1);
    assert!(page.get("more").is_none());

    assert_eq!(call(&app, "POST", "/v1/logout", Some(token), json!({})).await.0, StatusCode::OK);
    let (status, _) = call(&app, "POST", "/v1/sync", Some(token), json!({ "since": 0, "changes": [] })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sync_needs_a_session() {
    let app = app(Registration::First);
    let body = json!({ "since": 0, "changes": [] });
    assert_eq!(call(&app, "POST", "/v1/sync", None, body.clone()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/sync", Some("nonsense"), body).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn only_the_first_account_can_be_created_in_first_mode() {
    let app = app(Registration::First);
    assert_eq!(call(&app, "POST", "/v1/register", None, registration("first", &[1; 32])).await.0, StatusCode::OK);
    let (status, _) = call(&app, "POST", "/v1/register", None, registration("second", &[1; 32])).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, "GET", "/v1/info", None, Value::Null).await.1["registration_open"], false);
}

#[tokio::test]
async fn closed_registration_refuses_an_empty_server() {
    let app = app(Registration::Closed);
    assert_eq!(call(&app, "GET", "/v1/info", None, Value::Null).await.1["registration_open"], false);
    assert_eq!(
        call(&app, "POST", "/v1/register", None, registration("first", &[1; 32])).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn usernames_are_unique_and_accounts_are_separate() {
    let app = app(Registration::Open);
    assert_eq!(call(&app, "POST", "/v1/register", None, registration("a", &[1; 32])).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/register", None, registration("A", &[9; 32])).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&app, "POST", "/v1/register", None, registration("b", &[2; 32])).await.0, StatusCode::OK);

    let mut tokens = Vec::new();
    for (name, key) in [("a", [1u8; 32]), ("b", [2u8; 32])] {
        let body = json!({ "username": name, "auth_key": crypto::encode(&key) });
        tokens.push(call(&app, "POST", "/v1/login", None, body).await.1["token"].as_str().unwrap().to_string());
    }
    let change = json!({ "since": 0, "changes": [{ "id": "x", "base_rev": 0, "deleted": false, "blob": "AAAA" }] });
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&tokens[0]), change).await.0, StatusCode::OK);
    let (_, seen_by_b) = call(&app, "POST", "/v1/sync", Some(&tokens[1]), json!({ "since": 0, "changes": [] })).await;
    assert_eq!(seen_by_b["items"], json!([]));
}

#[tokio::test]
async fn unknown_usernames_get_stable_made_up_parameters() {
    let app = app(Registration::First);
    let (status, first) = call(&app, "GET", "/v1/auth/params?username=nobody", None, Value::Null).await;
    let (_, again) = call(&app, "GET", "/v1/auth/params?username=nobody", None, Value::Null).await;
    let (_, other) = call(&app, "GET", "/v1/auth/params?username=somebody", None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first, again);
    assert_ne!(first["salt"], other["salt"]);
}

#[tokio::test]
async fn browsers_on_other_origins_are_let_in_only_if_allowed() {
    let preflight = |app: axum::Router, origin: &'static str| async move {
        let request = Request::builder()
            .method("OPTIONS")
            .uri("/v1/sync")
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "authorization,content-type")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        response.headers().get("access-control-allow-origin").map(|v| v.to_str().unwrap().to_string())
    };
    let store = || Arc::new(Store::in_memory(Registration::First).unwrap());

    let open = mysync_server::router(store(), &[]);
    assert_eq!(preflight(open, "https://anywhere.example").await.as_deref(), Some("*"));

    let limited = mysync_server::router(store(), &["https://notes.example.org".to_string()]);
    let allowed = preflight(limited.clone(), "https://notes.example.org").await;
    assert_eq!(allowed.as_deref(), Some("https://notes.example.org"));
    assert_eq!(preflight(limited, "https://evil.example").await, None);
}

/// Registers `name` with the auth key `[key; 32]` and signs in.
async fn signed_in(app: &axum::Router, name: &str, key: u8) -> String {
    call(app, "POST", "/v1/register", None, registration(name, &[key; 32])).await;
    let (_, login) = call(app, "POST", "/v1/login", None, credentials(name, key)).await;
    login["token"].as_str().unwrap().to_string()
}

fn credentials(name: &str, key: u8) -> Value {
    json!({ "username": name, "auth_key": crypto::encode(&[key; 32]) })
}

fn password_proof(key: u8) -> Value {
    json!({ "auth_key": crypto::encode(&[key; 32]) })
}

#[tokio::test]
async fn an_items_versions_come_a_page_at_a_time() {
    let store = Store::in_memory(Registration::Open).unwrap().with_page(Page { items: 2, bytes: usize::MAX });
    let app = mysync_server::router(Arc::new(store), &[]);
    let token = signed_in(&app, "ada", 1).await;
    for base_rev in 0..5 {
        let change =
            json!({ "id": "a", "base_rev": base_rev, "deleted": false, "blob": crypto::encode(&[base_rev as u8]) });
        let (_, sent) = call(&app, "POST", "/v1/sync", Some(&token), json!({ "since": 0, "changes": [change] })).await;
        assert_eq!(sent["accepted"][0]["rev"], base_rev + 1);
    }
    let revs =
        |page: &Value| -> Vec<u64> { page.as_array().unwrap().iter().map(|r| r["rev"].as_u64().unwrap()).collect() };

    // Asked the old way, the answer is a list as before, of the newest page.
    let (status, old) = call(&app, "GET", "/v1/items/a/revisions", Some(&token), Value::Null).await;
    assert_eq!((status, revs(&old)), (StatusCode::OK, vec![5, 4]));

    // Asked with a cursor, each page says where the next one starts.
    let mut before = u64::MAX;
    let mut seen = Vec::new();
    loop {
        let path = format!("/v1/items/a/revisions?before={before}");
        let (status, page) = call(&app, "GET", &path, Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page["revisions"].as_array().unwrap().len() <= 2);
        seen.extend(revs(&page["revisions"]));
        if page.get("more").is_none() {
            break;
        }
        before = page["before"].as_u64().unwrap();
    }
    assert_eq!(seen, [5, 4, 3, 2, 1]);
    // Another account's item, or one that never was: nothing, and no error.
    let other = signed_in(&app, "grace", 2).await;
    let (_, none) = call(&app, "GET", "/v1/items/a/revisions?before=3", Some(&other), Value::Null).await;
    assert_eq!(none, json!({ "revisions": [] }));
}

#[tokio::test]
async fn what_is_new_comes_a_page_at_a_time() {
    let store = Store::in_memory(Registration::Open).unwrap().with_page(Page { items: 2, bytes: 10 });
    let app = mysync_server::router(Arc::new(store), &[]);
    let token = signed_in(&app, "ada", 1).await;
    let change = |id: &str, bytes: usize| json!({ "id": id, "base_rev": 0, "deleted": false, "blob": crypto::encode(&vec![7; bytes]) });
    let changes = json!([change("a", 1), change("b", 1), change("c", 9), change("d", 9), change("e", 1)]);
    let (_, sent) = call(&app, "POST", "/v1/sync", Some(&token), json!({ "since": 0, "changes": changes })).await;
    assert_eq!((sent["cursor"].as_u64(), sent.get("more")), (Some(5), None));

    let mut since = 0;
    let mut pages = Vec::new();
    loop {
        let (_, page) = call(&app, "POST", "/v1/sync", Some(&token), json!({ "since": since, "changes": [] })).await;
        let ids: Vec<&str> = page["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
        pages.push(ids.join(""));
        since = page["cursor"].as_u64().unwrap();
        if page.get("more").is_none() {
            break;
        }
    }
    // Two items at most, fewer where they are big, and a big one alone.
    assert_eq!((pages.join(" "), since), ("ab c d e".to_string(), 5));
}

#[tokio::test]
async fn signing_out_everywhere_else_ends_the_other_sessions_only() {
    let app = app(Registration::Open);
    let here = signed_in(&app, "ada", 1).await;
    let (_, elsewhere) = call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await;
    let elsewhere = elsewhere["token"].as_str().unwrap();
    let somebody = signed_in(&app, "grace", 3).await;

    assert_eq!(call(&app, "POST", "/v1/logout/others", None, json!({})).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/logout/others", Some(&here), json!({})).await.0, StatusCode::OK);

    let sync = json!({ "since": 0, "changes": [] });
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&here), sync.clone()).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(elsewhere), sync.clone()).await.0, StatusCode::UNAUTHORIZED);
    // Another account is not touched, and the password still signs in.
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&somebody), sync).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn sign_ins_are_listed_and_ended_one_at_a_time_but_never_the_one_in_use() {
    let app = app(Registration::Open);
    call(&app, "POST", "/v1/register", None, registration("ada", &[1; 32])).await;
    let sign_in = |device: &'static str| {
        let app = app.clone();
        async move {
            let mut body = credentials("ada", 1);
            if !device.is_empty() {
                body["device"] = json!(device);
            }
            call(&app, "POST", "/v1/login", None, body).await.1["token"].as_str().unwrap().to_string()
        }
    };
    let phone = sign_in("iPhone").await;
    let browser = sign_in("Firefox on macOS\r\n").await;
    // An app from before devices had names.
    let old = sign_in("").await;
    let somebody = signed_in(&app, "grace", 3).await;

    assert_eq!(call(&app, "GET", "/v1/sessions", None, json!({})).await.0, StatusCode::UNAUTHORIZED);
    let list = |token: String, query: &'static str| {
        let app = app.clone();
        async move {
            let (status, body) = call(&app, "GET", &format!("/v1/sessions{query}"), Some(&token), json!({})).await;
            assert_eq!(status, StatusCode::OK);
            body["sessions"].as_array().unwrap().clone()
        }
    };
    let seen = list(phone.clone(), "").await;
    let names: Vec<(&str, bool)> =
        seen.iter().map(|s| (s["device"].as_str().unwrap(), s["current"].as_bool().unwrap())).collect();
    // The one that asks comes first; another account's are not there.
    assert_eq!(names[0], ("iPhone", true));
    assert_eq!(names.len(), 3);
    assert!(names.contains(&("Firefox on macOS", false)) && names.contains(&("", false)));
    assert!(seen.iter().all(|s| s["created_at"].as_i64() > Some(0) && s["last_used_at"].as_i64() > Some(0)));
    // What names a sign-in is not what signs it in.
    assert!(seen.iter().all(|s| s["id"].as_str().unwrap().len() == 24 && s.get("token").is_none()));

    // A sign-in without a name takes the one it gives when it asks; one with a name keeps it.
    let seen = list(old.clone(), "?device=Safari%20on%20iPad").await;
    assert_eq!(seen[0]["device"], "Safari on iPad");
    let old_id = seen[0]["id"].as_str().unwrap().to_string();
    let seen = list(phone.clone(), "?device=Something%20else").await;
    assert_eq!(seen[0]["device"], "iPhone");
    let phone_id = seen[0]["id"].as_str().unwrap().to_string();

    let end = |token: String, id: String| {
        let app = app.clone();
        async move { call(&app, "POST", &format!("/v1/sessions/{id}/end"), Some(&token), json!({})).await.0 }
    };
    let sync = json!({ "since": 0, "changes": [] });
    // The one in use is refused, and stays.
    assert_eq!(end(phone.clone(), phone_id.clone()).await, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&phone), sync.clone()).await.0, StatusCode::OK);
    // Another account cannot end it either: to it, there is no such sign-in.
    assert_eq!(end(somebody.clone(), phone_id.clone()).await, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&phone), sync.clone()).await.0, StatusCode::OK);
    assert_eq!(end(String::new(), old_id.clone()).await, StatusCode::UNAUTHORIZED);

    // One other is ended, and only that one; ending it twice is no error.
    assert_eq!(end(phone.clone(), old_id.clone()).await, StatusCode::OK);
    assert_eq!(end(phone.clone(), old_id).await, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&old), sync.clone()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&browser), sync.clone()).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&somebody), sync).await.0, StatusCode::OK);
    assert_eq!(list(phone, "").await.len(), 2);
}

#[test]
fn sessions_from_before_the_list_stay_signed_in_and_get_listed() {
    let dir = std::env::temp_dir().join(format!("mysync-sessions-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mysync.sqlite");
    let auth_key = [1; 32];
    let token = {
        let store = Store::open(&path, Registration::Open).unwrap();
        store.register(&serde_json::from_value(registration("ada", &auth_key)).unwrap()).unwrap();
        store.login(&serde_json::from_value(credentials("ada", 1)).unwrap()).unwrap().token
    };
    // The database as the program before this one left it.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE sessions DROP COLUMN id;
             ALTER TABLE sessions DROP COLUMN device;
             ALTER TABLE sessions DROP COLUMN last_used_at;
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let store = Store::open(&path, Registration::Open).unwrap();
    let user = store.authenticate(&token).unwrap();
    let sessions = store.sessions(user, &token, "").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!((sessions[0].device.as_str(), sessions[0].current, sessions[0].id.len()), ("", true, 24));
    // Using it was just noted.
    assert!(sessions[0].last_used_at > 0);
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_new_password_replaces_the_old_and_ends_other_sessions() {
    let app = app(Registration::Open);
    let here = signed_in(&app, "ada", 1).await;
    let (_, elsewhere) = call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await;
    let elsewhere = elsewhere["token"].as_str().unwrap();

    let change = |current: u8| {
        json!({
            "auth_key": crypto::encode(&[current; 32]),
            "kdf": KdfParams::with_salt(b"fedcba9876543210"),
            "new_auth_key": crypto::encode(&[2; 32]),
            "wrapped_master_key": "wrapped again",
        })
    };
    assert_eq!(call(&app, "POST", "/v1/password", None, change(1)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/password", Some(&here), change(9)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/password", Some(&here), change(1)).await.0, StatusCode::OK);

    // This session goes on, the other one is over.
    let sync = json!({ "since": 0, "changes": [] });
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&here), sync.clone()).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(elsewhere), sync).await.0, StatusCode::UNAUTHORIZED);

    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await.0, StatusCode::UNAUTHORIZED);
    let (status, login) = call(&app, "POST", "/v1/login", None, credentials("ada", 2)).await;
    assert_eq!((status, &login["wrapped_master_key"]), (StatusCode::OK, &json!("wrapped again")));
    let (_, kdf) = call(&app, "GET", "/v1/auth/params?username=ada", None, Value::Null).await;
    assert_eq!(kdf, json!(KdfParams::with_salt(b"fedcba9876543210")));
}

/// The secret behind the text an authenticator app is given.
fn secret_of(setup: &Value) -> Vec<u8> {
    let text = setup["secret"].as_str().unwrap();
    let mut bits = text.bytes().flat_map(|c| {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".iter().position(|a| *a == c).unwrap() as u8;
        (0..5).rev().map(move |bit| (value >> bit) & 1)
    });
    let mut bytes = Vec::new();
    while let Some(first) = bits.next() {
        let rest: Vec<u8> = bits.by_ref().take(7).collect();
        if rest.len() == 7 {
            bytes.push(rest.iter().fold(first, |byte, bit| (byte << 1) | bit));
        }
    }
    bytes
}

fn step_now() -> u64 {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    mysync_server::totp::step_at(seconds)
}

#[tokio::test]
async fn two_step_sign_in_asks_for_a_code_that_works_once() {
    use mysync_server::totp::code;
    let app = app(Registration::Open);
    let token = signed_in(&app, "ada", 1).await;
    let (_, account) = call(&app, "GET", "/v1/account", Some(&token), Value::Null).await;
    assert_eq!(account, json!({ "username": "ada", "two_step": false, "items": 0 }));

    // A session alone, as somebody could have taken it, does not start it: the password is asked for.
    assert_eq!(call(&app, "POST", "/v1/totp/setup", Some(&token), password_proof(9)).await.0, StatusCode::UNAUTHORIZED);
    // An app from before that sends none, and is told what to do about it.
    let (status, body) = call(&app, "POST", "/v1/totp/setup", Some(&token), json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "the current password is needed for this: update this app");
    assert_eq!(
        call(&app, "POST", "/v1/totp/enable", Some(&token), json!({ "code": "000000" })).await.0,
        StatusCode::BAD_REQUEST
    );

    let (status, setup) = call(&app, "POST", "/v1/totp/setup", Some(&token), password_proof(1)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(setup["uri"].as_str().unwrap().starts_with("otpauth://totp/mysync:ada?secret="));
    let secret = secret_of(&setup);
    assert_eq!(secret.len(), 20);

    // Not on until a code proves the app has the secret.
    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await.0, StatusCode::OK);
    let wrong = json!({ "code": "000000" });
    let (status, body) = call(&app, "POST", "/v1/totp/enable", Some(&token), wrong).await;
    assert_eq!((status, &body["wrong_code"]), (StatusCode::UNAUTHORIZED, &json!(true)));
    let step = step_now();
    let enable = json!({ "code": code(&secret, step) });
    assert_eq!(call(&app, "POST", "/v1/totp/enable", Some(&token), enable).await.0, StatusCode::OK);
    let (_, account) = call(&app, "GET", "/v1/account", Some(&token), Value::Null).await;
    assert_eq!(account["two_step"], true);

    // The password alone no longer signs in; a wrong password still says nothing about codes.
    let (status, body) = call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await;
    assert_eq!((status, &body["code_required"]), (StatusCode::UNAUTHORIZED, &json!(true)));
    let (status, body) = call(&app, "POST", "/v1/login", None, credentials("ada", 9)).await;
    assert_eq!((status, &body["code_required"]), (StatusCode::UNAUTHORIZED, &Value::Null));

    let with = |code: String| json!({ "username": "ada", "auth_key": crypto::encode(&[1; 32]), "totp": code });
    // The code that turned it on was used; the next one works, once.
    assert_eq!(call(&app, "POST", "/v1/login", None, with(code(&secret, step))).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/login", None, with(code(&secret, step + 1))).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/login", None, with(code(&secret, step + 1))).await.0, StatusCode::UNAUTHORIZED);

    // The person who runs the server can turn it off without a code.
    let store = Store::in_memory(Registration::Open).unwrap();
    assert!(!store.totp_reset("ada").unwrap());
}

/// A secret that waits for its first code counts only if it was made after
/// the password was given, and not long ago.
#[test]
fn a_secret_waiting_for_its_code_must_be_recent_and_made_with_the_password() {
    use mysync_server::store::StoreError;
    use mysync_server::totp::code;
    let dir = std::env::temp_dir().join(format!("mysync-pending-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mysync.sqlite");
    let store = Store::open(&path, Registration::Open).unwrap();
    store.register(&serde_json::from_value(registration("ada", &[1; 32])).unwrap()).unwrap();
    let token = store.login(&serde_json::from_value(credentials("ada", 1)).unwrap()).unwrap().token;
    let user = store.authenticate(&token).unwrap();
    let auth_key = crypto::encode(&[1; 32]);
    let db = rusqlite::Connection::open(&path).unwrap();
    let plant = |pending: Vec<u8>| db.execute("UPDATE users SET totp_pending = ?1", [pending]).unwrap();
    let stored = || db.query_row("SELECT totp_pending FROM users", [], |r| r.get::<_, Option<Vec<u8>>>(0)).unwrap();
    let started_again = Err(StoreError::Invalid("setting up two-step sign-in took too long: start again"));

    // What a server from before stored: the bare secret, which a session
    // alone could put there. Its code turns nothing on, and it is cleared.
    let theirs = [7u8; 20];
    plant(theirs.to_vec());
    assert_eq!(store.totp_enable(user, &code(&theirs, step_now())), started_again);
    assert_eq!(stored(), None);
    assert!(!store.account(user).unwrap().1);

    // Made with the password, but more than ten minutes ago.
    store.totp_setup(user, &auth_key).unwrap();
    let mut old = stored().unwrap();
    let secret = old[9..].to_vec();
    let made = i64::from_be_bytes(old[1..9].try_into().unwrap());
    old[1..9].copy_from_slice(&(made - 11 * 60 * 1000).to_be_bytes());
    plant(old.clone());
    assert_eq!(store.totp_enable(user, &code(&secret, step_now())), started_again);
    // One that claims to be from the future is no better.
    old[1..9].copy_from_slice(&(made + 60 * 60 * 1000).to_be_bytes());
    plant(old);
    assert_eq!(store.totp_enable(user, &code(&secret, step_now())), started_again);

    // In time, it works; a wrong code meanwhile leaves it waiting.
    let (text, _) = store.totp_setup(user, &auth_key).unwrap();
    let secret = stored().unwrap()[9..].to_vec();
    assert_eq!(text.len(), 32);
    assert_eq!(store.totp_enable(user, "000000"), Err(StoreError::WrongCode));
    assert_eq!(store.totp_enable(user, &code(&secret, step_now())), Ok(()));
    assert!(store.account(user).unwrap().1);
    assert_eq!(stored(), None);
    drop((db, store));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn two_step_sign_in_can_be_turned_off_with_a_code() {
    use mysync_server::totp::code;
    let app = app(Registration::Open);
    let token = signed_in(&app, "ada", 1).await;
    let (_, setup) = call(&app, "POST", "/v1/totp/setup", Some(&token), password_proof(1)).await;
    let secret = secret_of(&setup);
    let step = step_now();
    call(&app, "POST", "/v1/totp/enable", Some(&token), json!({ "code": code(&secret, step) })).await;
    assert_eq!(call(&app, "POST", "/v1/totp/setup", Some(&token), password_proof(1)).await.0, StatusCode::BAD_REQUEST);
    let off = |code: String| json!({ "code": code });
    assert_eq!(
        call(&app, "POST", "/v1/totp/disable", Some(&token), off(code(&secret, step))).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, "POST", "/v1/totp/disable", Some(&token), off(code(&secret, step + 1))).await.0,
        StatusCode::OK
    );
    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn too_many_wrong_passwords_close_the_door_for_a_while() {
    let app = app(Registration::Open);
    let token = signed_in(&app, "ada", 1).await;
    for _ in 0..10 {
        assert_eq!(call(&app, "POST", "/v1/login", None, credentials("ada", 9)).await.0, StatusCode::UNAUTHORIZED);
    }
    // Now even the right password has to wait, and so does a name that does not exist.
    let (status, body) = call(&app, "POST", "/v1/login", None, credentials("ada", 1)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], "too many failed attempts; try again in 15 minutes");
    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("nobody", 1)).await.0, StatusCode::TOO_MANY_REQUESTS);
    // Whoever is signed in already is not affected.
    let sync = json!({ "since": 0, "changes": [] });
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&token), sync).await.0, StatusCode::OK);
}

/// Fifty wrong passwords for `name`, ten from each of five addresses of the
/// network `net`: what one account takes in an hour from wherever.
async fn guess_from_many_places(app: &axum::Router, name: &str, net: &str) {
    for place in 1..=5 {
        let address = format!("{net}.{place}");
        for _ in 0..10 {
            let (status, _) = call_from(app, Some(&address), "POST", "/v1/login", None, credentials(name, 9)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
    }
}

#[tokio::test]
async fn guessing_from_many_places_closes_the_account_except_where_it_is_at_home() {
    let app = app(Registration::Open);
    call(&app, "POST", "/v1/register", None, registration("ada", &[1; 32])).await;
    let login = |address: &'static str, key: u8| {
        let app = app.clone();
        async move { call_from(&app, Some(address), "POST", "/v1/login", None, credentials("ada", key)).await }
    };
    let (home, away, stranger) = ("203.0.113.7", "192.0.2.50", "198.51.100.200");
    let (status, session) = login(home, 1).await;
    assert_eq!(status, StatusCode::OK);
    let token = session["token"].as_str().unwrap();

    guess_from_many_places(&app, "ada", "198.51.100").await;

    // The account is closed to everybody else, whatever the answer: a right
    // one let through would tell the wrong ones apart, and nothing would be limited.
    let (status, body) = login(stranger, 1).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], "too many failed attempts; try again in 60 minutes");
    assert_eq!(login(stranger, 9).await.0, StatusCode::TOO_MANY_REQUESTS);
    // A name that does not exist is closed the same way.
    guess_from_many_places(&app, "nobody", "192.0.2").await;
    let nobody = call_from(&app, Some(stranger), "POST", "/v1/login", None, credentials("nobody", 1)).await;
    assert_eq!(nobody.0, StatusCode::TOO_MANY_REQUESTS);

    // Where a device of the account signed in before, the owner still gets
    // in, and a wrong answer is a wrong answer, counted for that address.
    assert_eq!(login(home, 1).await.0, StatusCode::OK);
    assert_eq!(login(home, 9).await.0, StatusCode::UNAUTHORIZED);

    // Somewhere new, not yet; but a device that is signed in goes on there,
    // and where it is the account is at home too.
    assert_eq!(login(away, 1).await.0, StatusCode::TOO_MANY_REQUESTS);
    let sync = json!({ "since": 0, "changes": [] });
    assert_eq!(call_from(&app, Some(away), "POST", "/v1/sync", Some(token), sync).await.0, StatusCode::OK);
    assert_eq!(login(away, 1).await.0, StatusCode::OK);
}

#[tokio::test]
async fn guessing_at_the_sign_in_does_not_keep_the_owner_from_changing_the_password() {
    let app = app(Registration::Open);
    call(&app, "POST", "/v1/register", None, registration("ada", &[1; 32])).await;
    let (home, other) = ("203.0.113.7", "203.0.113.99");
    let (_, session) = call_from(&app, Some(home), "POST", "/v1/login", None, credentials("ada", 1)).await;
    let token = session["token"].as_str().unwrap();
    let (_, lost) = call_from(&app, Some(other), "POST", "/v1/login", None, credentials("ada", 1)).await;
    let lost = lost["token"].as_str().unwrap();
    guess_from_many_places(&app, "ada", "198.51.100").await;

    let change = |current: u8| {
        json!({
            "auth_key": crypto::encode(&[current; 32]),
            "kdf": KdfParams::with_salt(b"fedcba9876543210"),
            "new_auth_key": crypto::encode(&[2; 32]),
            "wrapped_master_key": "wrapped again",
        })
    };
    // Wrong answers of a signed-in device are counted too, on their own.
    let wrong = call_from(&app, Some(home), "POST", "/v1/password", Some(token), change(9)).await;
    assert_eq!(wrong.0, StatusCode::UNAUTHORIZED);
    let right = call_from(&app, Some(home), "POST", "/v1/password", Some(token), change(1)).await;
    assert_eq!(right.0, StatusCode::OK);

    // The other sign-in is over, and where it was is no longer a place the
    // account is at home in; where the password was changed still is.
    let sync = json!({ "since": 0, "changes": [] });
    assert_eq!(call_from(&app, Some(other), "POST", "/v1/sync", Some(lost), sync).await.0, StatusCode::UNAUTHORIZED);
    let elsewhere = call_from(&app, Some(other), "POST", "/v1/login", None, credentials("ada", 2)).await;
    assert_eq!(elsewhere.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(call_from(&app, Some(home), "POST", "/v1/login", None, credentials("ada", 2)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn one_network_of_ipv6_addresses_counts_as_one_address() {
    let app = app(Registration::Open);
    call(&app, "POST", "/v1/register", None, registration("ada", &[1; 32])).await;
    for host in 1..=10 {
        let address = format!("2001:db8:1:2::{host:x}");
        let (status, _) = call_from(&app, Some(&address), "POST", "/v1/login", None, credentials("ada", 9)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let login = |address: &'static str| {
        let app = app.clone();
        async move { call_from(&app, Some(address), "POST", "/v1/login", None, credentials("ada", 1)).await.0 }
    };
    assert_eq!(login("2001:db8:1:2:aaaa::1").await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(login("2001:db8:1:3::1").await, StatusCode::OK);
}

#[tokio::test]
async fn an_account_cannot_sign_in_without_end() {
    use mysync_server::limiter::LOGIN_PER_ACCOUNT;

    let app = app(Registration::Open);
    for name in ["ada", "grace"] {
        call(&app, "POST", "/v1/register", None, registration(name, &[1; 32])).await;
    }
    // A wrong password does not count against the sign-ins that succeed.
    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("ada", 9)).await.0, StatusCode::UNAUTHORIZED);
    let mut latest = String::new();
    for _ in 0..LOGIN_PER_ACCOUNT.failures {
        let (status, login) = call(&app, "POST", "/v1/login", None, credentials("ADA", 1)).await;
        assert_eq!(status, StatusCode::OK);
        latest = login["token"].as_str().unwrap().to_string();
    }
    let (status, body) = call(&app, "POST", "/v1/login", None, credentials(" ada ", 1)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], "this account has signed in too often just now; try again in a minute");
    // Those signed in stay so, and nobody else is kept waiting.
    assert_eq!(call(&app, "GET", "/v1/account", Some(&latest), Value::Null).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/login", None, credentials("grace", 1)).await.0, StatusCode::OK);
}

#[test]
fn an_account_keeps_so_many_sign_ins_and_the_longest_unused_go_first() {
    use mysync_server::store::MAX_SESSIONS_PER_ACCOUNT;

    let dir = std::env::temp_dir().join(format!("mysync-session-cap-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mysync.sqlite");
    let store = Store::open(&path, Registration::Open).unwrap();
    for name in ["ada", "grace"] {
        store.register(&serde_json::from_value(registration(name, &[1; 32])).unwrap()).unwrap();
    }
    let login = |store: &Store, name: &str, device: String| {
        let mut request = credentials(name, 1);
        request["device"] = json!(device);
        store.login(&serde_json::from_value(request).unwrap()).unwrap().token
    };
    let others = login(&store, "grace", "hers".into());
    // A sign-in is timed to the millisecond, and which of two in the same one
    // is the older is not kept: these are apart, as an account's really are.
    let tokens: Vec<String> = (0..MAX_SESSIONS_PER_ACCOUNT + 5)
        .map(|i| {
            std::thread::sleep(std::time::Duration::from_millis(2));
            login(&store, "ada", format!("device {i}"))
        })
        .collect();
    let latest = tokens.last().unwrap();
    let user = store.authenticate(latest).unwrap();
    let sessions = store.sessions(user, latest, "").unwrap();
    assert_eq!(sessions.len(), MAX_SESSIONS_PER_ACCOUNT as usize);
    assert!(sessions[0].current && sessions[0].device == format!("device {}", MAX_SESSIONS_PER_ACCOUNT + 4));
    // The five that signed in first are the ones that went; nobody else's did.
    for token in &tokens[..5] {
        assert_eq!(store.authenticate(token), Err(mysync_server::store::StoreError::Unauthorized));
    }
    assert!(store.authenticate(&tokens[5]).is_ok() && store.authenticate(&others).is_ok());
    drop(store);

    // What an older server let pile up is brought down when the database is opened.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
         INSERT INTO sessions (token_hash, user_id, created_at, id, device, last_used_at)
         SELECT randomblob(32), (SELECT id FROM users WHERE username = 'ada'), 1, hex(randomblob(12)), 'old', 1 FROM n",
    )
    .unwrap();
    drop(conn);
    let store = Store::open(&path, Registration::Open).unwrap();
    let sessions = store.sessions(user, latest, "").unwrap();
    assert_eq!(sessions.len(), MAX_SESSIONS_PER_ACCOUNT as usize);
    assert!(sessions.iter().all(|session| session.device != "old"));
    assert!(store.authenticate(&others).is_ok());
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_deletion_keeps_the_proof_that_a_device_made_it() {
    let app = app(Registration::Open);
    let token = signed_in(&app, "ada", 1).await;
    let (mut here, mut there) = (Replica::new([5; 32]), Replica::new([5; 32]));
    let round = |device: &mut Replica| serde_json::to_value(device.begin_sync().unwrap()).unwrap();

    let id = here.create("note", json!({ "text": "short-lived" }).as_object().unwrap().clone(), 1).unwrap();
    let (_, response) = call(&app, "POST", "/v1/sync", Some(&token), round(&mut here)).await;
    here.finish_sync(&serde_json::from_value(response).unwrap()).unwrap();
    let (_, response) = call(&app, "POST", "/v1/sync", Some(&token), round(&mut there)).await;
    there.finish_sync(&serde_json::from_value(response).unwrap()).unwrap();
    assert!(there.get(&id).is_some());
    // The account's count has it, until it is deleted.
    assert_eq!(call(&app, "GET", "/v1/account", Some(&token), Value::Null).await.1["items"], 1);

    here.delete(&id, 2).unwrap();
    let (_, response) = call(&app, "POST", "/v1/sync", Some(&token), round(&mut here)).await;
    here.finish_sync(&serde_json::from_value(response).unwrap()).unwrap();
    assert_eq!(call(&app, "GET", "/v1/account", Some(&token), Value::Null).await.1["items"], 0);

    // The other device is given the sealed deletion, and so believes it.
    let (_, response) = call(&app, "POST", "/v1/sync", Some(&token), round(&mut there)).await;
    assert_eq!(response["items"][0]["deleted"], true);
    assert!(response["items"][0]["blob"].as_str().unwrap().len() > 40);
    let outcome = there.finish_sync(&serde_json::from_value(response).unwrap()).unwrap();
    assert!(there.get(&id).is_none() && outcome.refused.is_empty() && there.unsent() == 0);
}

#[test]
fn a_backup_replaces_the_one_before_and_is_a_database_of_its_own() {
    let dir = std::env::temp_dir().join(format!("mysync-backup-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (data, copy) = (dir.join("data.sqlite"), dir.join("copy.sqlite"));
    let store = Store::open(&data, Registration::Open).unwrap();
    store.register(&serde_json::from_value(registration("ann", &[1; 32])).unwrap()).unwrap();
    let epoch = |store: &Store| store.sync(1, &Default::default()).unwrap().epoch;

    store.backup(&copy).unwrap();
    store.backup(&copy).unwrap();
    let restored = Store::open(&copy, Registration::Closed).unwrap();
    assert!(!epoch(&store).is_empty());
    assert_ne!(epoch(&store), epoch(&restored), "devices can tell a backup that was put back");
    // The same database, opened again, keeps its name.
    drop(store);
    let again = Store::open(&data, Registration::Open).unwrap();
    assert_ne!(epoch(&again), epoch(&restored));
    drop((again, restored));

    // A database from a newer mysync is not opened.
    let newer = rusqlite::Connection::open(&data).unwrap();
    newer.pragma_update(None, "user_version", 99).unwrap();
    drop(newer);
    assert!(Store::open(&data, Registration::Open).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The database holds what signs an account in, and a backup all of it:
/// whatever the machine's habits (its umask), nobody else on it reads them.
#[cfg(unix)]
#[test]
fn the_database_and_its_backups_are_the_servers_alone_to_read() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("mysync-private-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let open_to_all = |path: &std::path::Path| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    };
    let (data, copy, link) = (dir.join("data.sqlite"), dir.join("copy.sqlite"), dir.join("link.sqlite"));

    // A new database, what SQLite keeps beside it, and a copy.
    let store = Store::open(&data, Registration::Open).unwrap();
    store.register(&serde_json::from_value(registration("ann", &[1; 32])).unwrap()).unwrap();
    assert_eq!(mode(&data), 0o600);
    let beside = [dir.join("data.sqlite-wal"), dir.join("data.sqlite-shm")];
    assert!(beside.iter().all(|file| mode(file) == 0o600));
    store.backup(&copy).unwrap();
    assert_eq!(mode(&copy), 0o600);

    // Those an earlier mysync made are put right when they are next used;
    // a copy is, like before, replaced as a whole.
    drop(store);
    open_to_all(&data);
    open_to_all(&copy);
    for file in &beside {
        std::fs::write(file, b"").unwrap();
        open_to_all(file);
    }
    // The database may be reached through a link, as one kept on another disk is.
    std::os::unix::fs::symlink(&data, &link).unwrap();
    let store = Store::open(&link, Registration::Closed).unwrap();
    assert_eq!(mode(&data), 0o600);
    assert!(beside.iter().all(|file| !file.exists() || mode(file) == 0o600));
    assert!(store.login(&serde_json::from_value(credentials("ann", 1)).unwrap()).is_ok(), "the account is still there");
    store.backup(&copy).unwrap();
    assert_eq!(mode(&copy), 0o600);
    let restored = Store::open(&copy, Registration::Closed).unwrap();
    assert!(restored.login(&serde_json::from_value(credentials("ann", 1)).unwrap()).is_ok());
    drop((store, restored));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn only_a_signed_in_device_can_send_much() {
    let app = app(Registration::Open);
    let token = signed_in(&app, "ann", 1).await;
    let big = "x".repeat(200 * 1024);
    // Nothing that comes before signing in is that long.
    let (status, _) = call(&app, "POST", "/v1/login", None, json!({ "username": "ann", "auth_key": big })).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // A sync may be, but not from somebody who is not signed in.
    let sync = json!({ "since": 0, "changes": [{ "id": "a", "base_rev": 0, "deleted": false, "blob": crypto::encode(big.as_bytes()) }] });
    assert_eq!(call(&app, "POST", "/v1/sync", None, sync.clone()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/v1/sync", Some(&token), sync).await.0, StatusCode::OK);
}

/// Stands in for Resend: answers every request and hands on what it was sent.
fn fake_resend() -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/emails", listener.local_addr().unwrap());
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            // Headers, then as many bytes of body as Content-Length says.
            let complete = |request: &[u8]| {
                let text = String::from_utf8_lossy(request).to_lowercase();
                text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head.lines().find_map(|l| l.strip_prefix("content-length: ")?.parse().ok());
                    body.len() >= length.unwrap_or(0)
                })
            };
            while !complete(&request) {
                match stream.read(&mut buffer) {
                    Ok(n) if n > 0 => request.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            let _ = sender.send(String::from_utf8_lossy(&request).into_owned());
        }
    });
    (url, receiver)
}

/// The next email the fake Resend was asked to send: its subject and text.
fn next_email(emails: &std::sync::mpsc::Receiver<String>) -> (String, String) {
    let request = emails.recv_timeout(std::time::Duration::from_secs(20)).expect("an email");
    assert!(request.contains("Bearer re_secret"), "the token goes in the Authorization header");
    let email: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!((&email["from"], &email["to"]), (&json!("mysync@example.org"), &json!(["me@example.org"])));
    (email["subject"].as_str().unwrap().to_string(), email["text"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn sign_ins_and_changes_to_the_protection_are_emailed() {
    use mysync_server::totp::code;
    let (url, emails) = fake_resend();
    let alerts = mysync_server::alerts::Alerts::new("re_secret", "mysync@example.org", "me@example.org", &url);
    let store = Arc::new(Store::in_memory(Registration::Open).unwrap());
    let app = mysync_server::router_with_alerts(store, &[], Some(alerts));

    let token = signed_in(&app, "ada", 1).await;
    let (subject, text) = next_email(&emails);
    assert_eq!(subject, "mysync: new sign-in");
    assert!(text.contains("Account: ada"), "{text}");

    let (_, setup) = call(&app, "POST", "/v1/totp/setup", Some(&token), password_proof(1)).await;
    let secret = secret_of(&setup);
    let step = step_now();
    call(&app, "POST", "/v1/totp/enable", Some(&token), json!({ "code": code(&secret, step) })).await;
    assert_eq!(next_email(&emails).0, "mysync: two-step sign-in turned on");
    call(&app, "POST", "/v1/totp/disable", Some(&token), json!({ "code": code(&secret, step + 1) })).await;
    assert_eq!(next_email(&emails).0, "mysync: two-step sign-in turned off");

    let change = json!({
        "auth_key": crypto::encode(&[1; 32]),
        "kdf": KdfParams::with_salt(b"fedcba9876543210"),
        "new_auth_key": crypto::encode(&[2; 32]),
        "wrapped_master_key": "wrapped again",
    });
    assert_eq!(call(&app, "POST", "/v1/password", Some(&token), change).await.0, StatusCode::OK);
    assert_eq!(next_email(&emails).0, "mysync: password changed");

    // Wrong passwords: one email when the door closes, none for each attempt.
    for _ in 0..12 {
        call(&app, "POST", "/v1/login", None, credentials("ada\r\nmallory", 9)).await;
    }
    let (subject, text) = next_email(&emails);
    assert_eq!(subject, "mysync: many failed sign-ins");
    // What no account could be called is not repeated in the server's own words.
    assert!(text.contains("Last account tried: (not an account's name)\n"), "{text}");
    assert!(emails.recv_timeout(std::time::Duration::from_millis(500)).is_err());
}

#[test]
fn a_backup_that_fails_is_emailed() {
    let (url, emails) = fake_resend();
    let dir = std::env::temp_dir().join(format!("mysync-alert-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Store::open(&dir.join("db.sqlite"), Registration::First).unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_mysync"))
            .args(args)
            .env("MYSYNC_DATA", dir.join("db.sqlite"))
            .env("MYSYNC_RESEND_TOKEN", "re_secret")
            .env("MYSYNC_ALERT_FROM", "mysync@example.org")
            .env("MYSYNC_ALERT_TO", "me@example.org")
            .env("MYSYNC_RESEND_URL", &url)
            .output()
            .unwrap()
    };
    assert!(run(&["backup", dir.join("copy.sqlite").to_str().unwrap()]).status.success());
    assert!(!run(&["backup", dir.join("no/such/folder/copy.sqlite").to_str().unwrap()]).status.success());
    let (subject, text) = next_email(&emails);
    assert_eq!(subject, "mysync: backup failed");
    assert!(text.contains("no/such/folder"), "{text}");
    assert!(run(&["test-alert"]).status.success());
    assert_eq!(next_email(&emails).0, "mysync: test");
    assert!(emails.try_recv().is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
