//! The mysync server.
//!
//! It keeps accounts and an append-only store of encrypted items. It cannot
//! read anything it stores. Apps are separate and reach it over HTTPS from
//! wherever they are hosted, so the API answers cross-origin requests.

pub mod alerts;
pub mod limiter;
mod objects;
pub mod store;
mod sync_body;
pub mod totp;

use alerts::{plain, About, Alerts};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{header, Extensions, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use limiter::{Limiter, Rule, LOGIN_PER_ACCOUNT, PER_ACCOUNT, PER_ADDRESS};
use mysync_core::protocol::{LoginRequest, PasswordRequest, RegisterRequest, SyncRequest};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use store::{Store, StoreError};
use tower_http::cors::{AllowOrigin, CorsLayer};

pub use store::Registration;

/// The largest sync accepted, in bytes. Only a signed-in device gets to send one.
const MAX_BODY: usize = 64 * 1024 * 1024;
/// The largest of every other request: none of them carries more than a few keys.
const MAX_SMALL_BODY: usize = 64 * 1024;
/// The subject of the email about a sign-in.
const SIGN_IN: &str = "new sign-in";

#[derive(Clone)]
struct App {
    store: Arc<Store>,
    limiter: Arc<Limiter>,
    login_limiter: Arc<Limiter>,
    sync_bodies: Arc<sync_body::SyncBodies>,
    alerts: Option<Arc<Alerts>>,
    /// When it was last said that an account or the server is full.
    full: Arc<std::sync::Mutex<Option<Instant>>>,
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
    routes(
        App {
            store,
            limiter: Arc::default(),
            login_limiter: Arc::default(),
            sync_bodies: Arc::default(),
            alerts,
            full: Arc::default(),
        },
        origins,
    )
}

fn routes(app: App, origins: &[String]) -> Router {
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
        // A sync reads its own body, counted as it comes: see `sync_body`.
        .route("/v1/sync", post(sync))
        .route("/v1/items/{id}/revisions", get(revisions))
        .route(
            "/v1/objects/{hash}",
            get(objects::download).post(objects::upload).layer(DefaultBodyLimit::max(objects::LIMIT)),
        )
        .layer(DefaultBodyLimit::max(MAX_SMALL_BODY))
        .layer(cors)
        .with_state(app)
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
            StoreError::LoginLimited(wait) => {
                let seconds = wait.as_secs().max(1);
                let body = json!({ "error": "this account has signed in too often just now; try again in a minute" });
                let retry = [(header::RETRY_AFTER, seconds.to_string())];
                return (StatusCode::TOO_MANY_REQUESTS, retry, Json(body)).into_response();
            }
            StoreError::RegistrationClosed => {
                (StatusCode::FORBIDDEN, "this server does not accept new accounts".into())
            }
            StoreError::UsernameTaken => (StatusCode::CONFLICT, "this username is taken".into()),
            StoreError::StorageFull(message) => (StatusCode::INSUFFICIENT_STORAGE, message.into()),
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
    /// Counts a sign-in that is about to succeed, or says how long the
    /// account has to wait: it has signed in too often just now.
    fn limit_login(&self, username: &str) -> Option<std::time::Duration> {
        let keys = [(format!("login:{}", username.trim().to_lowercase()), LOGIN_PER_ACCOUNT)];
        self.login_limiter.admit(&keys, Instant::now()).err()
    }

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
        alerts.notify(About::Protection, "mysync: many failed sign-ins".into(), text);
    }

    /// Passes a result on, and where it is that a storage limit was reached
    /// says so, in the log and by email: the devices keep what they could
    /// not send and try again, so once an hour is enough.
    fn noting_full<T>(&self, user: i64, result: Result<T, StoreError>) -> Result<T, StoreError> {
        let Err(StoreError::StorageFull(_)) = &result else { return result };
        let now = Instant::now();
        let mut last = self.full.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if last.is_some_and(|at| now.duration_since(at) < std::time::Duration::from_secs(60 * 60)) {
            return result;
        }
        *last = Some(now);
        let username = self.store.account(user).map(|(name, _)| name).unwrap_or_default();
        eprintln!("a storage limit was reached (account {username}): see MYSYNC_ACCOUNT_QUOTA and MYSYNC_SERVER_QUOTA");
        if let Some(alerts) = &self.alerts {
            let text = format!(
                "Your mysync server refused to store more: a storage limit was reached.\n\n\
                 Account: {}\n\n\
                 Nothing is lost. The devices keep what they could not send and try again; it is stored \
                 once the limit (MYSYNC_ACCOUNT_QUOTA, MYSYNC_SERVER_QUOTA) is raised and the server restarted. \
                 If this goes on, it is reported again in an hour at the earliest.",
                plain(&username),
            );
            alerts.notify(About::Protection, "mysync: storage limit reached".into(), text);
        }
        result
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
        let about = if subject == SIGN_IN { About::SignIn } else { About::Protection };
        alerts.notify(about, format!("mysync: {subject}"), text);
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
    match app.guarded(&address, &request.username, || {
        app.store.login_permitted(&request, || app.limit_login(&request.username))
    }) {
        Ok(login) => {
            let what = match request.device.trim() {
                "" => "A device signed in to your mysync account.".to_string(),
                device => format!("A device signed in to your mysync account: {}.", plain(device)),
            };
            app.alert(SIGN_IN, &request.username, &what, &address, &headers);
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

#[derive(Deserialize)]
struct PasswordProofRequest {
    /// Left out by an app from before it was asked for; that app is told so.
    #[serde(default)]
    auth_key: String,
}

async fn totp_setup(
    State(app): State<App>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(request): Json<PasswordProofRequest>,
) -> ApiResult {
    let (user, username) = app.session(&headers)?;
    let address = client_address(&headers, &extensions);
    match app.guarded(&address, &username, || app.store.totp_setup(user, &request.auth_key)) {
        Ok((secret, uri)) => Ok(Json(json!({ "secret": secret, "uri": uri })).into_response()),
        Err(response) => Ok(response),
    }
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

/// The sign-in is checked first, then the body is read, counted against
/// what sync bodies may hold at once; it stays counted until the answer is
/// made, so those that wait for the store are bounded too.
async fn sync(State(app): State<App>, SignedIn(user): SignedIn, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let (bytes, _held) = match app.sync_bodies.read(user, &parts.headers, body).await {
        Ok(read) => read,
        Err(refused) => return refused.into_response(),
    };
    let Ok(request) = serde_json::from_slice::<SyncRequest>(&bytes) else {
        return sync_body::Refused::Invalid.into_response();
    };
    drop(bytes);
    match app.noting_full(user, app.store.sync(user, &request)) {
        Ok(response) => Json(response).into_response(),
        Err(error) => error.into_response(),
    }
}

#[derive(Default, Deserialize)]
struct RevisionQuery {
    before: Option<u64>,
}

async fn revisions(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<RevisionQuery>,
) -> ApiResult {
    let user = app.store.authenticate(token(&headers)?)?;
    let page = app.store.revisions(user, &id, query.before)?;
    // Old clients asked without a cursor and expect an array. Their answer is
    // now bounded too; current clients opt into pages by always sending one.
    if query.before.is_none() {
        return Ok(Json(page.revisions).into_response());
    }
    Ok(Json(page).into_response())
}
