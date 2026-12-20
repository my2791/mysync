//! Talking to the server, without doing the talking.
//!
//! This says what to send and reads what comes back; each app only carries a
//! [`Request`] to the server and brings back the [`Response`], with whatever
//! its platform offers for that. What an account is, how signing in goes and
//! what an error means is then the same in every app.

use crate::contacts::{self, Contact};
use crate::crypto::{self, KdfParams};
use crate::notes::Note;
use crate::protocol::{
    LoginRequest, LoginResponse, PasswordRequest, RegisterRequest, Revision, RevisionPage, SessionEntry, SyncResponse,
};
use crate::vault::{self, Login};
use crate::{Replica, SyncOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    /// Goes in the `Authorization` header, after `Bearer `.
    pub token: Option<String>,
    /// JSON, to send as `application/json`.
    pub body: Option<String>,
}

impl Request {
    fn get(server: &str, path: &str) -> Request {
        Request { method: "GET", url: format!("{server}{path}"), token: None, body: None }
    }

    fn post(server: &str, path: &str, body: &impl Serialize) -> Result<Request> {
        // Nothing that carries a password's key or a session is even written
        // for an address it would reach unencrypted.
        if !encrypted_address(server) {
            return Err(not_encrypted());
        }
        let body = serde_json::to_string(body).map_err(|error| crate::Error::Invalid(error.to_string()))?;
        Ok(Request { method: "POST", url: format!("{server}{path}"), token: None, body: Some(body) })
    }

    fn with(mut self, session: &Session) -> Request {
        self.token = Some(session.token.clone());
        self
    }

    /// What to answer in place of sending this request, if it would travel
    /// unencrypted. Whatever carries requests asks this first, and sends
    /// only if there is no such answer; the core reads the answer as it
    /// reads any other, and says why nothing was sent.
    pub fn refused(&self) -> Option<Response> {
        (!encrypted_address(&self.url)).then(|| Response { status: 0, body: REFUSED.into() })
    }
}

/// What came back. `status` is 0 when the server could not be reached.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Response {
    pub status: u16,
    #[serde(default)]
    pub body: String,
}

/// Why something did not work, in words fit to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct Failure {
    /// The server's status code; 0 when this is not the server's answer.
    pub status: u16,
    pub message: String,
    /// The server could not be reached: nothing is wrong, try again later.
    pub unreachable: bool,
    /// Signing in needs the code from the authenticator app.
    pub code_required: bool,
    /// The code from the authenticator app was not accepted.
    pub wrong_code: bool,
}

impl From<crate::Error> for Failure {
    fn from(error: crate::Error) -> Failure {
        let mut message = error.to_string();
        // By letter and not by byte: a message can open with a quoted title.
        let mut letters = message.chars();
        if let Some(first) = letters.next() {
            message = format!("{}{}.", first.to_uppercase(), letters.as_str());
        }
        Failure { status: 0, message, unreachable: false, code_required: false, wrong_code: false }
    }
}

pub type Result<T> = std::result::Result<T, Failure>;

/// How many chunks one request asks the server to remove; it takes up to 1000.
const REMOVED_AT_ONCE: usize = 500;

impl Response {
    /// The body of a good answer, or what went wrong.
    pub fn ok(&self) -> Result<&str> {
        if (200..300).contains(&self.status) {
            return Ok(&self.body);
        }
        if self.status == 0 && self.body == REFUSED {
            return Err(not_encrypted());
        }
        let mut failure = Failure {
            status: self.status,
            message: format!("The server answered with an error ({}).", self.status),
            unreachable: self.status == 0,
            code_required: false,
            wrong_code: false,
        };
        if failure.unreachable {
            failure.message = "The server cannot be reached.".into();
        } else if let Ok(said) = serde_json::from_str::<Value>(&self.body) {
            let flag = |name: &str| said.get(name).and_then(Value::as_bool).unwrap_or(false);
            failure.code_required = flag("code_required");
            failure.wrong_code = flag("wrong_code");
            if let Some(error) = said.get("error").and_then(Value::as_str).filter(|error| !error.is_empty()) {
                let mut letters = error.chars();
                let first: String = letters.next().into_iter().flat_map(char::to_uppercase).collect();
                failure.message = format!("{first}{}.", letters.as_str());
            }
        }
        Err(failure)
    }

    fn read<T: for<'a> Deserialize<'a>>(&self) -> Result<T> {
        serde_json::from_str(self.ok()?).map_err(|_| unexpected())
    }

    /// Reads a page of an item's versions. An older server's complete array
    /// is one page, the last.
    pub fn revision_page(&self) -> Result<RevisionPage> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Answer {
            Page(RevisionPage),
            Old(Vec<Revision>),
        }
        match self.read()? {
            Answer::Page(page) => Ok(page),
            Answer::Old(revisions) => Ok(RevisionPage { revisions, ..Default::default() }),
        }
    }
}

fn unexpected() -> Failure {
    crate::Error::Invalid("the server's answer cannot be read".into()).into()
}

/// What a refused request is answered with; see [`Request::refused`].
const REFUSED: &str = "refused: the address is not encrypted";

