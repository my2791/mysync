//! Bounds the memory that sync requests hold at once.
//!
//! A sync may be large (`MAX_BODY`), and the whole of it is in memory while
//! it is read, parsed and stored. One device sending one is fine; many at
//! once, from one stolen session or from several accounts, would otherwise
//! take as much memory as they cared to send. So every byte of a sync body
//! is counted as it arrives, against what its account and what all accounts
//! together may hold, and stays counted until the sync has been answered.
//!
//! Bytes are counted when they arrive, not when they are announced: a
//! request that says it will be large and then sends nothing holds nothing,
//! so nobody can keep others out without sending what fills the allowance.

use crate::MAX_BODY;
use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use http_body_util::BodyExt;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// What the sync bodies of one account may hold at once: one of the largest.
const ACCOUNT_BYTES: usize = MAX_BODY;
/// What those of all accounts together may: room for another account next
/// to one that uses all of its own. The requests as parsed, and the answers,
/// come on top; reckon with about three times this at the worst.
const SERVER_BYTES: usize = 96 * 1024 * 1024;
/// A body that sends nothing for this long is given up on.
const IDLE: Duration = Duration::from_secs(60);
/// And so is one that has not arrived whole after this long, however
/// steadily it trickles: its bytes would stay counted all that time. Enough
/// for the 4 MiB the apps send at a time at 3 kB/s.
const WHOLE: Duration = Duration::from_secs(30 * 60);
/// Accounts idle since are forgotten once this many have been seen.
const ACCOUNTS_KEPT: usize = 1024;

pub(crate) struct SyncBodies {
    account_bytes: usize,
    server: Arc<Semaphore>,
    accounts: Mutex<HashMap<i64, Arc<Semaphore>>>,
    idle: Duration,
    whole: Duration,
}

impl Default for SyncBodies {
    fn default() -> Self {
        Self::new(ACCOUNT_BYTES, SERVER_BYTES, IDLE, WHOLE)
    }
}

/// Why a sync body was not taken.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The account's other syncs hold too much just now (429).
    Account,
    /// All accounts together do (503).
    Server,
    /// Larger than any sync may be (413).
    TooLarge,
    /// It stopped arriving, or took too long (408).
    TooSlow,
    /// The connection broke, or what arrived is not a sync (400).
    Invalid,
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Refused::Account => (StatusCode::TOO_MANY_REQUESTS, "this account is sending too much at once; try again"),
            Refused::Server => (StatusCode::SERVICE_UNAVAILABLE, "the server is taking in too much at once; try again"),
            Refused::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "this is more than one sync may carry"),
            Refused::TooSlow => (StatusCode::REQUEST_TIMEOUT, "the sync took too long to arrive"),
            Refused::Invalid => (StatusCode::BAD_REQUEST, "this is not a sync request"),
        };
        let body = Json(json!({ "error": message }));
        if matches!(self, Refused::Account | Refused::Server) {
            return (status, [(header::RETRY_AFTER, "5")], body).into_response();
        }
        (status, body).into_response()
    }
}

/// The bytes of one sync body, counted until this is dropped.
pub(crate) struct Held {
    account: Arc<Semaphore>,
    server: Arc<Semaphore>,
    permits: Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)>,
}

impl Held {
    fn grow(&mut self, bytes: usize) -> Result<(), Refused> {
        let Ok(bytes) = u32::try_from(bytes) else { return Err(Refused::TooLarge) };
        if bytes == 0 {
            return Ok(());
        }
        let account = self.account.clone().try_acquire_many_owned(bytes).map_err(|_| Refused::Account)?;
        let server = self.server.clone().try_acquire_many_owned(bytes).map_err(|_| Refused::Server)?;
        match &mut self.permits {
            Some((held_account, held_server)) => {
                held_account.merge(account);
                held_server.merge(server);
            }
            none => *none = Some((account, server)),
        }
        Ok(())
    }
}

impl SyncBodies {
    pub(crate) fn new(account_bytes: usize, server_bytes: usize, idle: Duration, whole: Duration) -> Self {
        Self { account_bytes, server: Arc::new(Semaphore::new(server_bytes)), accounts: Mutex::default(), idle, whole }
    }

