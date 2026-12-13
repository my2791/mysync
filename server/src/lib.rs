//! The mysync server.
//!
//! It keeps accounts and an append-only store of encrypted items. It cannot
//! read anything it stores. Apps are separate and reach it over HTTPS from
//! wherever they are hosted, so the API answers cross-origin requests.

pub mod alerts;
pub mod limiter;
mod objects;
pub mod store;
pub mod totp;

use alerts::{plain, Alerts};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequest, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{header, Extensions, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use limiter::{Limiter, Rule, PER_ACCOUNT, PER_ADDRESS};
use mysync_core::protocol::{LoginRequest, PasswordRequest, RegisterRequest, SyncRequest};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{Store, StoreError};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tower_http::cors::{AllowOrigin, CorsLayer};

pub use store::Registration;

/// The largest sync accepted, in bytes. Only a signed-in device gets to send one.
const MAX_BODY: usize = 64 * 1024 * 1024;
/// The largest of every other request: none of them carries more than a few keys.
const MAX_SMALL_BODY: usize = 64 * 1024;
/// At most one maximum-sized sync body may be resident for one account. The
/// global allowance leaves another 32 MiB for other accounts, so one account
/// cannot take every body permit.
const SYNC_ACCOUNT_BODY_BUDGET: usize = MAX_BODY;
const SYNC_GLOBAL_BODY_BUDGET: usize = 96 * 1024 * 1024;
/// A client has this long to deliver a sync body after taking its permits.
const SYNC_BODY_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone)]
struct App {
    store: Arc<Store>,
    limiter: Arc<Limiter>,
    sync_bodies: Arc<SyncBodyBudget>,
    alerts: Option<Arc<Alerts>>,
}

/// `origins` lists the web origins allowed to use the API from a browser
/// (such as `https://notes.example.org`); empty means any. Sessions are sent
/// in a header, never in a cookie, so another site cannot ride on one.
pub fn router(store: Arc<Store>, origins: &[String]) -> Router {
    router_with_alerts(store, origins, None)
}

/// The same, with emails about sign-ins and changes to an account's
/// protection sent through `alerts`.
pub fn router_with_alerts(store: Arc<Store>, origins: &[String], alerts: Option<Arc<Alerts>>) -> Router {
    let allowed = if origins.is_empty() {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()))
    };
    let cors = CorsLayer::new()
        .allow_origin(allowed)
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
        .max_age(std::time::Duration::from_secs(86400));
    Router::new()
        .route("/", get(|| async { "mysync server" }))
        .route("/v1/health", get(health))
        .route("/v1/info", get(info))
        .route("/v1/register", post(register))
        .route("/v1/auth/params", get(auth_params))
        .route("/v1/login", post(login))
        .route("/v1/logout", post(logout))
        .route("/v1/logout/others", post(logout_others))
        .route("/v1/sessions", get(sessions))
        .route("/v1/sessions/{id}/end", post(end_session))
        .route("/v1/account", get(account))
        .route("/v1/password", post(password))
        .route("/v1/totp/setup", post(totp_setup))
        .route("/v1/totp/enable", post(totp_enable))
        .route("/v1/totp/disable", post(totp_disable))
        .route("/v1/sync", post(sync).layer(DefaultBodyLimit::max(MAX_BODY)))
        .route("/v1/items/{id}/revisions", get(revisions))
        .route(
            "/v1/objects/{hash}",
            get(objects::download).post(objects::upload).layer(DefaultBodyLimit::max(objects::LIMIT)),
        )
        .layer(DefaultBodyLimit::max(MAX_SMALL_BODY))
        .layer(cors)
        .with_state(App { store, limiter: Arc::default(), sync_bodies: Arc::default(), alerts })
}

impl IntoResponse for StoreError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            StoreError::Invalid(what) => (StatusCode::BAD_REQUEST, what.to_string()),
            StoreError::Unauthorized => {
                (StatusCode::UNAUTHORIZED, "not signed in, or wrong username or password".into())
            }
            StoreError::CodeRequired => {
                let body = json!({ "error": "the code from your authenticator app is needed", "code_required": true });
                return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
            }
            StoreError::WrongCode => {
                let body = json!({ "error": "that code is not right, or was used already", "wrong_code": true });
                return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
            }
            StoreError::RegistrationClosed => {
                (StatusCode::FORBIDDEN, "this server does not accept new accounts".into())
            }
            StoreError::UsernameTaken => (StatusCode::CONFLICT, "this username is taken".into()),
            StoreError::Internal(detail) => {
                eprintln!("internal error: {detail}");
                (StatusCode::INTERNAL_SERVER_ERROR, "server error".into())
            }
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

type ApiResult = Result<Response, StoreError>;

fn token(headers: &HeaderMap) -> Result<&str, StoreError> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StoreError::Unauthorized)
}