/// Whether anything may be sent to this address. Not over plain `http://`:
/// what signs a device in, and the token of a repository account, would
/// cross the network for anybody on it to read. This device itself
/// (`localhost`) is no network to cross, so a server tried out there needs
/// no certificate. The one rule for the server's address and for a
/// repository provider's, in every app.
pub fn encrypted_address(url: &str) -> bool {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once(':') else { return true };
    if !scheme.eq_ignore_ascii_case("http") {
        // `https`, or no address at all but a path on the page's own site.
        return true;
    }
    // Whatever a browser would still read as the start of a host.
    let rest = rest.trim_start_matches(['/', '\\']);
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let name = match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

fn not_encrypted() -> Failure {
    Failure {
        status: 0,
        message: "This server’s address is not encrypted (http://), so nothing is sent to it. \
                  What is on this device stays here. Give the server HTTPS, then sign in with its https:// address."
            .into(),
        unreachable: false,
        code_required: false,
        wrong_code: false,
    }
}

/// Tidies what was typed as the server's address: `sync.example.org` works.
pub fn server_url(text: &str) -> String {
    let url = text.trim().trim_end_matches('/');
    let lower = url.to_lowercase();
    if url.is_empty() || lower.starts_with("https://") || lower.starts_with("http://") {
        url.into()
    } else {
        format!("https://{url}")
    }
}

/// Names are not case-sensitive.
fn tidy_username(text: &str) -> String {
    text.trim().to_lowercase()
}

pub(crate) fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn params_request(server: &str, username: &str) -> Request {
    Request::get(server, &format!("/v1/auth/params?username={}", percent_encode(username)))
}

/// Asks whether the server takes new accounts.
pub fn registration_request(server: &str) -> Request {
    Request::get(&server_url(server), "/v1/info")
}

pub fn registration_open(response: &Response) -> bool {
    response.read::<Value>().is_ok_and(|info| info.get("registration_open") == Some(&Value::Bool(true)))
}

/// What to call a browser in the account's list of sign-ins, from what it
/// says of itself (its `User-Agent`): "Firefox on macOS". Browsers dress up
/// as one another, so the order of the checks matters.
pub fn browser_name(user_agent: &str) -> String {
    let has = |word: &str| user_agent.contains(word);
    let browser = if has("Firefox/") || has("FxiOS/") {
        "Firefox"
    } else if has("Edg/") || has("EdgiOS/") || has("EdgA/") {
        "Edge"
    } else if has("OPR/") {
        "Opera"
    } else if has("Chrome/") || has("CriOS/") || has("Chromium/") {
        "Chrome"
    } else if has("Safari/") {
        "Safari"
    } else {
        "Browser"
    };
    let system = if has("iPhone") {
        "iPhone"
    } else if has("iPad") {
        "iPad"
    } else if has("Android") {
        "Android"
    } else if has("Mac OS X") || has("Macintosh") {
        "macOS"
    } else if has("Windows") {
        "Windows"
    } else if has("CrOS") {
        "ChromeOS"
    } else if has("Linux") || has("X11") {
        "Linux"
    } else {
        ""
    };
    if system.is_empty() {
        browser.into()
    } else {
        format!("{browser} on {system}")
    }
}

/// One sign-in of the account, for its list of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Names the sign-in to [`Session::end_device_request`].
    pub id: String,
    /// What to show it as.
    pub name: String,
    /// When it signed in: milliseconds since 1970, by the server's clock.
    pub signed_in_at: i64,
    /// When it last reached the server, to within a few minutes. None when
    /// the server has not seen it since it began to keep track.
    pub last_used_at: Option<i64>,
    /// The sign-in that asked: this device.
    pub current: bool,
}

/// The fewest characters a password may have.
const PASSWORD_CHARS: usize = 10;

/// What is wrong with a password about to be set, in words fit to show;
/// `None` when it will do. `repeat` is the password typed a second time.
pub fn new_password_problem(password: &str, repeat: &str) -> Option<String> {
    if password != repeat {
        Some("The two passwords are not the same.".into())
    } else if password.chars().count() < PASSWORD_CHARS {
        Some(format!("Use at least {PASSWORD_CHARS} characters; this password protects everything."))
    } else {
        None
    }
}

/// Creates an account; signing in comes after, as on any other device.
/// Stretching the password takes a second or two.
pub fn register_request(server: &str, username: &str, password: &str) -> Result<Request> {
    if !encrypted_address(&server_url(server)) {
        return Err(not_encrypted());
    }
    let kdf = KdfParams::generate()?;
    let keys = crypto::derive_password_keys(password, &kdf)?;
    let request = RegisterRequest {
        username: tidy_username(username),
        kdf,
        auth_key: crypto::encode(&keys.auth_key),
        wrapped_master_key: crypto::wrap_master_key(&keys.wrap_key, &crypto::generate_key()?)?,
    };
    Request::post(&server_url(server), "/v1/register", &request)
}

/// Signing in, in three steps: [`SignIn::params_request`], then
/// [`SignIn::login_request`] with its answer, then [`SignIn::session`].
pub struct SignIn {
    server: String,
    username: String,
    device: String,
    wrap_key: Option<crypto::Key>,
}

impl SignIn {
    /// `device` is what the account's list of sign-ins will call this one:
    /// "iPhone", or what [`browser_name`] makes of a browser.
    pub fn new(server: &str, username: &str, device: &str) -> SignIn {
        SignIn {
            server: server_url(server),
            username: tidy_username(username),
            device: device.trim().into(),
            wrap_key: None,
        }
    }

    pub fn params_request(&self) -> Request {
        params_request(&self.server, &self.username)
    }

