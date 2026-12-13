//! A backup must stand on its own before any surviving device can repair it.

use axum::body::Body;
use axum::http::Request;
use axum::Router;
use http_body_util::BodyExt;
use mysync_core::client::{self, Session, SignIn};
use mysync_core::merge::Fields;
use mysync_core::protocol::Revision;
use mysync_core::{crypto, Replica, SyncOutcome};
use mysync_server::store::{Page, Registration, Store};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tower::ServiceExt;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn server(path: &Path, registration: Registration) -> Router {
    let page = Page { items: 2, bytes: usize::MAX };
    let store = Store::open(path, registration).unwrap().with_page(page);
    mysync_server::router(Arc::new(store), &[])
}

// Pass the real client's requests through the HTTP router without a listening socket.
async fn send(app: &Router, request: client::Request) -> client::Response {
    let mut http = Request::builder().method(request.method).uri(request.url);
    http = http.header("content-type", "application/json");
    if let Some(token) = request.token {
        http = http.header("authorization", format!("Bearer {token}"));
    }
    let request = http.body(Body::from(request.body.unwrap_or_default())).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    assert_eq!(status, 200, "{body}");
    client::Response { status, body }
}

struct Device {
    session: Session,
    replica: Replica,
}

impl Device {
    async fn login(app: &Router, user: &str, password: &str, name: &str) -> Self {
        let mut sign_in = SignIn::new("", user, name);
        let params = send(app, sign_in.params_request()).await;
        let login = sign_in.login_request(password, "", &params).unwrap();
        let session = sign_in.session(&send(app, login).await).unwrap();
        let replica = Replica::new(crypto::decode_key(&session.master_key).unwrap());
        Self { session, replica }
    }

    async fn sync(&mut self, app: &Router) -> SyncOutcome {
        let mut result = SyncOutcome::default();
        for _ in 0..20 {
            let request = self.session.sync_request(&mut self.replica).unwrap();
            let response = send(app, request).await;
            let round = self.session.finish_sync(&mut self.replica, &response).unwrap();
            assert!(round.unreadable.is_empty() && round.refused.is_empty(), "{round:?}");
            result.server_rolled_back |= round.server_rolled_back;
            result.conflicts.extend(round.conflicts);
            if !round.more {
                assert_eq!(self.replica.unsent(), 0);
                return result;
            }
        }
        panic!("sync did not converge");
    }

    async fn history(&self, app: &Router, id: &str) -> Vec<Revision> {
        // As the apps do it: page after page, then joined.
        let mut request = Some(self.session.history_request(id));
        let mut pages = Vec::new();
        while let Some(next) = request.take() {
            let answer = send(app, next).await;
            request = self.session.next_history_request(id, &answer).unwrap();
            pages.push(answer);
        }
        self.session.combine_revision_pages(&pages).unwrap().revision_page().unwrap().revisions
    }

    fn note(&mut self, text: &str) -> String {
        self.replica.create("note", fields(text), 1).unwrap()
    }

    fn check(&self, id: &str, text: &str) {
        assert_eq!(self.replica.get(id).unwrap().content.fields, fields(text));
    }
}

fn fields(text: &str) -> Fields {
    json!({ "text": text }).as_object().unwrap().clone()
}