/// The address a request comes from. Behind a reverse proxy on the same
/// machine every connection comes from the machine itself; then the proxy's
/// word (the last entry of X-Forwarded-For) is taken, and only then.
fn client_address(headers: &HeaderMap, extensions: &Extensions) -> String {
    let Some(ConnectInfo(peer)) = extensions.get::<ConnectInfo<SocketAddr>>() else {
        return "unknown".into();
    };
    if peer.ip().is_loopback() {
        let forwarded = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').next());
        if let Some(address) = forwarded.map(str::trim).filter(|a| !a.is_empty() && a.len() <= 64) {
            return address.to_string();
        }
    }
    peer.ip().to_string()
}

impl App {
    /// Runs a check of a password or a code. Wrong answers are counted, per
    /// address and per account, and too many of them close the door for a while.
    fn guarded<T>(
        &self,
        address: &str,
        username: &str,
        check: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, Response> {
        let keys: [(String, Rule); 2] = [
            (format!("address:{address}"), PER_ADDRESS),
            (format!("account:{}", username.trim().to_lowercase()), PER_ACCOUNT),
        ];
        if let Some(wait) = self.limiter.blocked(&keys, Instant::now()) {
            let minutes = wait.as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            let body = json!({ "error": format!("too many failed attempts; try again in {minutes} {unit}") });
            let retry = [(header::RETRY_AFTER, wait.as_secs().max(1).to_string())];
            return Err((StatusCode::TOO_MANY_REQUESTS, retry, Json(body)).into_response());
        }
        check().map_err(|error| {
            if matches!(error, StoreError::Unauthorized | StoreError::WrongCode) {
                let now = Instant::now();
                self.limiter.failed(&keys, now);
                if let Some(wait) = self.limiter.blocked(&keys, now) {
                    self.alert_burst(address, username, wait, now);
                }
            }
            error.into_response()
        })
    }

    /// Says that the door has just closed after too many wrong answers.
    fn alert_burst(&self, address: &str, username: &str, wait: std::time::Duration, now: Instant) {
        let Some(alerts) = self.alerts.as_ref().filter(|alerts| alerts.burst_due(now)) else {
            return;
        };
        let minutes = wait.as_secs().div_ceil(60).max(1);
        let text = format!(
            "Too many wrong passwords or codes were given to your mysync server.\n\n\
             Last account tried: {}\nLast address: {}\n\n\
             Further attempts are refused for {minutes} min. Nothing was let in. \
             If this goes on, it is reported again in an hour at the earliest.",
            plain(username),
            plain(address),
        );
        alerts.notify("mysync: many failed sign-ins".into(), text);
    }

    /// Emails that something about an account's protection changed.
    fn alert(&self, subject: &str, username: &str, what: &str, address: &str, headers: &HeaderMap) {
        let Some(alerts) = &self.alerts else { return };
        let browser = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let text = format!(
            "{what}\n\nAccount: {}\nAddress: {}\nApp or browser: {}\n\n\
             If this was not you, change the password and choose \"Sign out everywhere else\" on the account page.",
            plain(username),
            plain(address),
            plain(browser),
        );
        alerts.notify(format!("mysync: {subject}"), text);
    }

    /// The signed-in account: its id and name.
    fn session(&self, headers: &HeaderMap) -> Result<(i64, String), StoreError> {
        let user = self.store.authenticate(token(headers)?)?;
        Ok((user, self.store.account(user)?.0))
    }
}

async fn health() -> &'static str {
    "ok"
}

async fn info(State(app): State<App>) -> ApiResult {
    let body = json!({ "version": env!("CARGO_PKG_VERSION"), "registration_open": app.store.registration_open()? });
    Ok(Json(body).into_response())
}

async fn register(State(app): State<App>, Json(request): Json<RegisterRequest>) -> ApiResult {
    app.store.register(&request)?;
    Ok(Json(json!({})).into_response())
}

#[derive(Deserialize)]
struct ParamsQuery {
    username: String,
}

async fn auth_params(State(app): State<App>, Query(query): Query<ParamsQuery>) -> ApiResult {
    Ok(Json(app.store.kdf_params(&query.username)?).into_response())
}

async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(request): Json<LoginRequest>,
) -> Response {
    let address = client_address(&headers, &extensions);
    match app.guarded(&address, &request.username, || app.store.login(&request)) {
        Ok(login) => {
            let what = match request.device.trim() {
                "" => "A device signed in to your mysync account.".to_string(),
                device => format!("A device signed in to your mysync account: {}.", plain(device)),
            };
            app.alert("new sign-in", &request.username, &what, &address, &headers);
            Json(login).into_response()
        }
        Err(response) => response,
    }
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    app.store.logout(token(&headers)?)?;
    Ok(Json(json!({})).into_response())
}