    /// `code` is the one from the authenticator app; where it is needed and
    /// missing, the answer is a failure with `code_required`. Stretching the
    /// password takes a second or two.
    pub fn login_request(&mut self, password: &str, code: &str, params: &Response) -> Result<Request> {
        let kdf: crypto::KdfParams = params.read()?;
        let keys = crypto::derive_password_keys(password, &kdf)?;
        self.wrap_key = Some(keys.wrap_key);
        let code = code.trim();
        let login = LoginRequest {
            username: self.username.clone(),
            auth_key: crypto::encode(&keys.auth_key),
            totp: (!code.is_empty()).then(|| code.into()),
            device: self.device.clone(),
        };
        Request::post(&self.server, "/v1/login", &login)
    }

    pub fn session(&self, login: &Response) -> Result<Session> {
        let login: LoginResponse = login.read()?;
        let wrap_key = self.wrap_key.as_ref().ok_or(crate::Error::Invalid("not signing in".into()))?;
        let master_key = crypto::unwrap_master_key(wrap_key, &login.wrapped_master_key)?;
        Ok(Session {
            server: self.server.clone(),
            username: self.username.clone(),
            token: login.token,
            master_key: crypto::encode(&master_key),
        })
    }
}

/// A sign-in the web vault kept while it still locked itself. All that is
/// left to do with one is to end it on the server; see
/// `locked_logout_request` in `wasm.rs`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Locked {
    pub server: String,
    pub token: String,
}

impl Locked {
    /// Tells the server the session is over.
    pub fn logout_request(&self) -> Request {
        Request { method: "POST", token: Some(self.token.clone()), ..Request::get(&self.server, "/v1/logout") }
    }
}

/// A device that is signed in. Apps keep this between runs, somewhere safe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub server: String,
    pub username: String,
    pub token: String,
    /// The key the notes are sealed with. It never goes to the server.
    pub master_key: String,
}

/// What an authenticator app needs to be set up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwoStepSetup {
    pub secret: String,
    pub uri: String,
}

/// One version of a note the server has. `note` is missing for a deletion,
/// and for a version that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Version {
    pub rev: u64,
    /// Milliseconds since 1970, by the server's clock.
    pub at: i64,
    pub deleted: bool,
    pub note: Option<Note>,
    /// What this version changed, compared with the one before it, in words.
    pub what: String,
}

/// One version of a login the server has; as [`Version`] is for a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoginVersion {
    pub rev: u64,
    pub at: i64,
    pub deleted: bool,
    pub login: Option<Login>,
    pub what: String,
}

/// One version of a contact the server has; as [`Version`] is for a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactVersion {
    pub rev: u64,
    pub at: i64,
    pub deleted: bool,
    pub contact: Option<Contact>,
    pub what: String,
}

/// What a version changed. `older` is the version before it: `None` when
/// there is none, `Some(None)` when that one has no note to compare with.
fn what_changed(deleted: bool, note: Option<&Note>, older: Option<Option<&Note>>) -> String {
    let Some(note) = note else {
        return if deleted { "Deleted" } else { "Cannot be read" }.into();
    };
    let older = match older {
        None => return "Created".into(),
        Some(None) => return "Restored".into(),
        Some(Some(older)) => older,
    };
    let mut parts = Vec::new();
    if note.own_title != older.own_title {
        parts.push("title");
    }
    if note.text != older.text {
        parts.push("text");
    }
    if note.tags != older.tags {
        parts.push("tags");
    }
    if parts.is_empty() {
        "No visible change".into()
    } else {
        format!("Changed {}", parts.join(", "))
    }
}

/// The sync in a few words, for the line every app shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncStatus {
    pub text: String,
    /// "ok" when everything is saved, "waiting" while something is not on
    /// the server yet, "error" when something is wrong.
    pub kind: &'static str,
}

/// `problem` is what went wrong, if anything did; `offline` that the server
/// could not be reached; `fetching` that the device is still getting what the
/// account holds for the first time, so that what it shows is not all of it.
pub fn sync_status(unsent: usize, syncing: bool, fetching: bool, offline: bool, problem: &str) -> SyncStatus {
    let changes = format!("{unsent} change{}", if unsent == 1 { "" } else { "s" });
    let (text, kind) = if !problem.is_empty() {
        (problem.to_string(), "error")
    } else if offline {
        (format!("Offline — {changes} waiting"), "waiting")
    } else if fetching {
        ("Fetching…".to_string(), "waiting")
    } else if unsent == 0 {
        ("All changes saved".to_string(), "ok")
    } else if syncing {
        ("Saving…".to_string(), "waiting")
    } else {
        (format!("{changes} to send"), "waiting")
    };
    SyncStatus { text, kind }
}

impl Session {
    fn get(&self, path: &str) -> Request {
        Request::get(&self.server, path).with(self)
    }

    fn post(&self, path: &str, body: &impl Serialize) -> Result<Request> {
        Ok(Request::post(&self.server, path, body)?.with(self))
    }

    /// Starts a sync; its answer goes to [`Session::finish_sync`].
    pub fn sync_request(&self, replica: &mut Replica) -> Result<Request> {
        let request = replica.begin_sync()?;
        self.post("/v1/sync", &request).inspect_err(|_| replica.abort_sync())
    }