#[tokio::test]
async fn encrypted_backup_restores_history_then_recovers_edits_from_surviving_devices() {
    let root = std::env::temp_dir().join(format!("mysync-recovery-{}", crypto::new_id().unwrap()));
    fs::create_dir(&root).unwrap();
    let dir = Scratch(root);
    let source = dir.0.join("live.sqlite");
    let backup = dir.0.join("backup.sqlite");
    let live = server(&source, Registration::Open);
    let alice = "alice synthetic password";
    let bob = "bob synthetic password";
    for (user, password) in [("alice", alice), ("bob", bob)] {
        send(&live, client::register_request("", user, password).unwrap()).await;
    }
    let mut laptop = Device::login(&live, "alice", alice, "laptop").await;
    let mut phone = Device::login(&live, "alice", alice, "phone").await;
    let mut other = Device::login(&live, "bob", bob, "tablet").await;
    let private = other.note("Bob only");
    other.sync(&live).await;

    let note = laptop.note("shopping: milk");
    let gone = laptop.note("deleted before backup");
    laptop.sync(&live).await;
    phone.sync(&live).await;
    laptop.replica.update(&note, fields("shopping: milk, eggs"), 2).unwrap();
    phone.replica.update(&note, fields("shopping: bread"), 3).unwrap();
    laptop.sync(&live).await;
    let conflict = phone.sync(&live).await;
    assert_eq!(conflict.conflicts.len(), 1);
    let copy = &conflict.conflicts[0].copy_id;
    laptop.replica.delete(&gone, 4).unwrap();
    laptop.sync(&live).await;
    phone.sync(&live).await;

    // Leave the source open in WAL mode while a separate process takes the snapshot.
    let status = Command::new(env!("CARGO_BIN_EXE_mysync"))
        .env_clear()
        .env("MYSYNC_DATA", &source)
        .arg("backup")
        .arg(&backup)
        .status()
        .unwrap();
    assert!(status.success());
    let later = laptop.note("accepted after backup");
    laptop.sync(&live).await;
    let pending = phone.note("still offline");
    drop(live);

    // Only the snapshot crosses into the recovery directory. No WAL or client cache.
    let recovery = dir.0.join("restore");
    fs::create_dir(&recovery).unwrap();
    let data = recovery.join("mysync.sqlite");
    fs::copy(backup, &data).unwrap();
    let restored = server(&data, Registration::Closed);
    let mut fresh = Device::login(&restored, "alice", alice, "new tablet").await;
    fresh.sync(&restored).await;
    assert_eq!(fresh.replica.list().len(), 2);
    fresh.check(&note, "shopping: milk, eggs");
    fresh.check(copy, "shopping: bread");
    assert_eq!(fresh.replica.get(copy).unwrap().content.conflict_of.as_ref(), Some(&note));
    assert!(fresh.replica.get(&gone).is_none());
    assert!(fresh.history(&restored, &later).await.is_empty());
    assert!(fresh.history(&restored, &private).await.is_empty());

    let mut second = Device::login(&restored, "bob", bob, "new phone").await;
    second.sync(&restored).await;
    assert_eq!(second.replica.list().len(), 1);
    second.check(&private, "Bob only");
    assert!(second.history(&restored, &note).await.is_empty());

    let versions = fresh.history(&restored, &note).await;
    assert_eq!(versions.len(), 2);
    assert!(versions[0].rev > versions[1].rev);
    let current = fresh.replica.decrypt(&note, &versions[0].blob).unwrap();
    let original = fresh.replica.decrypt(&note, &versions[1].blob).unwrap();
    assert_eq!(current.fields, fields("shopping: milk, eggs"));
    assert_eq!(original.fields, fields("shopping: milk"));
    let deleted = fresh.history(&restored, &gone).await;
    assert_eq!(deleted.len(), 2);
    assert!(deleted[0].deleted && !deleted[1].deleted);
    let key = crypto::decode_key(&fresh.session.master_key).unwrap();
    let proof = crypto::open_text(&key, gone.as_bytes(), &deleted[0].blob).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&proof).unwrap(), json!({"deleted": true, "version": 2}));
    let prior = fresh.replica.decrypt(&gone, &deleted[1].blob).unwrap();
    assert_eq!(prior.fields, fields("deleted before backup"));

    // Recover an old version as a new note. This brings the server back to the
    // laptop's cursor, so only a different epoch can reveal the lost write.
    let saved = fresh.replica.create("note", original.fields, 5).unwrap();
    fresh.sync(&restored).await;
    assert!(laptop.sync(&restored).await.server_rolled_back);
    assert!(phone.sync(&restored).await.server_rolled_back);
    for device in [&mut fresh, &mut laptop, &mut phone] {
        assert!(!device.sync(&restored).await.server_rolled_back);
        assert_eq!(device.replica.list().len(), 5);
        device.check(&note, "shopping: milk, eggs");
        device.check(copy, "shopping: bread");
        device.check(&saved, "shopping: milk");
        device.check(&later, "accepted after backup");
        device.check(&pending, "still offline");
        assert!(device.replica.get(&gone).is_none());
    }
}