/// "Sign out everywhere else": for a device that is lost, or a browser that
/// was left signed in.
async fn logout_others(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    let (user, _) = app.session(&headers)?;
    app.store.logout_others(user, token(&headers)?)?;
    Ok(Json(json!({})).into_response())
}

#[derive(Deserialize)]
struct SessionsQuery {
    /// What the device that asks calls itself; kept if it has no name yet.
    #[serde(default)]
    device: String,
}

/// The account's sign-ins, the one that asks first.
async fn sessions(State(app): State<App>, headers: HeaderMap, Query(query): Query<SessionsQuery>) -> ApiResult {
    let (user, _) = app.session(&headers)?;
    let sessions = app.store.sessions(user, token(&headers)?, &query.device)?;
    Ok(Json(json!({ "sessions": sessions })).into_response())
}

/// Ends one other sign-in, for a device that is lost or no longer used.
async fn end_session(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>) -> ApiResult {
    let (user, _) = app.session(&headers)?;
    app.store.end_session(user, token(&headers)?, &id)?;
    Ok(Json(json!({})).into_response())
}

async fn account(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    let (user, username) = app.session(&headers)?;
    let two_step = app.store.account(user)?.1;
    let items = app.store.item_count(user)?;
    Ok(Json(json!({ "username": username, "two_step": two_step, "items": items })).into_response())
}

async fn password(
    State(app): State<App>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(request): Json<PasswordRequest>,
) -> ApiResult {
    let (user, username) = app.session(&headers)?;
    let address = client_address(&headers, &extensions);
    let token = token(&headers)?;
    match app.guarded(&address, &username, || app.store.change_password(user, token, &request)) {
        Ok(()) => {
            app.alert(
                "password changed",
                &username,
                "The password of your mysync account was changed.",
                &address,
                &headers,
            );
            Ok(Json(json!({})).into_response())
        }
        Err(response) => Ok(response),
    }
}

async fn totp_setup(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    let (user, _) = app.session(&headers)?;
    let (secret, uri) = app.store.totp_setup(user)?;
    Ok(Json(json!({ "secret": secret, "uri": uri })).into_response())
}

#[derive(Deserialize)]
struct CodeRequest {
    code: String,
}

async fn totp_enable(
    State(app): State<App>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(request): Json<CodeRequest>,
) -> ApiResult {
    let (user, username) = app.session(&headers)?;
    let address = client_address(&headers, &extensions);
    match app.guarded(&address, &username, || app.store.totp_enable(user, &request.code)) {
        Ok(()) => {
            app.alert(
                "two-step sign-in turned on",
                &username,
                "Two-step sign-in was turned on for your mysync account.",
                &address,
                &headers,
            );
            Ok(Json(json!({})).into_response())
        }
        Err(response) => Ok(response),
    }
}

async fn totp_disable(
    State(app): State<App>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(request): Json<CodeRequest>,
) -> ApiResult {
    let (user, username) = app.session(&headers)?;
    let address = client_address(&headers, &extensions);
    match app.guarded(&address, &username, || app.store.totp_disable(user, &request.code)) {
        Ok(()) => {
            app.alert(
                "two-step sign-in turned off",
                &username,
                "Two-step sign-in was turned off for your mysync account.",
                &address,
                &headers,
            );
            Ok(Json(json!({})).into_response())
        }
        Err(response) => Ok(response),
    }
}

/// The account a request is signed in to. Looked up before the body is
/// read, so that nobody else can make the server take in a large one.
struct SignedIn(i64);