    /// Starts a sync that fetches what is new and sends nothing
    /// ([`Replica::begin_fetch`]); its answer goes to
    /// [`Session::finish_sync`] like any other.
    pub fn fetch_request(&self, replica: &mut Replica) -> Result<Request> {
        let request = replica.begin_fetch()?;
        self.post("/v1/sync", &request).inspect_err(|_| replica.abort_sync())
    }

    /// The account page holds just the theme. Push it without pulling a
    /// page of unrelated items. The change still checks its base revision.
    pub fn theme_sync_request(&self, replica: &mut Replica) -> Result<Request> {
        let mut request = replica.begin_sync()?;
        request.since = i64::MAX as u64;
        self.post("/v1/sync", &request).inspect_err(|_| replica.abort_sync())
    }

    /// Takes in the answer to a sync. After a failure nothing is lost: every
    /// change stays marked as unsent, and the next sync sends it again.
    pub fn finish_sync(&self, replica: &mut Replica, response: &Response) -> Result<SyncOutcome> {
        match response.read::<SyncResponse>() {
            Ok(response) => {
                let mut outcome = replica.finish_sync(&response)?;
                outcome.note_notice = replica.note_sync_notice(&outcome);
                outcome.login_notice = replica.login_sync_notice(&outcome);
                outcome.task_notice = replica.task_sync_notice(&outcome);
                outcome.contact_notice = replica.contact_sync_notice(&outcome);
                outcome.book_notice = replica.book_sync_notice(&outcome);
                outcome.recipe_notice = replica.recipe_sync_notice(&outcome);
                Ok(outcome)
            }
            Err(failure) => {
                replica.abort_sync();
                Err(failure)
            }
        }
    }

    pub fn logout_request(&self) -> Request {
        Request { method: "POST", ..self.get("/v1/logout") }
    }

    /// Ends every other session of the account; this one stays. The devices
    /// it signs out keep what they hold and send it after signing in again.
    pub fn logout_others_request(&self) -> Request {
        Request { method: "POST", ..self.get("/v1/logout/others") }
    }

    /// Asks for the account's sign-ins; read with [`Session::devices`].
    /// `device` is this device's name, as at signing in: a sign-in older
    /// than the list has none, and takes this one.
    pub fn devices_request(&self, device: &str) -> Request {
        self.get(&format!("/v1/sessions?device={}", percent_encode(device.trim())))
    }

    /// The account's sign-ins, this one first. None from a server too old
    /// to keep the list.
    pub fn devices(&self, response: &Response) -> Result<Option<Vec<Device>>> {
        #[derive(Deserialize)]
        struct Answer {
            sessions: Vec<SessionEntry>,
        }
        if response.status == 404 || response.status == 405 {
            return Ok(None);
        }
        let devices = response.read::<Answer>()?.sessions.into_iter().map(|entry| Device {
            id: entry.id,
            name: if entry.device.trim().is_empty() { "Unnamed device".into() } else { entry.device },
            signed_in_at: entry.created_at,
            last_used_at: (entry.last_used_at > 0).then_some(entry.last_used_at),
            current: entry.current,
        });
        Ok(Some(devices.collect()))
    }

    /// Ends one other sign-in from the list. That device keeps what it
    /// holds and sends it after signing in again. The server refuses to end
    /// the sign-in that asks.
    pub fn end_device_request(&self, id: &str) -> Request {
        Request { method: "POST", ..self.get(&format!("/v1/sessions/{}/end", percent_encode(id))) }
    }

    /// The newest page of a note's versions; read with [`Session::history`].
    pub fn history_request(&self, id: &str) -> Request {
        self.history_page_request(id, u64::MAX)
    }

    /// The page older than `before`; pages say whether another is available.
    pub fn history_page_request(&self, id: &str, before: u64) -> Request {
        self.get(&format!("/v1/items/{}/revisions?before={before}", percent_encode(id)))
    }

    /// The request for the page after the one in `response`, if the server
    /// says there is one. A page that is empty, or that does not move on,
    /// ends the history: it would only be asked for again and again.
    pub fn next_history_request(&self, id: &str, response: &Response) -> Result<Option<Request>> {
        let page = response.revision_page()?;
        let oldest = page.revisions.last().map(|revision| revision.rev);
        let moves_on = oldest.is_some_and(|oldest| page.before > 0 && page.before <= oldest);
        Ok((page.more && moves_on).then(|| self.history_page_request(id, page.before)))
    }

    /// Joins pages for history readers that compare adjacent revisions. An
    /// answer among them that is an error is the error of the whole.
    pub fn combine_revision_pages(&self, responses: &[Response]) -> Result<Response> {
        let mut revisions = Vec::new();
        for response in responses {
            revisions.extend(response.revision_page()?.revisions);
        }
        let body =
            serde_json::to_string(&RevisionPage { revisions, ..Default::default() }).map_err(|_| unexpected())?;
        Ok(Response { status: 200, body })
    }