    fn hold(&self, user: i64) -> Held {
        let mut accounts = self.accounts.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if accounts.len() >= ACCOUNTS_KEPT && !accounts.contains_key(&user) {
            // Whoever holds nothing and is not being read from has nothing to keep.
            accounts.retain(|_, account| Arc::strong_count(account) > 1);
        }
        let account = accounts.entry(user).or_insert_with(|| Arc::new(Semaphore::new(self.account_bytes))).clone();
        Held { account, server: self.server.clone(), permits: None }
    }

    /// Reads the body of a sync from `user`. What comes back with it keeps
    /// its bytes counted: hold on to it until the sync is answered.
    pub(crate) async fn read(
        &self,
        user: i64,
        headers: &HeaderMap,
        mut body: Body,
    ) -> Result<(Vec<u8>, Held), Refused> {
        let mut held = self.hold(user);
        // What announces itself as too much is turned away before it is sent.
        if let Some(announced) = announced_length(headers) {
            if announced > MAX_BODY {
                return Err(Refused::TooLarge);
            }
            if announced > held.account.available_permits() {
                return Err(Refused::Account);
            }
            if announced > held.server.available_permits() {
                return Err(Refused::Server);
            }
        }
        let deadline = Instant::now() + self.whole;
        let mut bytes = Vec::new();
        loop {
            let wait = self.idle.min(deadline.saturating_duration_since(Instant::now()));
            let frame = match tokio::time::timeout(wait, body.frame()).await {
                Err(_) => return Err(Refused::TooSlow),
                Ok(None) => return Ok((bytes, held)),
                Ok(Some(Err(_))) => return Err(Refused::Invalid),
                Ok(Some(Ok(frame))) => frame,
            };
            let Ok(data) = frame.into_data() else { continue };
            if bytes.len() + data.len() > MAX_BODY {
                return Err(Refused::TooLarge);
            }
            held.grow(data.len())?;
            bytes.extend_from_slice(&data);
        }
    }
}