impl FromRequestParts<App> for SignedIn {
    type Rejection = StoreError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, StoreError> {
        Ok(SignedIn(app.store.authenticate(token(&parts.headers)?)?))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SyncBodyCapacity {
    Account,
    Global,
}

struct SyncBodyBudget {
    global: Arc<Semaphore>,
    accounts: Mutex<HashMap<i64, Arc<Semaphore>>>,
}

impl Default for SyncBodyBudget {
    fn default() -> Self {
        Self {
            global: Arc::new(Semaphore::new(SYNC_GLOBAL_BODY_BUDGET)),
            accounts: Mutex::new(HashMap::new()),
        }
    }
}

impl SyncBodyBudget {
    fn reserve(
        &self,
        user: i64,
        bytes: u32,
    ) -> Result<(OwnedSemaphorePermit, OwnedSemaphorePermit), SyncBodyCapacity> {
        let account = self
            .accounts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(user)
            .or_insert_with(|| Arc::new(Semaphore::new(SYNC_ACCOUNT_BODY_BUDGET)))
            .clone();
        let account = account.try_acquire_many_owned(bytes).map_err(|_| SyncBodyCapacity::Account)?;
        let global = self
            .global
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| SyncBodyCapacity::Global)?;
        Ok((account, global))
    }
}

/// Trust a declared length only when framing is unambiguous. A chunked,
/// missing, repeated, malformed, or oversized length reserves the full body
/// allowance before any bytes are read.
fn sync_body_weight(headers: &HeaderMap) -> u32 {
    let full = MAX_BODY as u32;
    if headers.contains_key(header::TRANSFER_ENCODING) {
        return full;
    }
    let mut lengths = headers.get_all(header::CONTENT_LENGTH).iter();
    let Some(length) = lengths.next() else { return full };
    if lengths.next().is_some() {
        return full;
    }
    length
        .to_str()
        .ok()
        .and_then(|length| length.parse::<usize>().ok())
        .filter(|length| *length <= MAX_BODY)
        .map_or(full, |length| length.max(1) as u32)
}

/// Authenticates and reserves aggregate capacity before `SyncRequestBody`
/// can materialize attacker-controlled strings.
struct SyncBodyPermit {
    user: i64,
    _account: OwnedSemaphorePermit,
    _global: OwnedSemaphorePermit,
}

impl FromRequestParts<App> for SyncBodyPermit {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Response> {
        let user = app
            .store
            .authenticate(token(&parts.headers).map_err(|error| error.into_response())?)
            .map_err(|error| error.into_response())?;
        let bytes = sync_body_weight(&parts.headers);
        match app.sync_bodies.reserve(user, bytes) {
            Ok((_account, _global)) => Ok(Self { user, _account, _global }),
            Err(capacity) => {
                let (status, message) = match capacity {
                    SyncBodyCapacity::Account => {
                        (StatusCode::TOO_MANY_REQUESTS, "too many sync request bodies for this account")
                    }
                    SyncBodyCapacity::Global => {
                        (StatusCode::SERVICE_UNAVAILABLE, "the server is busy with sync request bodies")
                    }
                };
                let retry = [(header::RETRY_AFTER, "1")];
                Err((status, retry, Json(json!({ "error": message }))).into_response())
            }
        }
    }
}

struct SyncRequestBody(SyncRequest);

impl FromRequest<App> for SyncRequestBody {
    type Rejection = Response;

    async fn from_request(request: Request, app: &App) -> Result<Self, Response> {
        match tokio::time::timeout(SYNC_BODY_TIMEOUT, Json::<SyncRequest>::from_request(request, app)).await {
            Ok(Ok(Json(request))) => Ok(Self(request)),
            Ok(Err(rejection)) => Err(rejection.into_response()),
            Err(_) => Err((
                StatusCode::REQUEST_TIMEOUT,
                Json(json!({ "error": "the sync request body took too long" })),
            )
                .into_response()),
        }
    }
}

async fn sync(
    State(app): State<App>,
    permit: SyncBodyPermit,
    SyncRequestBody(request): SyncRequestBody,
) -> ApiResult {
    let user = permit.user;
    Ok(Json(app.store.sync(user, &request)?).into_response())
}

async fn revisions(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>) -> ApiResult {
    let user = app.store.authenticate(token(&headers)?)?;
    Ok(Json(app.store.revisions(user, &id)?).into_response())
}

#[cfg(test)]
mod sync_body_tests {
    use super::*;

    #[test]
    fn ambiguous_lengths_reserve_the_full_allowance() {
        let mut headers = HeaderMap::new();
        assert_eq!(sync_body_weight(&headers), MAX_BODY as u32);

        headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("4096"));
        assert_eq!(sync_body_weight(&headers), 4096);

        headers.append(header::CONTENT_LENGTH, HeaderValue::from_static("4096"));
        assert_eq!(sync_body_weight(&headers), MAX_BODY as u32);

        headers.clear();
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("not-a-number"));
        assert_eq!(sync_body_weight(&headers), MAX_BODY as u32);

        headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("67108865"));
        assert_eq!(sync_body_weight(&headers), MAX_BODY as u32);

        headers.insert(header::TRANSFER_ENCODING, HeaderValue::from_static("chunked"));
        assert_eq!(sync_body_weight(&headers), MAX_BODY as u32);
    }

    #[test]
    fn account_and_global_body_budgets_are_independent() {
        let budget = SyncBodyBudget::default();
        let first = budget.reserve(1, SYNC_ACCOUNT_BODY_BUDGET as u32).unwrap();
        assert!(matches!(budget.reserve(1, 1), Err(SyncBodyCapacity::Account)));

        let second = budget.reserve(2, (SYNC_GLOBAL_BODY_BUDGET - SYNC_ACCOUNT_BODY_BUDGET) as u32).unwrap();
        assert!(matches!(budget.reserve(3, 1), Err(SyncBodyCapacity::Global)));

        drop(second);
        assert!(budget.reserve(3, 1).is_ok());
        drop(first);
    }
}