    /// What to ask so that the server removes the data of a file deleted
    /// for good, one of [`Replica::file_removals`]: its chunks, a request
    /// for so many at a time. `history` is every version the server has of
    /// it, pages combined, which is where the chunks of its older versions
    /// are read from. No requests when it has none to remove. Send them in
    /// order, up to the first that fails, and give the answers to
    /// [`Session::finish_file_removal`].
    ///
    /// Which chunks no other file uses is this device's reading, and only
    /// as good as what it knows: a file that shares one may be on the
    /// server since, without this one having heard. A copy kept after a
    /// conflict on another device is one. A file brought back there after
    /// its deletion is another: an app of today does not do that
    /// (`Replica::apply_remote`), one from before it did.
    /// So each request says how far the device has followed the server
    /// (`seen`), and the server removes nothing if the account has changed
    /// since. Build the requests after a sync that left nothing to fetch,
    /// and send them at once.
    ///
    /// The same reading is no good while a file is changed or deleted here
    /// and not yet synced, which may have happened while `history` was
    /// fetched: the server still has that file's version from before, and
    /// the chunks it uses. Then there are no requests either, and the file
    /// stays listed for after the next sync: hand the (empty) answers to
    /// [`Session::finish_file_removal`] as always, it knows.
    pub fn file_removal_requests(&self, replica: &mut Replica, id: &str, history: &Response) -> Result<Vec<Request>> {
        self.removal_requests(replica, id, None, history)
    }

    /// As [`Session::file_removal_requests`], for what an upload sent
    /// (`id`, one of `Replica::file_removals`) that was then made into the
    /// file `file`, in a sync whose answer never came, on a device that
    /// kept nothing of that file: it does not have it now, having synced.
    ///
    /// That the server does not have the file settles nothing. The request
    /// that was to make it may still be on its way, held up, and the
    /// server would take it whenever it arrives, with the data gone. So
    /// the server is told which file the chunks were for: with them it
    /// gives up the file too, in the one step, and does not make it
    /// later. Where the file has arrived meanwhile, the account has
    /// changed, and the server keeps everything (409), as always.
    ///
    /// Only for a file that this device made, and that no replica holds:
    /// one that does could never send it.
    pub fn upload_removal_requests(
        &self,
        replica: &mut Replica,
        id: &str,
        file: &str,
        history: &Response,
    ) -> Result<Vec<Request>> {
        self.removal_requests(replica, id, Some(file), history)
    }

    /// The requests to remove what `id` lists; `gives_up` is an item the
    /// server is to give up with it.
    fn removal_requests(
        &self,
        replica: &mut Replica,
        id: &str,
        gives_up: Option<&str>,
        history: &Response,
    ) -> Result<Vec<Request>> {
        let revisions = history.revision_page()?.revisions;
        // What an upload that stopped has sent is no file's: it does not wait.
        let unsent = replica.unsent_files() && !crate::files::is_upload(id);
        replica.put_off_removal(id, unsent);
        if unsent {
            return Ok(Vec::new());
        }
        let path = format!("/v1/items/{}/objects/remove", percent_encode(id));
        let chunks = replica.file_removal_chunks(id, &revisions);
        let (seen, epoch) = replica.seen();
        let request = |digests: &[String]| {
            let mut body = json!({ "digests": digests, "seen": seen, "epoch": epoch });
            if let Some(item) = gives_up {
                body["gives_up"] = json!(item);
            }
            self.post(&path, &body)
        };
        chunks.chunks(REMOVED_AT_ONCE).map(request).collect()
    }

    /// Takes in the answers to [`Session::file_removal_requests`], all of
    /// them or up to the first that failed. When every one is good the
    /// file's data is gone from the server and the file is forgotten here.
    /// Otherwise it is asked again later: an error says why, except where
    /// the server kept the data because this device is behind (409): the
    /// file is back there, or something else changed, on another device,
    /// which the next sync brings. Where the server refuses that sync for
    /// what it carries, as when the account is full of the very data that
    /// was to go, fetch without sending ([`Session::fetch_request`]) and
    /// ask again. `false` when the server is one from
    /// before it could remove data: asking it again for another file is of
    /// no use until it is updated.
    pub fn finish_file_removal(&self, replica: &mut Replica, id: &str, responses: &[Response]) -> Result<bool> {
        // Nothing was asked, because it could not be: see `file_removal_requests`.
        if replica.take_put_off_removal(id) {
            return Ok(true);
        }
        for response in responses {
            match response.status {
                404 | 405 => return Ok(false),
                409 => return Ok(true),
                _ => response.ok()?,
            };
        }
        replica.file_removed(id);
        Ok(true)
    }

    /// One page, newest first, as the server gives it.
    pub fn history(&self, replica: &Replica, id: &str, response: &Response) -> Result<Vec<Version>> {
        let revisions = response.revision_page()?.revisions;
        let mut versions: Vec<Version> = revisions
            .into_iter()
            .map(|revision| Version {
                rev: revision.rev,
                at: revision.created_at,
                deleted: revision.deleted,
                note: (!revision.deleted)
                    .then(|| replica.decrypt(id, &revision.blob).ok())
                    .flatten()
                    .map(|content| Note::read(id, &content, false)),
                what: String::new(),
            })
            .collect();
        for at in 0..versions.len() {
            let older = versions.get(at + 1).map(|older| older.note.as_ref());
            versions[at].what = what_changed(versions[at].deleted, versions[at].note.as_ref(), older);
        }
        Ok(versions)
    }