/// The length a request says its body has, if it says so once and plainly.
fn announced_length(headers: &HeaderMap) -> Option<usize> {
    let mut lengths = headers.get_all(header::CONTENT_LENGTH).iter();
    let length = lengths.next()?.to_str().ok()?.parse().ok()?;
    lengths.next().is_none().then_some(length)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bodies(account: usize, server: usize) -> SyncBodies {
        SyncBodies::new(account, server, Duration::from_secs(5), Duration::from_secs(5))
    }

    #[tokio::test]
    async fn bytes_are_counted_per_account_and_for_all_until_let_go() {
        let bodies = bodies(10, 15);
        let none = HeaderMap::new();
        let (first, held) = bodies.read(1, &none, Body::from(vec![1; 10])).await.unwrap();
        assert_eq!(first, vec![1; 10]);
        // The account is full; another account still has what is left for all.
        assert_eq!(bodies.read(1, &none, Body::from(vec![1; 1])).await.err(), Some(Refused::Account));
        let (_, other) = bodies.read(2, &none, Body::from(vec![2; 5])).await.unwrap();
        assert_eq!(bodies.read(3, &none, Body::from(vec![3; 1])).await.err(), Some(Refused::Server));
        // An empty body costs nothing and is always taken.
        assert!(bodies.read(3, &none, Body::empty()).await.is_ok());
        drop(other);
        assert!(bodies.read(3, &none, Body::from(vec![3; 5])).await.is_ok());
        drop(held);
        assert!(bodies.read(1, &none, Body::from(vec![1; 10])).await.is_ok());
        // What was refused part-way gave back what it had taken.
        assert_eq!(bodies.read(1, &none, Body::from(vec![1; 11])).await.err(), Some(Refused::Account));
        assert!(bodies.read(1, &none, Body::from(vec![1; 10])).await.is_ok());
    }

    #[tokio::test]
    async fn what_announces_itself_as_too_much_is_not_read() {
        let bodies = bodies(10, 15);
        let announcing = |length: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_LENGTH, length.parse().unwrap());
            headers
        };
        let body = || Body::from(vec![1; 4]);
        assert_eq!(bodies.read(1, &announcing("11"), body()).await.err(), Some(Refused::Account));
        assert_eq!(
            bodies.read(1, &announcing(&(MAX_BODY + 1).to_string()), body()).await.err(),
            Some(Refused::TooLarge)
        );
        // An announcement holds nothing by itself, and one that cannot be
        // read is not believed: the bytes are counted as they come.
        assert!(bodies.read(1, &announcing("10"), body()).await.is_ok());
        assert!(bodies.read(1, &announcing("many"), body()).await.is_ok());
        let _held = bodies.read(2, &announcing("4"), Body::from(vec![2; 10])).await.unwrap();
        assert_eq!(bodies.read(1, &announcing("6"), body()).await.err(), Some(Refused::Server));
    }

    #[test]
    fn accounts_that_hold_nothing_are_forgotten() {
        let bodies = bodies(10, 15);
        let kept = bodies.hold(-1);
        for user in 0..2 * ACCOUNTS_KEPT as i64 {
            bodies.hold(user);
        }
        let accounts = bodies.accounts.lock().unwrap();
        assert!(accounts.len() <= ACCOUNTS_KEPT && accounts.contains_key(&-1));
        drop(kept);
    }

    use crate::store::{Registration, Store};
    use crate::App;
    use axum::http::Request;
    use mysync_core::crypto::{self, KdfParams};
    use mysync_core::protocol::{LoginRequest, RegisterRequest};
    use tower::ServiceExt;

    /// The server with other allowances than the usual, and a session on it.
    fn server(bodies: SyncBodies) -> (axum::Router, Arc<SyncBodies>, String) {
        let store = Store::in_memory(Registration::Open).unwrap();
        let (username, auth_key) = ("ada".to_string(), crypto::encode(&[1; 32]));
        let kdf = KdfParams::with_salt(b"0123456789abcdef");
        let register = RegisterRequest {
            username: username.clone(),
            kdf,
            auth_key: auth_key.clone(),
            wrapped_master_key: "w".into(),
        };
        store.register(&register).unwrap();
        let token = store.login(&LoginRequest { username, auth_key, totp: None, device: String::new() }).unwrap().token;
        let bodies = Arc::new(bodies);
        let app = App {
            store: Arc::new(store),
            limiter: Arc::default(),
            login_limiter: Arc::default(),
            uploads: Arc::default(),
            sync_bodies: bodies.clone(),
            alerts: None,
            seen: Arc::default(),
            full: Arc::default(),
        };
        (crate::routes(app, &[]), bodies, token)
    }

    async fn sync(app: &axum::Router, token: Option<&str>, body: String) -> (StatusCode, bool) {
        let mut request = Request::builder().method("POST").uri("/v1/sync");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let response = app.clone().oneshot(request.body(Body::from(body)).unwrap()).await.unwrap();
        (response.status(), response.headers().contains_key(header::RETRY_AFTER))
    }

    #[tokio::test]
    async fn a_sync_is_refused_while_its_account_holds_too_much() {
        let (app, bodies, token) = server(bodies(2000, 3000));
        let change = |bytes: usize| {
            let blob = crypto::encode(&vec![7; bytes]);
            json!({ "since": 0, "changes": [{ "id": "a", "base_rev": 0, "deleted": false, "blob": blob }] }).to_string()
        };
        assert_eq!(sync(&app, Some(&token), change(100)).await, (StatusCode::OK, false));
        // Too much for the account at once: said so, with when to try again.
        assert_eq!(sync(&app, Some(&token), change(3000)).await, (StatusCode::TOO_MANY_REQUESTS, true));
        // Nobody who is not signed in gets a body read, or counted.
        assert_eq!(sync(&app, None, change(100)).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(sync(&app, Some(&token), "not a sync".into()).await.0, StatusCode::BAD_REQUEST);
        // Whatever was refused or answered holds nothing afterwards.
        assert_eq!(bodies.server.available_permits(), 3000);
        assert_eq!(sync(&app, Some(&token), change(100)).await.0, StatusCode::OK);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_body_that_stops_arriving_is_given_up_on() {
        use std::io::{Read, Write};
        let stalls = SyncBodies::new(2000, 3000, Duration::from_millis(300), Duration::from_secs(60));
        let (app, bodies, token) = server(stalls);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });

        let answer = tokio::task::spawn_blocking(move || {
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            // A thousand bytes are promised and ten are sent.
            let head = format!(
                "POST /v1/sync HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {token}\r\ncontent-length: 1000\r\n\r\n"
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(b"{\"since\":0").unwrap();
            let mut answer = [0; 12];
            stream.read_exact(&mut answer).unwrap();
            String::from_utf8_lossy(&answer).into_owned()
        })
        .await
        .unwrap();
        assert_eq!(answer, "HTTP/1.1 408");
        assert_eq!(bodies.server.available_permits(), 3000);
    }
}
