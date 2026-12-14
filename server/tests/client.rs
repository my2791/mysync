//! The core's client against the real server: every app signs in, syncs and
//! manages its account through these same steps.

use axum::body::Body;
use http_body_util::BodyExt;
use mysync_core::client::{self, Request, Response, Session, SignIn};
use mysync_core::replica::PushLimit;
use mysync_core::Replica;
use mysync_server::store::{Page, Registration, Store};
use std::sync::Arc;
use tower::ServiceExt;

const SERVER: &str = "https://server.test";

/// What an app does with a request: carry it over, bring the answer back.
async fn send(app: &axum::Router, request: Request) -> Response {
    let mut http = axum::http::Request::builder().method(request.method).uri(request.url.strip_prefix(SERVER).unwrap());
    if let Some(token) = &request.token {
        http = http.header("authorization", format!("Bearer {token}"));
    }
    if request.body.is_some() {
        http = http.header("content-type", "application/json");
    }
    let answer = app.clone().oneshot(http.body(Body::from(request.body.unwrap_or_default())).unwrap()).await.unwrap();
    let status = answer.status().as_u16();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    Response { status, body: String::from_utf8(body.to_vec()).unwrap() }
}

async fn sign_in(app: &axum::Router, username: &str, password: &str) -> client::Result<Session> {
    let mut steps = SignIn::new(SERVER, username, "Test device");
    let params = send(app, steps.params_request()).await;
    let login = send(app, steps.login_request(password, "", &params)?).await;
    steps.session(&login)
}

fn replica(session: &Session) -> Replica {
    Replica::new(mysync_core::crypto::decode_key(&session.master_key).unwrap())
}

/// Syncs as the apps do: again at once while there is more. Says how many requests it took.
async fn sync(app: &axum::Router, session: &Session, replica: &mut Replica) -> usize {
    let mut requests = 0;
    loop {
        requests += 1;
        let answer = send(app, session.sync_request(replica).unwrap()).await;
        if !session.finish_sync(replica, &answer).unwrap().more {
            return requests;
        }
    }
}

#[tokio::test]
async fn an_account_from_creation_to_a_new_password() {
    let app = mysync_server::router(Arc::new(Store::in_memory(Registration::First).unwrap()), &[]);
    assert!(client::registration_open(&send(&app, client::registration_request(SERVER)).await));

    let register = client::register_request(SERVER, " Davide ", "first password").unwrap();
    send(&app, register).await.ok().unwrap();
    assert!(!client::registration_open(&send(&app, client::registration_request(SERVER)).await));

    let wrong = sign_in(&app, "davide", "not the password").await.unwrap_err();
    assert_eq!(wrong.status, 401);
    assert!(!wrong.unreachable && !wrong.code_required);

    // Two devices; a note written on one is read, with its history, on the other.
    let laptop = sign_in(&app, "DAVIDE", "first password").await.unwrap();
    let phone = sign_in(&app, "davide", "first password").await.unwrap();
    assert_eq!((laptop.username.as_str(), &laptop.master_key), ("davide", &phone.master_key));

    let (mut on_laptop, mut on_phone) = (replica(&laptop), replica(&phone));
    let fields = |text: &str| serde_json::json!({ "title": "Plan", "text": text }).as_object().unwrap().clone();
    let id = on_laptop.create("note", fields("one"), 1).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    on_laptop.update(&id, fields("two"), 2).unwrap();
    sync(&app, &laptop, &mut on_laptop).await;
    sync(&app, &phone, &mut on_phone).await;
    assert_eq!(on_phone.note(&id).unwrap().text, "two");

    let answer = send(&app, phone.history_request(&id)).await;
    let history = phone.history(&on_phone, &id, &answer).unwrap();
    let texts: Vec<&str> = history.iter().map(|version| version.note.as_ref().unwrap().text.as_str()).collect();
    assert_eq!(texts, ["two", "one"]);
    let what: Vec<&str> = history.iter().map(|version| version.what.as_str()).collect();
    assert_eq!(what, ["Changed text", "Created"]);

    // A new password: the old one stops working, the notes' key stays.
    let params = send(&app, laptop.password_params_request()).await;
    let refused = laptop.password_request("not the password", "second password", &params).unwrap();
    assert_eq!(send(&app, refused).await.ok().unwrap_err().status, 401);
    let change = laptop.password_request("first password", "second password", &params).unwrap();
    send(&app, change).await.ok().unwrap();
    assert!(sign_in(&app, "davide", "first password").await.is_err());
    assert_eq!(sign_in(&app, "davide", "second password").await.unwrap().master_key, laptop.master_key);

    // Two-step sign-in starts off, and its setup key passes the core's check.
    let answer = send(&app, laptop.account_request()).await;
    assert!(!laptop.two_step_on(&answer).unwrap());
    // The account page's count comes with it; an older server leaves it out.
    assert!(laptop.stored_items(&answer).unwrap().is_some());
    let params = send(&app, laptop.password_params_request()).await;
    let answer = send(&app, laptop.two_step_setup_request("second password", &params).unwrap()).await;
    laptop.two_step_setup(&answer).unwrap();

    // Signed out, the device is told so.
    send(&app, phone.logout_request()).await.ok().unwrap();
    let answer = send(&app, phone.sync_request(&mut on_phone).unwrap()).await;
    assert_eq!(phone.finish_sync(&mut on_phone, &answer).unwrap_err().status, 401);
}

#[tokio::test]
async fn a_large_account_moves_a_few_items_at_a_time() {
    let store = Store::in_memory(Registration::First).unwrap().with_page(Page { items: 2, bytes: usize::MAX });
    let app = mysync_server::router(Arc::new(store), &[]);
    send(&app, client::register_request(SERVER, "davide", "first password").unwrap()).await.ok().unwrap();
    let laptop = sign_in(&app, "davide", "first password").await.unwrap();
    let phone = sign_in(&app, "davide", "first password").await.unwrap();

    // As after a large import: seven notes, three to a request.
    let mut on_laptop = replica(&laptop);
    on_laptop.set_push_limit(PushLimit { changes: 3, bytes: usize::MAX });
    for n in 0..7 {
        on_laptop.create_note(&format!("Note {n}"), "text", &[], n).unwrap();
    }
    assert_eq!(sync(&app, &laptop, &mut on_laptop).await, 3);
    assert_eq!(on_laptop.unsent(), 0);

    // As on a new device: the same seven, two to an answer.
    let mut on_phone = replica(&phone);
    assert_eq!(sync(&app, &phone, &mut on_phone).await, 4);
    assert_eq!(on_phone.notes().len(), 7);
    // And nothing is fetched twice.
    assert_eq!(sync(&app, &phone, &mut on_phone).await, 1);
}