    /// One page of a login's versions, newest first; the request is the one
    /// for a note's history.
    pub fn login_history(&self, replica: &Replica, id: &str, response: &Response) -> Result<Vec<LoginVersion>> {
        let revisions = response.revision_page()?.revisions;
        let mut versions: Vec<LoginVersion> = revisions
            .into_iter()
            .map(|revision| LoginVersion {
                rev: revision.rev,
                at: revision.created_at,
                deleted: revision.deleted,
                login: (!revision.deleted)
                    .then(|| replica.decrypt(id, &revision.blob).ok())
                    .flatten()
                    .map(|content| Login::read(id, &content, false)),
                what: String::new(),
            })
            .collect();
        for at in 0..versions.len() {
            let older = versions.get(at + 1).map(|older| older.login.as_ref());
            versions[at].what = vault::what_changed(versions[at].deleted, versions[at].login.as_ref(), older);
        }
        Ok(versions)
    }

    /// One page of a contact's versions, newest first; the request is the one
    /// for a note's history.
    pub fn contact_history(&self, replica: &Replica, id: &str, response: &Response) -> Result<Vec<ContactVersion>> {
        let revisions = response.revision_page()?.revisions;
        let mut versions: Vec<ContactVersion> = revisions
            .into_iter()
            .map(|revision| ContactVersion {
                rev: revision.rev,
                at: revision.created_at,
                deleted: revision.deleted,
                contact: (!revision.deleted)
                    .then(|| replica.decrypt(id, &revision.blob).ok())
                    .flatten()
                    .map(|content| Contact::read(id, &content, false)),
                what: String::new(),
            })
            .collect();
        for at in 0..versions.len() {
            let older = versions.get(at + 1).map(|older| older.contact.as_ref());
            versions[at].what = contacts::what_changed(versions[at].deleted, versions[at].contact.as_ref(), older);
        }
        Ok(versions)
    }

    /// First step of a new password: the account's current parameters.
    pub fn password_params_request(&self) -> Request {
        params_request(&self.server, &self.username)
    }

    /// Sets a new password. The notes' key stays; it is wrapped with the new
    /// password. Stretching two passwords takes a few seconds.
    pub fn password_request(&self, current: &str, new: &str, params: &Response) -> Result<Request> {
        let proof = crypto::derive_password_keys(current, &params.read()?)?;
        let kdf = KdfParams::generate()?;
        let keys = crypto::derive_password_keys(new, &kdf)?;
        let request = PasswordRequest {
            auth_key: crypto::encode(&proof.auth_key),
            kdf,
            new_auth_key: crypto::encode(&keys.auth_key),
            wrapped_master_key: crypto::wrap_master_key(&keys.wrap_key, &crypto::decode_key(&self.master_key)?)?,
        };
        self.post("/v1/password", &request)
    }

    pub fn account_request(&self) -> Request {
        self.get("/v1/account")
    }

    /// Whether two-step sign-in is on, from the answer to [`Session::account_request`].
    pub fn two_step_on(&self, response: &Response) -> Result<bool> {
        Ok(response.read::<Value>()?.get("two_step") == Some(&Value::Bool(true)))
    }

    /// How many items the account holds on the server, from the answer to
    /// [`Session::account_request`]: everything every app keeps there, less
    /// what is deleted. None from a server too old to say.
    pub fn stored_items(&self, response: &Response) -> Result<Option<u64>> {
        Ok(response.read::<Value>()?.get("items").and_then(Value::as_u64))
    }

    /// Starts turning two-step sign-in on after proving the current password.
    pub fn two_step_setup_request(&self, current: &str, params: &Response) -> Result<Request> {
        let proof = crypto::derive_password_keys(current, &params.read()?)?;
        self.post("/v1/totp/setup", &json!({ "auth_key": crypto::encode(&proof.auth_key) }))
    }

    /// The setup key comes from the server, and is shown and linked on the
    /// screen: only one that is plainly for an authenticator app is let through.
    pub fn two_step_setup(&self, response: &Response) -> Result<TwoStepSetup> {
        let setup: TwoStepSetup = response.read()?;
        let secret_ok = (16..=64).contains(&setup.secret.len())
            && setup.secret.bytes().all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b));
        let rest = setup.uri.strip_prefix("otpauth://totp/").unwrap_or_default();
        let uri_ok = !rest.is_empty() && !rest.chars().any(|c| c.is_whitespace() || "<>\"'".contains(c));
        if secret_ok && uri_ok {
            Ok(setup)
        } else {
            Err(crate::Error::Invalid("the server sent a setup key that is not valid".into()).into())
        }
    }

    pub fn two_step_enable_request(&self, code: &str) -> Result<Request> {
        self.post("/v1/totp/enable", &json!({ "code": code.trim() }))
    }

    pub fn two_step_disable_request(&self, code: &str) -> Result<Request> {
        self.post("/v1/totp/disable", &json!({ "code": code.trim() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, body: &str) -> Response {
        Response { status, body: body.into() }
    }

    fn session() -> Session {
        Session {
            server: "https://s.example".into(),
            username: "me".into(),
            token: "t".into(),
            master_key: crypto::encode(&[7; 32]),
        }
    }

    #[test]
    fn addresses_and_names_are_tidied() {
        assert_eq!(server_url(" sync.example.org// "), "https://sync.example.org");
        assert_eq!(server_url("HTTP://localhost:3100"), "HTTP://localhost:3100");
        assert_eq!(server_url(" "), "");
    }

    #[test]
    fn nothing_is_sent_to_an_address_that_is_not_encrypted() {
        for fine in [
            "",
            "/v1/sync",
            "https://sync.example.org/v1/sync",
            "HTTPS://192.168.1.5",
            "http://localhost:3100/v1/info",
            "HTTP://127.0.0.1:8080",
            "http://[::1]:3100/",
            "http://127.9.9.9",
        ] {
            assert!(encrypted_address(fine), "{fine}");
        }
        for open in [
            "http://192.168.1.5:3000/v1/sync",
            " HTTP://sync.local/",
            "http://sync.example.org",
            "http://localhost.example.org",
            "http://[fe80::1]:3000",
            "http://ann@127.0.0.1.example.org",
            "http://127.0.0.1@sync.example.org",
            "http:/sync.example.org",
            "http:\\\\sync.example.org",
            "http://",
        ] {
            assert!(!encrypted_address(open), "{open}");
        }

        // Signing in: no request with the password's key is written at all,
        // and the first one, which carries nothing, is answered without being sent.
        let sign_in = SignIn::new("http://192.168.1.5:3000", "Ada", "iPhone");
        let refused = sign_in.params_request().refused().expect("not to be sent");
        let failure = refused.ok().unwrap_err();
        assert!(failure.message.contains("not encrypted") && !failure.unreachable, "{failure:?}");
        assert!(register_request("http://sync.local", "ada", "correct horse battery").is_err());
        assert!(!registration_open(&registration_request("http://sync.local").refused().unwrap()));

        // A device that signed in to such an address before: nothing goes
        // out, the reason is said, and what was not sent yet stays so.
        let mut session = session();
        session.server = "http://192.168.1.5:3000".into();
        let mut replica = Replica::new([7; 32]);
        replica.create("note", serde_json::Map::new(), 1).unwrap();
        let failure = session.sync_request(&mut replica).unwrap_err();
        assert!(failure.message.contains("stays here"), "{failure:?}");
        assert_eq!(replica.unsent(), 1);
        assert!(session.history_request("a").refused().is_some());
        assert!(session.history(&replica, "a", &session.history_request("a").refused().unwrap()).is_err());

        // This device itself and https go out as ever.
        session.server = "http://127.0.0.1:3100".into();
        assert!(session.sync_request(&mut replica).unwrap().refused().is_none());
        let request = SignIn::new("s.example/", " Dà vide ", "").params_request();
        assert_eq!(request.url, "https://s.example/v1/auth/params?username=d%C3%A0%20vide");
        assert_eq!((request.method, request.token, request.body), ("GET", None, None));
    }

    #[test]
    fn browsers_are_named_for_the_list_of_sign_ins() {
        let name = browser_name;
        assert_eq!(
            name("Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:140.0) Gecko/20100101 Firefox/140.0"),
            "Firefox on macOS"
        );
        assert_eq!(
            name("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Safari/605.1.15"),
            "Safari on macOS"
        );
        assert_eq!(
            name("Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Mobile/15E148 Safari/604.1"),
            "Safari on iPhone"
        );
        assert_eq!(
            name("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0"),
            "Edge on Windows"
        );
        assert_eq!(
            name("Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36"),
            "Chrome on Android"
        );
        assert_eq!(
            name(
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36"
            ),
            "Chrome on Linux"
        );
        assert_eq!(name(""), "Browser");
    }

    #[test]
    fn the_list_of_sign_ins_is_read() {
        let session = session();
        let request = session.devices_request(" Firefox on macOS ");
        assert_eq!(request.url, "https://s.example/v1/sessions?device=Firefox%20on%20macOS");
        assert_eq!((request.method, request.token.as_deref()), ("GET", Some("t")));
        let end = session.end_device_request("ab/c");
        assert_eq!((end.method, end.url.as_str()), ("POST", "https://s.example/v1/sessions/ab%2Fc/end"));
        let body = json!({ "sessions": [
            { "id": "a", "device": "iPhone", "created_at": 5, "last_used_at": 9, "current": true },
            { "id": "b", "device": " ", "created_at": 3, "last_used_at": 0, "current": false },
        ] });
        let devices = session.devices(&answer(200, &body.to_string())).unwrap().unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!((devices[0].name.as_str(), devices[0].last_used_at, devices[0].current), ("iPhone", Some(9), true));
        assert_eq!(
            (devices[1].name.as_str(), devices[1].last_used_at, devices[1].current),
            ("Unnamed device", None, false)
        );
        // A server from before the list.
        assert_eq!(session.devices(&answer(404, "")).unwrap(), None);
        assert!(session.devices(&answer(401, "{}")).is_err());
    }

    #[test]
    fn revision_pages_keep_old_servers_compatible() {
        let session = session();
        assert!(session.history_request("a/b").url.contains("/a%2Fb/revisions?before="));
        let revision = |rev: u64| format!(r#"{{"rev":{rev},"deleted":false,"blob":"a","created_at":1}}"#);
        let page = answer(200, &format!(r#"{{"revisions":[{}],"before":7,"more":true}}"#, revision(7)));
        let read = page.revision_page().unwrap();
        assert_eq!((read.revisions.len(), read.before, read.more), (1, 7, true));
        let next = session.next_history_request("a/b", &page).unwrap().unwrap();
        assert!(next.url.ends_with("/a%2Fb/revisions?before=7"));
        // An older server answers with everything at once: one page, the last.
        let old = answer(200, "[]").revision_page().unwrap();
        assert!(old.revisions.is_empty() && !old.more);
        assert!(session.next_history_request("a", &answer(200, &format!("[{}]", revision(1)))).unwrap().is_none());
        // A page that would be asked for again and again ends the history.
        let empty = answer(200, r#"{"revisions":[],"before":7,"more":true}"#);
        assert!(session.next_history_request("a", &empty).unwrap().is_none());
        let stalled = answer(200, &format!(r#"{{"revisions":[{}],"before":9,"more":true}}"#, revision(7)));
        assert!(session.next_history_request("a", &stalled).unwrap().is_none());
        // Numbers too large for JavaScript survive being joined.
        let first = answer(200, &format!(r#"{{"revisions":[{}]}}"#, revision(9007199254740993)));
        let second = answer(200, &format!("[{}]", revision(1)));
        let combined = session.combine_revision_pages(&[first.clone(), second]).unwrap();
        let revisions = combined.revision_page().unwrap().revisions;
        assert_eq!(revisions.iter().map(|revision| revision.rev).collect::<Vec<_>>(), [9007199254740993, 1]);
        // A page that failed is the failure of the whole history, not a shorter one.
        assert!(session.combine_revision_pages(&[first, answer(401, "{}")]).is_err());
        assert!(session.next_history_request("a", &answer(0, "")).is_err());
    }

    #[test]
    fn failures_are_put_in_words() {
        assert_eq!(answer(200, "fine").ok(), Ok("fine"));
        let offline = answer(0, "").ok().unwrap_err();
        assert!(offline.unreachable);
        assert_eq!(offline.message, "The server cannot be reached.");
        let code = answer(401, r#"{"error":"a code is needed","code_required":true}"#).ok().unwrap_err();
        assert_eq!(
            (code.status, code.message.as_str(), code.code_required, code.wrong_code),
            (401, "A code is needed.", true, false)
        );
        assert!(!code.unreachable);
        assert_eq!(answer(502, "<html>").ok().unwrap_err().message, "The server answered with an error (502).");
    }

    #[test]
    fn the_status_line_says_what_is_not_saved_yet() {
        let said = |unsent, syncing, offline, problem| {
            let status = sync_status(unsent, syncing, false, offline, problem);
            (status.text, status.kind)
        };
        let fetching = |unsent, offline, problem| {
            let status = sync_status(unsent, true, true, offline, problem);
            (status.text, status.kind)
        };
        // An empty list is not "all saved" while the account is still on its way.
        assert_eq!(fetching(0, false, ""), ("Fetching…".into(), "waiting"));
        assert_eq!(fetching(1, false, ""), ("Fetching…".into(), "waiting"));
        assert_eq!(fetching(0, true, ""), ("Offline — 0 changes waiting".into(), "waiting"));
        assert_eq!(fetching(0, false, "No space left"), ("No space left".into(), "error"));
        assert_eq!(said(0, true, false, ""), ("All changes saved".into(), "ok"));
        assert_eq!(said(1, true, false, ""), ("Saving…".into(), "waiting"));
        assert_eq!(said(2, false, false, ""), ("2 changes to send".into(), "waiting"));
        assert_eq!(said(1, false, true, ""), ("Offline — 1 change waiting".into(), "waiting"));
        assert_eq!(said(0, false, true, "No space left"), ("No space left".into(), "error"));
    }

    #[test]
    fn a_failed_sync_leaves_everything_unsent() {
        let session = session();
        let mut replica = Replica::new([7; 32]);
        replica.create("note", Default::default(), 1).unwrap();
        // The last is a server that is full: it says so, and the status line repeats it.
        let full = answer(507, r#"{"error":"the server has no more room for this account"}"#);
        for bad in [answer(0, ""), answer(500, "{}"), answer(200, "not json"), full] {
            let request = session.sync_request(&mut replica).unwrap();
            assert_eq!((request.method, request.token.as_deref()), ("POST", Some("t")));
            let error = session.finish_sync(&mut replica, &bad).unwrap_err();
            assert!(bad.status != 507 || error.to_string().contains("The server has no more room for this account."));
            assert_eq!(replica.unsent(), 1);
        }
        // And the next one can start.
        session.sync_request(&mut replica).unwrap();
    }

    #[test]
    fn only_a_plain_setup_key_is_let_through() {
        let session = session();
        let setup = |secret: &str, uri: &str| {
            session.two_step_setup(&answer(200, &json!({ "secret": secret, "uri": uri }).to_string()))
        };
        assert!(setup("ABCDEFGHIJKLMNOP", "otpauth://totp/mysync:me?secret=ABCDEFGHIJKLMNOP").is_ok());
        assert!(setup("ABCDEFGHIJKLMNOP", "javascript:alert(1)").is_err());
        assert!(setup("ABCDEFGHIJKLMNOP", "otpauth://totp/a b").is_err());
        assert!(setup("abc", "otpauth://totp/x").is_err());
    }

    #[test]
    fn two_step_setup_proves_the_current_password() {
        let session = session();
        let kdf = KdfParams::with_salt(b"0123456789abcdef");
        let params = answer(200, &serde_json::to_string(&kdf).unwrap());
        let request = session.two_step_setup_request("current password", &params).unwrap();
        let body: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
        let proof = crypto::derive_password_keys("current password", &kdf).unwrap();

        assert_eq!(request.url, "https://s.example/v1/totp/setup");
        assert_eq!(request.token.as_deref(), Some("t"));
        assert_eq!(body, json!({ "auth_key": crypto::encode(&proof.auth_key) }));
    }
}
