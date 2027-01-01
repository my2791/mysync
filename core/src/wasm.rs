//! The interface the browser app uses. Structured values cross the boundary
//! as JSON text, which keeps this layer thin. The iOS apps use the same core
//! through `native/src/lib.rs`.

use crate::books;
use crate::client;
use crate::contacts;
use crate::crypto;
use crate::notes::{self, Query};
use crate::recipes;
use crate::repos;
use crate::tables;
use crate::tasks;
use crate::vault;
use serde::Serialize;
use serde_json::json;
use wasm_bindgen::prelude::*;

type JsResult<T> = Result<T, JsError>;

fn to_json(value: &impl Serialize) -> JsResult<String> {
    Ok(serde_json::to_string(value)?)
}

fn fail(failure: client::Failure) -> JsError {
    // The app reads the failure back out of the message (see api.js).
    JsError::new(&json!({ "failure": failure }).to_string())
}

fn answer(json: &str) -> JsResult<client::Response> {
    Ok(serde_json::from_str(json)?)
}

fn sent<T: Serialize>(result: client::Result<T>) -> JsResult<String> {
    to_json(&result.map_err(fail)?)
}

/// Tidies what was typed as the server's address.
#[wasm_bindgen]
pub fn server_url(text: &str) -> String {
    client::server_url(text)
}

/// The answer to give in place of sending a request, if it would travel
/// unencrypted; empty if it may be sent. Asked before every request (api.js).
#[wasm_bindgen]
pub fn request_refused(url: &str) -> JsResult<String> {
    if client::encrypted_address(url) {
        return Ok(String::new());
    }
    let request = client::Request { method: "GET", url: url.into(), token: None, body: None };
    let refused = request.refused().unwrap_or_default();
    to_json(&json!({ "status": refused.status, "body": refused.body }))
}

#[wasm_bindgen]
pub fn registration_request(server: &str) -> JsResult<String> {
    to_json(&client::registration_request(server))
}

#[wasm_bindgen]
pub fn registration_open(response: &str) -> JsResult<bool> {
    Ok(client::registration_open(&answer(response)?))
}

#[wasm_bindgen]
pub fn register_request(server: &str, username: &str, password: &str) -> JsResult<String> {
    sent(client::register_request(server, username, password))
}

/// What is wrong with a password about to be set; nothing when it will do.
#[wasm_bindgen]
pub fn new_password_problem(password: &str, repeat: &str) -> Option<String> {
    client::new_password_problem(password, repeat)
}

/// What a Standard Notes backup holds, read but not yet imported.
#[wasm_bindgen]
pub struct Backup(crate::import::Backup);

/// Reads the backup file the user chose: the text file or the zip around it.
#[wasm_bindgen]
pub fn read_backup(file: &[u8], now: f64) -> JsResult<Backup> {
    crate::import::read_backup(file, now as i64).map(Backup).map_err(|error| fail(error.into()))
}

/// What to call this browser in the account's list of sign-ins, from its
/// `navigator.userAgent`: "Firefox on macOS".
#[wasm_bindgen]
pub fn browser_name(user_agent: &str) -> String {
    client::browser_name(user_agent)
}

/// Fails, with the reason, unless the answer is a good one.
#[wasm_bindgen]
pub fn check(response: &str) -> JsResult<()> {
    answer(response)?.ok().map(|_| ()).map_err(fail)
}

#[wasm_bindgen]
pub struct SignIn(client::SignIn);

#[wasm_bindgen]
impl SignIn {
    #[wasm_bindgen(constructor)]
    pub fn new(server: &str, username: &str, device: &str) -> SignIn {
        SignIn(client::SignIn::new(server, username, device))
    }

    pub fn params_request(&self) -> JsResult<String> {
        to_json(&self.0.params_request())
    }

    pub fn login_request(&mut self, password: &str, code: &str, params: &str) -> JsResult<String> {
        sent(self.0.login_request(password, code, &answer(params)?))
    }

    /// The session, for the app to keep.
    pub fn session(&self, login: &str) -> JsResult<String> {
        sent(self.0.session(&answer(login)?))
    }
}

/// The request that ends a sign-in the web vault kept while it still locked
/// itself. Used once, by a browser that still holds one.
#[wasm_bindgen]
pub fn locked_logout_request(locked_json: &str) -> JsResult<String> {
    let locked: client::Locked = serde_json::from_str(locked_json)?;
    to_json(&locked.logout_request())
}

/// A random password; `options_json` is `{ length, upper, digits, symbols }`.
#[wasm_bindgen]
pub fn generate_password(options_json: &str) -> JsResult<String> {
    Ok(vault::generate_password(&serde_json::from_str(options_json)?)?)
}

/// The one-time code for a login's key right now: `{ code, secondsLeft, period }`.
#[wasm_bindgen]
pub fn totp_code(key: &str, now: f64) -> JsResult<Option<String>> {
    vault::totp_code(key, now as i64).map(|code| to_json(&code)).transpose()
}

/// The questions to send to Open Library for what was typed, an ISBN or
/// some words of a title: a list of requests, one or two. Fails, with the
/// reason, when nothing was typed or an ISBN has a wrong digit.
#[wasm_bindgen]
pub fn book_lookup_requests(typed: &str) -> JsResult<String> {
    to_json(&books::lookup_requests(typed).map_err(|error| fail(error.into()))?)
}

/// The longer side of a cover as the app stores it, in pixels.
#[wasm_bindgen]
pub fn book_cover_side() -> u32 {
    books::COVER_SIDE
}

/// The most a cover may weigh, in bytes.
#[wasm_bindgen]
pub fn book_cover_limit() -> u32 {
    books::COVER_LIMIT as u32
}

/// The longer side of the small picture of a photo, in pixels.
#[wasm_bindgen]
pub fn book_thumb_side() -> u32 {
    books::THUMB_SIDE
}

/// The most the small picture of a photo may weigh, in bytes.
#[wasm_bindgen]
pub fn book_thumb_limit() -> u32 {
    books::THUMB_LIMIT as u32
}

/// The most a photo of a book may weigh, in bytes.
#[wasm_bindgen]
pub fn book_photo_limit() -> f64 {
    books::PHOTO_LIMIT as f64
}

/// A search of the recipes in words, and whether it says anything yet:
/// `{ description, blank }`. `json` is a search as `query.js` builds one.
#[wasm_bindgen]
pub fn describe_recipe_query(json: &str) -> JsResult<String> {
    let query = recipes::Query::parse(json).ok_or_else(|| JsError::new("not a search"))?;
    to_json(&json!({ "description": query.describe(), "blank": query.is_blank() }))
}

/// What a picture is made into before it is read: the longer side in
/// pixels, the most bytes it may weigh, and how many are read at once.
#[wasm_bindgen]
pub fn recipe_scan_limits() -> JsResult<String> {
    to_json(&json!({
        "side": recipes::scan::PICTURE_SIDE,
        "bytes": recipes::scan::PICTURE_LIMIT,
        "pictures": recipes::scan::PAGES,
        "text": recipes::scan::TEXT_LIMIT,
    }))
}

/// Reads the answer to `scan_recipe_request`: `{ done: { typed, unclear,
/// model } }` with the recipe for the form, or `{ more: request }` with
/// what to send next and read the same way. Fails, with the reason, when
/// there is no recipe.
#[wasm_bindgen]
pub fn read_recipe_scan(request_json: &str, response_json: &str) -> JsResult<String> {
    let request: recipes::ModelRequest = serde_json::from_str(request_json)?;
    match recipes::read_scan(&request, &answer(response_json)?).map_err(fail)? {
        recipes::ScanStep::Done(scanned) => to_json(&json!({ "done": scanned })),
        recipes::ScanStep::More(request) => to_json(&json!({ "more": request })),
    }
}

/// A search of the books in words, and whether it says anything yet:
/// `{ description, blank }`.
#[wasm_bindgen]
pub fn describe_book_query(json: &str) -> JsResult<String> {
    let query = books::Query::parse(json).ok_or_else(|| JsError::new("not a search"))?;
    to_json(&json!({ "description": query.describe(), "blank": query.is_blank() }))
}

/// How deep a search of the books goes at most: its outermost group is at
/// 0, and nothing in it is deeper than this.
#[wasm_bindgen]
pub fn book_query_depth() -> u32 {
    books::QUERY_DEPTH as u32
}

/// A shelf as the app names it: "want", "reading", "read", or "" for all books.
fn shelf(name: &str) -> JsResult<Option<books::Status>> {
    Ok(if name.is_empty() { None } else { Some(serde_json::from_value(name.into())?) })
}

/// The books of a Goodreads CSV file, read but not yet imported.
#[wasm_bindgen]
pub struct BookFile(books::BookFile);

#[wasm_bindgen]
pub fn read_books(file: &[u8]) -> JsResult<BookFile> {
    books::read_books(file).map(BookFile).map_err(|error| fail(error.into()))
}

/// The contacts of a vCard file, read but not yet imported.
#[wasm_bindgen]
pub struct ContactFile(contacts::ContactFile);

#[wasm_bindgen]
pub fn read_vcards(file: &[u8]) -> JsResult<ContactFile> {
    contacts::read_vcards(file).map(ContactFile).map_err(|error| fail(error.into()))
}

/// A new Ed25519 pair of SSH keys, each as OpenSSH writes it to a file:
/// `{ privateKey, publicKey }`. The comment is what the public key says it is for.
#[wasm_bindgen]
pub fn generate_ssh_key(comment: &str) -> JsResult<String> {
    let pair = crate::ssh::generate_key(comment)?;
    to_json(&serde_json::json!({ "privateKey": pair.private_key, "publicKey": pair.public_key }))
}

/// The lines a new entry of the vault has, all empty: `[{ key, label, value, secret, long }]`
/// for a `card`, an `identity` or an `ssh` key, none for a `login` or a `note`.
#[wasm_bindgen]
pub fn login_details(kind: &str) -> JsResult<String> {
    to_json(&vault::details_of(kind))
}

/// The logins of another password manager's file, read but not yet imported.
#[wasm_bindgen]
pub struct LoginFile(vault::LoginFile);

#[wasm_bindgen]
pub fn read_logins(file: &[u8]) -> JsResult<LoginFile> {
    vault::read_logins(file).map(LoginFile).map_err(|error| fail(error.into()))
}

#[wasm_bindgen]
pub struct Session(client::Session);

#[wasm_bindgen]
impl Session {
    #[wasm_bindgen(constructor)]
    pub fn new(session_json: &str) -> JsResult<Session> {
        Ok(Session(serde_json::from_str(session_json)?))
    }

    pub fn sync_request(&self, replica: &mut Replica) -> JsResult<String> {
        sent(self.0.sync_request(&mut replica.0))
    }

    pub fn fetch_request(&self, replica: &mut Replica) -> JsResult<String> {
        sent(self.0.fetch_request(&mut replica.0))
    }

    pub fn theme_sync_request(&self, replica: &mut Replica) -> JsResult<String> {
        sent(self.0.theme_sync_request(&mut replica.0))
    }

    pub fn finish_sync(&self, replica: &mut Replica, response: &str) -> JsResult<String> {
        sent(self.0.finish_sync(&mut replica.0, &answer(response)?))
    }

    pub fn logout_request(&self) -> JsResult<String> {
        to_json(&self.0.logout_request())
    }

    pub fn logout_others_request(&self) -> JsResult<String> {
        to_json(&self.0.logout_others_request())
    }

    /// Asks for the account's sign-ins; `device` is this browser's name.
    pub fn devices_request(&self, device: &str) -> JsResult<String> {
        to_json(&self.0.devices_request(device))
    }

    /// `[{ id, name, signedInAt, lastUsedAt, current }]`, this browser
    /// first; `null` from a server too old to keep the list.
    pub fn devices(&self, response: &str) -> JsResult<String> {
        sent(self.0.devices(&answer(response)?))
    }

    /// Ends one other sign-in from the list.
    pub fn end_device_request(&self, id: &str) -> JsResult<String> {
        to_json(&self.0.end_device_request(id))
    }

    pub fn history_request(&self, id: &str) -> JsResult<String> {
        to_json(&self.0.history_request(id))
    }

    /// The request for the next page of versions, or `null` after the last.
    pub fn next_history_page_request(&self, id: &str, response: &str) -> JsResult<String> {
        sent(self.0.next_history_request(id, &answer(response)?))
    }

    /// Combines bounded response bodies without sending `u64` revisions
    /// through JavaScript numbers, which cannot represent all of them.
    pub fn combine_revision_pages(&self, responses: &str) -> JsResult<String> {
        let responses = serde_json::from_str::<Vec<String>>(responses)?
            .into_iter()
            .map(|response| answer(&response))
            .collect::<JsResult<Vec<_>>>()?;
        let response = self.0.combine_revision_pages(&responses).map_err(fail)?;
        to_json(&json!({ "status": response.status, "body": response.body }))
    }

    pub fn history(&self, replica: &Replica, id: &str, response: &str) -> JsResult<String> {
        sent(self.0.history(&replica.0, id, &answer(response)?))
    }

    /// The requests that remove from the server the data of a file deleted
    /// for good, as a JSON array; `history` is the combined answer of
    /// `history_request` and its pages.
    pub fn file_removal_requests(&self, replica: &mut Replica, id: &str, history: &str) -> JsResult<String> {
        sent(self.0.file_removal_requests(&mut replica.0, id, &answer(history)?))
    }

    /// Takes in their answers, a JSON array of them as `send` gave them.
    /// False when the server cannot remove data yet.
    pub fn finish_file_removal(&self, replica: &mut Replica, id: &str, responses: &str) -> JsResult<bool> {
        let responses = serde_json::from_str::<Vec<String>>(responses)?
            .into_iter()
            .map(|response| answer(&response))
            .collect::<JsResult<Vec<_>>>()?;
        self.0.finish_file_removal(&mut replica.0, id, &responses).map_err(fail)
    }

    /// Every version of a contact the server has; the request is `history_request`.
    pub fn contact_history(&self, replica: &Replica, id: &str, response: &str) -> JsResult<String> {
        sent(self.0.contact_history(&replica.0, id, &answer(response)?))
    }

    /// Every version of a login the server has; the request is `history_request`.
    pub fn login_history(&self, replica: &Replica, id: &str, response: &str) -> JsResult<String> {
        sent(self.0.login_history(&replica.0, id, &answer(response)?))
    }

    pub fn password_params_request(&self) -> JsResult<String> {
        to_json(&self.0.password_params_request())
    }

    pub fn password_request(&self, current: &str, new: &str, params: &str) -> JsResult<String> {
        sent(self.0.password_request(current, new, &answer(params)?))
    }

    pub fn account_request(&self) -> JsResult<String> {
        to_json(&self.0.account_request())
    }

    pub fn two_step_on(&self, response: &str) -> JsResult<bool> {
        self.0.two_step_on(&answer(response)?).map_err(fail)
    }

    /// As a number a page can use as it is; no account holds enough to lose any of it.
    pub fn stored_items(&self, response: &str) -> JsResult<Option<f64>> {
        Ok(self.0.stored_items(&answer(response)?).map_err(fail)?.map(|items| items as f64))
    }

    pub fn two_step_setup_request(&self, current: &str, params: &str) -> JsResult<String> {
        sent(self.0.two_step_setup_request(current, &answer(params)?))
    }

    pub fn two_step_setup(&self, response: &str) -> JsResult<String> {
        sent(self.0.two_step_setup(&answer(response)?))
    }

    pub fn two_step_enable_request(&self, code: &str) -> JsResult<String> {
        sent(self.0.two_step_enable_request(code))
    }

    pub fn two_step_disable_request(&self, code: &str) -> JsResult<String> {
        sent(self.0.two_step_disable_request(code))
    }
}

/// The tables in a note's text, for the editor to line up (see tables.rs).
#[wasm_bindgen]
pub fn table_layout(text: &str) -> JsResult<String> {
    to_json(&tables::layout(text))
}

/// The text of a new table, and of a new row.
#[wasm_bindgen]
pub fn table_skeleton(columns: u32) -> String {
    tables::skeleton(columns as usize)
}

#[wasm_bindgen]
pub fn table_row(columns: u32) -> String {
    tables::empty_row(columns as usize)
}

/// The sync in a few words: `{ text, kind }`, `kind` being "ok", "waiting" or "error".
#[wasm_bindgen]
pub fn sync_status(unsent: u32, syncing: bool, fetching: bool, offline: bool, problem: &str) -> JsResult<String> {
    to_json(&crate::client::sync_status(unsent as usize, syncing, fetching, offline, problem))
}

#[derive(serde::Deserialize)]
struct NoteChanges {
    title: Option<String>,
    text: Option<String>,
    tags: Option<Vec<String>>,
}

/// Tidies a tag as typed.
#[wasm_bindgen]
pub fn clean_tag(text: &str) -> String {
    notes::clean_tag(text)
}

fn query(json: &str) -> JsResult<Query> {
    Query::parse(json).ok_or_else(|| JsError::new("not a search"))
}

/// A search in words, and whether it says anything yet: `{ description, blank }`.
#[wasm_bindgen]
pub fn describe_query(json: &str) -> JsResult<String> {
    let query = query(json)?;
    to_json(&json!({ "description": query.describe(), "blank": query.is_blank() }))
}

#[wasm_bindgen]
pub struct Replica(crate::Replica);

#[wasm_bindgen]
pub struct FileUpload(crate::files::Manifest);

#[wasm_bindgen]
impl FileUpload {
    #[wasm_bindgen(constructor)]
    pub fn new(size: u64, mime: String) -> JsResult<FileUpload> {
        Ok(Self(crate::files::Manifest::new(size, mime)?))
    }
    pub fn push(&mut self, bytes: &[u8]) -> JsResult<Vec<u8>> {
        Ok(self.0.push(bytes)?)
    }
    pub fn last_hash(&self) -> Option<String> {
        self.0.chunks.last().cloned()
    }
    pub fn manifest(&self) -> JsResult<String> {
        to_json(&self.0)
    }
}

#[wasm_bindgen]
pub struct FileDownload(crate::files::Manifest);

#[wasm_bindgen]
impl FileDownload {
    #[wasm_bindgen(constructor)]
    pub fn new(manifest: &str) -> JsResult<FileDownload> {
        let m: crate::files::Manifest = serde_json::from_str(manifest)?;
        m.validate()?;
        Ok(Self(m))
    }

    pub fn read(&self, index: usize, bytes: &[u8]) -> JsResult<Vec<u8>> {
        Ok(self.0.read(index, bytes)?)
    }
}

#[wasm_bindgen]
impl Replica {
    pub fn file_manifest(&self, id: &str, key: &str) -> JsResult<String> {
        to_json(&self.0.file_manifest(id, key)?)
    }
    pub fn files(&self) -> JsResult<String> {
        to_json(&self.0.files())
    }
    pub fn delete_binned_file(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_binned_file(id, now as i64)?)
    }
    pub fn empty_file_bin(&mut self, now: f64) -> JsResult<()> {
        Ok(self.0.empty_file_bin(now as i64)?)
    }
    /// The files deleted for good whose data the server can remove now, as
    /// a JSON array of ids. Store what `drain_persist` gives after it.
    pub fn file_removals(&mut self) -> JsResult<String> {
        to_json(&self.0.file_removals())
    }
    pub fn save_file(&mut self, id: &str, fields: &str, now: f64) -> JsResult<String> {
        Ok(self.0.save_file(id, serde_json::from_str(fields)?, now as i64)?)
    }
    pub fn file_history(&self, id: &str, response: &str) -> JsResult<String> {
        let response = answer(response)?;
        if response.status != 200 {
            return Err(JsError::new("Unable to retrieve file history"));
        }
        let revisions = response.revision_page().map_err(fail)?.revisions;
        let mut history = vec![];
        for rev in revisions.into_iter().filter(|r| !r.deleted) {
            let item = self.0.decrypt(id, &rev.blob)?;
            if item.kind == "file" {
                history.push(json!({"rev":rev.rev,"at":rev.created_at,"fields":item.fields}));
            }
        }
        to_json(&history)
    }
}

#[wasm_bindgen]
impl Replica {
    /// `records_json` is what was stored from `drain_persist`: `[[key, value], ...]`.
    #[wasm_bindgen(constructor)]
    pub fn new(master_key: &str, records_json: &str) -> JsResult<Replica> {
        let records: Vec<(String, String)> = serde_json::from_str(records_json)?;
        let key = crypto::decode_key(master_key)?;
        Ok(Replica(crate::Replica::load(key, records.iter().map(|(k, v)| (k.as_str(), v.as_str())))?))
    }

    pub fn theme_id(&self) -> String {
        self.0.theme_id()
    }

    pub fn theme(&self) -> String {
        self.0.theme().into()
    }

    pub fn theme_revision(&self) -> f64 {
        self.0.theme_revision() as f64
    }

    pub fn load_theme(&mut self, response: &str) -> JsResult<()> {
        Ok(self.0.load_theme(answer(response)?.revision_page().map_err(fail)?)?)
    }

    pub fn set_theme(&mut self, theme: &str, now: f64) -> JsResult<()> {
        Ok(self.0.set_theme(theme, now as i64)?)
    }

    pub fn notes(&self) -> JsResult<String> {
        to_json(&self.0.notes())
    }

    pub fn bin(&self) -> JsResult<String> {
        to_json(&self.0.bin())
    }

    pub fn trash(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash(id, now as i64)?)
    }

    pub fn restore(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore(id, now as i64)?)
    }

    /// `ids_json` is a list of ids; the answer is how many notes it reached.
    pub fn trash_all(&mut self, ids_json: &str, now: f64) -> JsResult<u32> {
        let ids: Vec<String> = serde_json::from_str(ids_json)?;
        Ok(self.0.trash_all(&ids, now as i64)? as u32)
    }

    pub fn restore_all(&mut self, ids_json: &str, now: f64) -> JsResult<u32> {
        let ids: Vec<String> = serde_json::from_str(ids_json)?;
        Ok(self.0.restore_all(&ids, now as i64)? as u32)
    }

    /// Adds a tag to the notes, or takes it off them; how many changed.
    pub fn tag_all(&mut self, ids_json: &str, tag: &str, add: bool, now: f64) -> JsResult<u32> {
        let ids: Vec<String> = serde_json::from_str(ids_json)?;
        Ok(self.0.tag_all(&ids, tag, add, now as i64)? as u32)
    }

    pub fn empty_bin(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.empty_bin(now as i64)? as u32)
    }

    pub fn note(&self, id: &str) -> JsResult<Option<String>> {
        self.0.note(id).map(|note| to_json(&note)).transpose()
    }

    /// The ids of the notes a search finds.
    pub fn matching(&self, query_json: &str) -> JsResult<String> {
        to_json(&self.0.matching(&query(query_json)?))
    }

    pub fn tags(&self) -> JsResult<String> {
        to_json(&self.0.tags())
    }

    pub fn views(&self) -> JsResult<String> {
        to_json(&self.0.views())
    }

    pub fn settings(&self) -> JsResult<String> {
        to_json(&self.0.settings())
    }

    pub fn set_setting(&mut self, name: &str, value_json: &str, now: f64) -> JsResult<()> {
        Ok(self.0.set_setting(name, serde_json::from_str(value_json)?, now as i64)?)
    }

    /// What importing the backup would do, in words: `{ headline, facts, fresh, action }`.
    pub fn import_summary(&self, backup: &Backup) -> JsResult<String> {
        to_json(&self.0.import_summary(&backup.0))
    }

    /// Brings in the notes of the backup that are not here yet; says how many.
    pub fn import_notes(&mut self, backup: &Backup) -> JsResult<u32> {
        Ok(self.0.import_notes(&backup.0)? as u32)
    }

    /// A zip with one Markdown file per note; nothing in it is encrypted.
    pub fn export_zip(&self) -> Vec<u8> {
        self.0.export_zip()
    }

    pub fn logins(&self) -> JsResult<String> {
        to_json(&self.0.logins())
    }

    pub fn login_bin(&self) -> JsResult<String> {
        to_json(&self.0.login_bin())
    }

    pub fn login(&self, id: &str) -> JsResult<Option<String>> {
        self.0.login(id).map(|login| to_json(&login)).transpose()
    }

    /// What looking through every login finds: `[{ id, title, about, summary, groups }]`,
    /// each group `{ title, detail, logins }`.
    pub fn login_reports(&self) -> JsResult<String> {
        to_json(&self.0.login_reports())
    }

    /// The logins a search finds.
    pub fn find_logins(&self, text: &str) -> JsResult<String> {
        to_json(&self.0.find_logins(text))
    }

    /// Writes a login, a new one when `id` is empty; `typed_json` is
    /// `{ name, username, email, phone, password, url, totp, notes }`, with `kind` and
    /// `details` (`[{ key, value }]`) for a card, an identity, a note or an SSH key.
    /// Says which login it is.
    pub fn save_login(&mut self, id: &str, typed_json: &str, now: f64) -> JsResult<String> {
        let typed = serde_json::from_str(typed_json)?;
        self.0.save_login((!id.is_empty()).then_some(id), &typed, now as i64).map_err(|error| fail(error.into()))
    }

    pub fn trash_login(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash_login(id, now as i64)?)
    }

    pub fn restore_login(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore_login(id, now as i64)?)
    }

    pub fn empty_login_bin(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.empty_login_bin(now as i64)? as u32)
    }

    /// Puts a login back the way a version from its history had it;
    /// `version_json` is that version's `login`.
    pub fn revert_login(&mut self, id: &str, version_json: &str, now: f64) -> JsResult<()> {
        let typed = serde_json::from_str(version_json)?;
        self.0.revert_login(id, &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// What importing the file would do, in words: `{ headline, facts, fresh, action }`.
    pub fn login_import_summary(&self, file: &LoginFile) -> JsResult<String> {
        to_json(&self.0.login_import_summary(&file.0))
    }

    /// Brings in the logins of the file that are not here yet; says how many.
    pub fn import_logins(&mut self, file: &LoginFile, now: f64) -> JsResult<u32> {
        Ok(self.0.import_logins(&file.0, now as i64)? as u32)
    }

    pub fn task(&self, id: &str) -> JsResult<Option<String>> {
        self.0.task(id).map(|task| to_json(&task)).transpose()
    }

    /// The lists of tasks, by name: `[{ id, name, open }]`, `open` being how
    /// many are to do on `today`. The inbox is not one of them.
    pub fn task_lists(&self, today: &str) -> JsResult<String> {
        to_json(&self.0.task_lists(today)?)
    }

    /// What is to do in a list on `today`; the inbox is `""`. A task that
    /// shows from a later day is not among it.
    pub fn tasks_in(&self, list: &str, today: &str) -> JsResult<String> {
        to_json(&self.0.tasks_in(list, today)?)
    }

    /// The tasks of a list that show from a day after `today`.
    pub fn tasks_later_in(&self, list: &str, today: &str) -> JsResult<String> {
        to_json(&self.0.tasks_later_in(list, today)?)
    }

    /// Everything still to do, whether it shows yet or not.
    pub fn tasks_open(&self) -> JsResult<String> {
        to_json(&self.0.tasks_open())
    }

    pub fn tasks_done_in(&self, list: &str) -> JsResult<String> {
        to_json(&self.0.tasks_done_in(list))
    }

    /// Everything for `today` (`2026-03-31`, where the user is): due then or
    /// before, or showing from then or before.
    pub fn tasks_due(&self, today: &str) -> JsResult<String> {
        to_json(&self.0.tasks_due(today)?)
    }

    pub fn tasks_upcoming(&self, today: &str) -> JsResult<String> {
        to_json(&self.0.tasks_upcoming(today)?)
    }

    pub fn task_bin(&self) -> JsResult<String> {
        to_json(&self.0.task_bin())
    }

    /// Writes a task, a new one when `id` is empty; `typed_json` is
    /// `{ title, notes, list, due, from, repeat: { every, unit, afterDone } | null }`.
    /// Says which task it is.
    pub fn save_task(&mut self, id: &str, typed_json: &str, now: f64) -> JsResult<String> {
        let typed: tasks::Typed = serde_json::from_str(typed_json)?;
        self.0.save_task((!id.is_empty()).then_some(id), &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// Ticks a task off; one that repeats is due again instead.
    pub fn complete_task(&mut self, id: &str, now: f64, today: &str) -> JsResult<()> {
        Ok(self.0.complete_task(id, now as i64, today)?)
    }

    /// Takes a tick back: due, last done and showing from as they were before it.
    pub fn untick_task(&mut self, id: &str, due: &str, last_done: &str, from: &str, now: f64) -> JsResult<()> {
        Ok(self.0.untick_task(id, due, last_done, from, now as i64)?)
    }

    pub fn reopen_task(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.reopen_task(id, now as i64)?)
    }

    pub fn trash_task(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash_task(id, now as i64)?)
    }

    pub fn restore_task(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore_task(id, now as i64)?)
    }

    pub fn empty_task_bin(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.empty_task_bin(now as i64)? as u32)
    }

    /// Makes a list, when `id` is empty, or gives that one another name. Says which list it is.
    pub fn save_task_list(&mut self, id: &str, name: &str, now: f64) -> JsResult<String> {
        self.0.save_task_list((!id.is_empty()).then_some(id), name, now as i64).map_err(|error| fail(error.into()))
    }

    /// Every task that is not in the bin, as JSON. Nothing in it is encrypted.
    pub fn export_tasks_json(&self) -> String {
        self.0.export_tasks_json()
    }

    /// Deletes a list; its tasks go to the bin. Says how many.
    pub fn delete_task_list(&mut self, id: &str, now: f64) -> JsResult<u32> {
        Ok(self.0.delete_task_list(id, now as i64)? as u32)
    }

    /// Every contact that is not in the bin, by name.
    pub fn contacts(&self) -> JsResult<String> {
        to_json(&self.0.contacts())
    }

    pub fn contact_bin(&self) -> JsResult<String> {
        to_json(&self.0.contact_bin())
    }

    pub fn contact(&self, id: &str) -> JsResult<Option<String>> {
        self.0.contact(id).map(|contact| to_json(&contact)).transpose()
    }

    /// The contacts a search finds.
    pub fn find_contacts(&self, text: &str) -> JsResult<String> {
        to_json(&self.0.find_contacts(text))
    }

    /// Writes a contact, a new one when `id` is empty; `typed_json` is
    /// `{ given, family, middle, nickname, company, job, phones, emails, websites,
    /// addresses, birthday, notes }`. Says which contact it is.
    pub fn save_contact(&mut self, id: &str, typed_json: &str, now: f64) -> JsResult<String> {
        let typed: contacts::Typed = serde_json::from_str(typed_json)?;
        self.0.save_contact((!id.is_empty()).then_some(id), &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// Says that a contact is the user's own card, or no longer is. One at
    /// most is; it leads the list and has `me` set.
    pub fn set_my_contact(&mut self, id: &str, mine: bool, now: f64) -> JsResult<()> {
        Ok(self.0.set_my_contact(id, mine, now as i64)?)
    }

    pub fn trash_contact(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash_contact(id, now as i64)?)
    }

    pub fn restore_contact(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore_contact(id, now as i64)?)
    }

    pub fn empty_contact_bin(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.empty_contact_bin(now as i64)? as u32)
    }

    /// Puts a contact back the way a version from its history had it;
    /// `version_json` is that version's `contact`.
    pub fn revert_contact(&mut self, id: &str, version_json: &str, now: f64) -> JsResult<()> {
        let typed: contacts::Typed = serde_json::from_str(version_json)?;
        self.0.revert_contact(id, &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// What importing the file would do: `{ headline, facts, fresh, action }`.
    pub fn contact_import_summary(&self, file: &ContactFile) -> JsResult<String> {
        to_json(&self.0.contact_import_summary(&file.0))
    }

    /// Brings in the contacts of the file that are not here yet; says how many.
    pub fn import_contacts(&mut self, file: &ContactFile, now: f64) -> JsResult<u32> {
        Ok(self.0.import_contacts(&file.0, now as i64)? as u32)
    }

    /// Every contact as a vCard file; nothing in it is encrypted.
    pub fn export_contacts_vcf(&self) -> String {
        self.0.export_contacts_vcf()
    }

    pub fn book(&self, id: &str) -> JsResult<Option<String>> {
        self.0.book(id).map(|book| to_json(&book)).transpose()
    }

    /// The books that are not in the bin: those of a shelf ("want",
    /// "reading", "read"), or all of them for ""; with `tag`, those that
    /// carry it; with `text`, those a search finds.
    pub fn books(&self, shelf_name: &str, tag: &str, text: &str) -> JsResult<String> {
        to_json(&self.0.books(shelf(shelf_name)?, tag, text))
    }

    /// The books that are not in the bin and fit `listing_json`, in its
    /// order: `{ shelf, tag, genre, text, query, sort, descending }`, each
    /// of them optional. `sort` is "shelf" (the shelf's own order),
    /// "title", "author", "year", "pages", "rating", "added" or "finished";
    /// `query` is a search as `describe_book_query` takes one.
    pub fn list_books(&self, listing_json: &str) -> JsResult<String> {
        let listing = books::Listing::parse(listing_json).map_err(|error| fail(error.into()))?;
        to_json(&self.0.list_books(&listing))
    }

    /// The genres the books are of, by name: `[{ genre, count }]`.
    pub fn book_genres(&self) -> JsResult<String> {
        to_json(&self.0.book_genres())
    }

    /// The saved searches, by name: `[{ id, name, query, description,
    /// count, sort, descending }]`.
    pub fn book_views(&self) -> JsResult<String> {
        to_json(&self.0.book_views())
    }

    /// Saves a search under a name, with the order its books are shown in;
    /// a new view when `id` is empty. `view_json` is `{ name, query, sort,
    /// descending }`; of a view that is there already, what is left out of
    /// it stays as it is now. Says which view it is.
    pub fn save_book_view(&mut self, id: &str, view_json: &str, now: f64) -> JsResult<String> {
        let id = Some(id).filter(|id| !id.is_empty());
        let typed = books::TypedView::parse(view_json).map_err(|error| fail(error.into()))?;
        self.0.save_book_view(id, &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// A genre as the list of genres writes it, however it is written
    /// here; nothing when no book is of it.
    pub fn book_genre(&self, name: &str) -> Option<String> {
        self.0.book_genre(name)
    }

    /// Deletes a view for good; the books it shows are not touched.
    pub fn delete_book_view(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_book_view(id, now as i64)?)
    }

    pub fn book_bin(&self) -> JsResult<String> {
        to_json(&self.0.book_bin())
    }

    /// How many books stand where: `{ want, reading, read, quotes, binned }`.
    pub fn book_counts(&self) -> JsResult<String> {
        to_json(&self.0.book_counts())
    }

    /// The tags the books carry, by name: `[{ tag, count }]`.
    pub fn book_tags(&self) -> JsResult<String> {
        to_json(&self.0.book_tags())
    }

    /// Writes a book, a new one when `id` is empty; `typed_json` is
    /// `{ title, authors, publisher, year, pages, isbn, language, genres, tags,
    /// rating, notes, readings: [{ id, start, finish, done }], untouched }`.
    /// Without `readings` they stay as they are, and so do the fields
    /// `untouched` names, those the form left as it found them. Says which
    /// book it is.
    pub fn save_book(&mut self, id: &str, typed_json: &str, now: f64) -> JsResult<String> {
        let typed: books::Typed = serde_json::from_str(typed_json)?;
        self.0.save_book((!id.is_empty()).then_some(id), &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// Starts reading a book on `today` (`2026-03-31`, where the user is).
    pub fn start_reading(&mut self, id: &str, today: &str, now: f64) -> JsResult<()> {
        self.0.start_reading(id, today, now as i64).map_err(|error| fail(error.into()))
    }

    /// The book was read to the end on `day`; an empty one for a day nobody remembers.
    pub fn finish_reading(&mut self, id: &str, day: &str, now: f64) -> JsResult<()> {
        self.0.finish_reading(id, day, now as i64).map_err(|error| fail(error.into()))
    }

    /// Puts a book that is being read back where it was.
    pub fn stop_reading(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.stop_reading(id, now as i64)?)
    }

    /// Makes a book's readings (`readings_json`) and the page it was read
    /// to (0 for none) what they were before.
    pub fn restore_readings(&mut self, id: &str, readings_json: &str, page: u32, now: f64) -> JsResult<()> {
        let readings: Vec<books::Reading> = serde_json::from_str(readings_json)?;
        self.0.restore_readings(id, &readings, Some(page), now as i64).map_err(|error| fail(error.into()))
    }

    /// Says which page a book has been read to; 0 for none.
    pub fn set_book_page(&mut self, id: &str, page: u32, now: f64) -> JsResult<()> {
        self.0.set_book_page(id, Some(page), now as i64).map_err(|error| fail(error.into()))
    }

    /// Gives a book half a star to five stars (`3.5`); 0 takes them away.
    pub fn rate_book(&mut self, id: &str, stars: f64, now: f64) -> JsResult<()> {
        self.0.rate_book(id, Some(books::Stars::of(stars)), now as i64).map_err(|error| fail(error.into()))
    }

    pub fn trash_book(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash_book(id, now as i64)?)
    }

    pub fn restore_book(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore_book(id, now as i64)?)
    }

    /// Puts several books in the bin, given as a JSON array of ids; gives
    /// back the ids of those that went, as JSON: the ones to restore.
    pub fn trash_books(&mut self, ids_json: &str, now: f64) -> JsResult<String> {
        let ids: Vec<String> = serde_json::from_str(ids_json)?;
        Ok(serde_json::to_string(&self.0.trash_books(&ids, now as i64)?)?)
    }

    /// Takes several books back out of the bin; says how many came back.
    pub fn restore_books(&mut self, ids_json: &str, now: f64) -> JsResult<u32> {
        let ids: Vec<String> = serde_json::from_str(ids_json)?;
        Ok(self.0.restore_books(&ids, now as i64)? as u32)
    }

    /// Deletes what is in the books' bin for good; says how many books and quotes went.
    pub fn empty_book_bin(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.empty_book_bin(now as i64)? as u32)
    }

    pub fn quote(&self, id: &str) -> JsResult<Option<String>> {
        self.0.quote(id).map(|quote| to_json(&quote)).transpose()
    }

    /// The quotes kept out of a book, in the order they were written down.
    pub fn quotes_of(&self, book: &str) -> JsResult<String> {
        to_json(&self.0.quotes_of(book))
    }

    /// Every quote, the latest first; with `text`, those a search finds.
    pub fn quotes(&self, text: &str) -> JsResult<String> {
        to_json(&self.0.quotes(text))
    }

    /// The quotes that are in the bin on their own.
    pub fn quote_bin(&self) -> JsResult<String> {
        to_json(&self.0.quote_bin())
    }

    /// Writes a quote: a new one out of `book` when `id` is empty, else
    /// that one changed. Says which quote it is.
    pub fn save_quote(&mut self, id: &str, book: &str, text: &str, page: &str, now: f64) -> JsResult<String> {
        self.0
            .save_quote((!id.is_empty()).then_some(id), book, text, page, now as i64)
            .map_err(|error| fail(error.into()))
    }

    pub fn trash_quote(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash_quote(id, now as i64)?)
    }

    pub fn restore_quote(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore_quote(id, now as i64)?)
    }

    /// A book's cover as an address a page can show (`data:image/jpeg;base64,…`), if it has one.
    pub fn book_cover(&self, book: &str) -> Option<String> {
        self.0.book_cover(book).map(|cover| cover.data_url())
    }

    /// Gives a book a cover: a JPEG, PNG or WebP picture the app has made small.
    pub fn set_book_cover(&mut self, book: &str, picture: &[u8], now: f64) -> JsResult<()> {
        self.0.set_book_cover(book, picture, now as i64).map_err(|error| fail(error.into()))
    }

    pub fn remove_book_cover(&mut self, book: &str, now: f64) -> JsResult<()> {
        Ok(self.0.remove_book_cover(book, now as i64)?)
    }

    /// The photos kept with a book, in the order they were added:
    /// `[{ id, book, bookTitle, mime, size, createdAt, unsent }]`.
    pub fn photos_of(&self, book: &str) -> JsResult<String> {
        to_json(&self.0.photos_of(book))
    }

    /// Every photo of a book that is not in the bin, the newest first.
    pub fn book_photos(&self) -> JsResult<String> {
        to_json(&self.0.book_photos())
    }

    /// The small picture of a photo as an address a page can show.
    pub fn book_photo_thumb(&self, id: &str) -> Option<String> {
        self.0.book_photo_thumb(id).map(|thumb| thumb.data_url())
    }

    /// What `FileDownload` reads the photo itself with. It holds the
    /// photo's key: it is not to leave the page.
    pub fn book_photo_manifest(&self, id: &str) -> JsResult<String> {
        to_json(&self.0.book_photo_manifest(id)?)
    }

    /// Keeps a photo with a book: `manifest_json` is what `FileUpload`
    /// gave once the photo's chunks were sent, `thumb` the small picture
    /// of it the page made. Says which photo it is.
    pub fn add_book_photo(&mut self, book: &str, manifest_json: &str, thumb: &[u8], now: f64) -> JsResult<String> {
        let manifest: crate::files::Manifest = serde_json::from_str(manifest_json)?;
        self.0.add_book_photo(book, &manifest, thumb, now as i64).map_err(|error| fail(error.into()))
    }

    /// Deletes a photo for good. What the server keeps of it goes with
    /// `file_removals`, once the deletion has synced.
    pub fn delete_book_photo(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_book_photo(id, now as i64)?)
    }

    /// Deletes for good the covers and photos of books whose deletion this
    /// device has seen the server take or hand out; says how many went.
    /// For after a sync.
    pub fn drop_lost_book_parts(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.drop_lost_book_parts(now as i64)? as u32)
    }

    /// Begins an upload whose chunks are written down as they are sent, so
    /// that the server can be asked to remove them if it never finishes.
    /// Says under which name.
    pub fn begin_upload(&mut self) -> JsResult<String> {
        Ok(self.0.begin_upload()?)
    }

    /// Writes down a chunk the upload is about to send. Store the replica
    /// before sending it.
    pub fn upload_sends(&mut self, upload: &str, chunk: &str) -> JsResult<()> {
        Ok(self.0.upload_sends(upload, chunk)?)
    }

    /// The upload is over; `kept` when an item names its chunks now.
    /// Otherwise they are removed with `file_removals`.
    pub fn end_upload(&mut self, upload: &str, kept: bool) {
        self.0.end_upload(upload, kept)
    }

    /// Makes the lists of uploads here what is stored, for a tab that read
    /// the records while another was still at work on them. `records_json`
    /// is everything stored now, `[[key, value], ...]`, read once the other
    /// tab has stopped and stored all it had. Before that, nothing an
    /// upload's list names is asked to be removed.
    pub fn adopt_uploads(&mut self, records_json: &str) -> JsResult<()> {
        let records: Vec<(String, String)> = serde_json::from_str(records_json)?;
        Ok(self.0.adopt_uploads(records.iter().map(|(k, v)| (k.as_str(), v.as_str())))?)
    }

    /// Reads Open Library's answers to `book_lookup_requests`, a list in the
    /// order of the questions: `[{ title, authors, publisher, year, pages,
    /// isbn, language, genres, coverUrl, known }]`, `known` being the id of a book
    /// here that is the same one.
    pub fn read_book_lookup(&self, responses: &str) -> JsResult<String> {
        let responses: Vec<client::Response> = serde_json::from_str(responses)?;
        sent(self.0.read_book_lookup(&responses))
    }

    /// What importing the file would do: `{ headline, facts, fresh, action }`.
    pub fn book_import_summary(&self, file: &BookFile) -> JsResult<String> {
        to_json(&self.0.book_import_summary(&file.0))
    }

    /// Brings in the books of the file that are not here yet; says how many.
    pub fn import_books(&mut self, file: &BookFile, now: f64) -> JsResult<u32> {
        Ok(self.0.import_books(&file.0, now as i64)? as u32)
    }

    pub fn import_book_ids(&mut self, file: &BookFile, now: f64) -> JsResult<String> {
        to_json(&self.0.import_book_ids(&file.0, now as i64)?)
    }

    pub fn missing_imported_covers(&self) -> JsResult<String> {
        to_json(&self.0.missing_imported_covers())
    }

    pub fn imported_cover_query(&self, id: &str, by_title: bool) -> Option<String> {
        self.0.imported_cover_query(id, by_title)
    }

    pub fn imported_cover_url(&self, id: &str, query: &str, body: &str) -> JsResult<Option<String>> {
        Ok(self.0.imported_cover_url(id, query, body)?)
    }

    pub fn save_imported_cover(&mut self, id: &str, query: &str, picture: &[u8], now: f64) -> JsResult<bool> {
        Ok(self.0.save_imported_cover(id, query, picture, now as i64)?)
    }

    /// Every book that is not in the bin, as JSON. Nothing in it is encrypted.
    pub fn export_books_json(&self) -> String {
        self.0.export_books_json()
    }

    // ---- recipes ----

    /// One recipe: `{ id, title, source, servings, prepMinutes, cookMinutes,
    /// totalMinutes, ingredients, steps, notes, tags, nutrition, origin,
    /// picture, photos, createdAt, updatedAt, conflictOf, unsent, trashedAt }`.
    pub fn recipe(&self, id: &str) -> JsResult<Option<String>> {
        self.0.recipe(id).map(|recipe| to_json(&recipe)).transpose()
    }

    /// The recipes that are not in the bin and fit `listing_json`, in its
    /// order: `{ tag, text, query, sort, descending }`, all of it optional.
    pub fn list_recipes(&self, listing_json: &str) -> JsResult<String> {
        let listing = recipes::Listing::parse(listing_json).map_err(|error| fail(error.into()))?;
        to_json(&self.0.list_recipes(&listing))
    }

    pub fn recipe_bin(&self) -> JsResult<String> {
        to_json(&self.0.recipe_bin())
    }

    /// How many there are: `{ recipes, photos, binned }`.
    pub fn recipe_counts(&self) -> JsResult<String> {
        to_json(&self.0.recipe_counts())
    }

    /// The tags the recipes carry, by name: `[{ tag, count }]`.
    pub fn recipe_tags(&self) -> JsResult<String> {
        to_json(&self.0.recipe_tags())
    }

    /// Writes a recipe, a new one when `id` is empty; `typed_json` is
    /// `{ title, source, servings, prepMinutes, cookMinutes, ingredients,
    /// steps, notes, tags, nutrition, origin, untouched }`. Says which
    /// recipe it is.
    pub fn save_recipe(&mut self, id: &str, typed_json: &str, now: f64) -> JsResult<String> {
        let typed: recipes::Typed = serde_json::from_str(typed_json)?;
        self.0.save_recipe((!id.is_empty()).then_some(id), &typed, now as i64).map_err(|error| fail(error.into()))
    }

    /// A recipe's ingredients with their amounts for so many servings.
    pub fn recipe_ingredients(&self, id: &str, servings: u32) -> JsResult<String> {
        to_json(&self.0.recipe_ingredients(id, servings)?)
    }

    /// Says which of a recipe's photos is shown for it.
    pub fn set_recipe_picture(&mut self, id: &str, photo: &str, now: f64) -> JsResult<()> {
        Ok(self.0.set_recipe_picture(id, photo, now as i64)?)
    }

    pub fn trash_recipe(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.trash_recipe(id, now as i64)?)
    }

    pub fn restore_recipe(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.restore_recipe(id, now as i64)?)
    }

    /// Deletes what is in the recipes' bin for good; says how many recipes went.
    pub fn empty_recipe_bin(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.empty_recipe_bin(now as i64)? as u32)
    }

    /// Deletes for good the photos of recipes whose deletion this device
    /// has seen; says how many went. For after a sync.
    pub fn drop_lost_recipe_parts(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.drop_lost_recipe_parts(now as i64)? as u32)
    }

    /// The saved searches of the recipes, by name: `[{ id, name, query,
    /// description, count, sort, descending }]`.
    pub fn recipe_views(&self) -> JsResult<String> {
        to_json(&self.0.recipe_views())
    }

    /// Saves a search of the recipes under a name, a new one when `id` is
    /// empty; `view_json` is `{ name, query, sort, descending }`, each left
    /// out when the form did not touch it. Says which view it is.
    pub fn save_recipe_view(&mut self, id: &str, view_json: &str, now: f64) -> JsResult<String> {
        let id = (!id.is_empty()).then_some(id);
        let typed = recipes::TypedView::parse(view_json).map_err(|error| fail(error.into()))?;
        self.0.save_recipe_view(id, &typed, now as i64).map_err(|error| fail(error.into()))
    }

    pub fn delete_recipe_view(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_recipe_view(id, now as i64)?)
    }

    /// The photos kept with a recipe, in the order they were added:
    /// `[{ id, recipe, recipeTitle, role, mime, size, createdAt, unsent }]`.
    pub fn recipe_photos_of(&self, recipe: &str) -> JsResult<String> {
        to_json(&self.0.recipe_photos_of(recipe))
    }

    /// Every photo of a recipe that is not in the bin, the newest first.
    pub fn recipe_photos(&self) -> JsResult<String> {
        to_json(&self.0.recipe_photos())
    }

    /// The small picture of a photo as an address a page can show.
    pub fn recipe_photo_thumb(&self, id: &str) -> Option<String> {
        self.0.recipe_photo_thumb(id).map(|thumb| thumb.data_url())
    }

    /// What `FileDownload` reads the photo itself with. It holds the
    /// photo's key: it is not to leave the page.
    pub fn recipe_photo_manifest(&self, id: &str) -> JsResult<String> {
        to_json(&self.0.recipe_photo_manifest(id)?)
    }

    /// Keeps a photo with a recipe: `manifest_json` is what `FileUpload`
    /// gave once the photo's chunks were sent, `thumb` the small picture
    /// of it the page made, `role` "page" for what the recipe was read
    /// from and "dish" for anything else. Says which photo it is.
    pub fn add_recipe_photo(
        &mut self,
        recipe: &str,
        manifest_json: &str,
        thumb: &[u8],
        role: &str,
        now: f64,
    ) -> JsResult<String> {
        let manifest: crate::files::Manifest = serde_json::from_str(manifest_json)?;
        let role = recipes::Role::named(role);
        self.0.add_recipe_photo(recipe, &manifest, thumb, role, now as i64).map_err(|error| fail(error.into()))
    }

    /// Deletes a photo for good. What the server keeps of it goes with
    /// `file_removals`, once the deletion has synced.
    pub fn delete_recipe_photo(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_recipe_photo(id, now as i64)?)
    }

    /// The account's settings for recipes: `{ language, model,
    /// modelAvailable, hasKey, keyEnding }`. The key itself is not handed out.
    pub fn recipe_settings(&self) -> JsResult<String> {
        to_json(&self.0.recipe_settings())
    }

    pub fn set_recipe_language(&mut self, language: &str, now: f64) -> JsResult<()> {
        self.0.set_recipe_language(language, now as i64).map_err(|error| fail(error.into()))
    }

    /// The models a recipe can be read by, grouped by provider: those each
    /// provider last said it has, as `[{ id, name }]`.
    pub fn recipe_models(&self) -> JsResult<String> {
        let models = self.0.recipe_models();
        to_json(&models.iter().map(|model| json!({ "id": model.id, "name": model.name })).collect::<Vec<_>>())
    }

    /// The model to begin with of a provider: OpenAI, or else Anthropic.
    pub fn default_recipe_model(&self, openai: bool) -> String {
        self.0.default_recipe_model(if openai { recipes::Provider::OpenAi } else { recipes::Provider::Anthropic })
    }

    /// What a model is called, whether or not it is still there; its id
    /// where nothing more is known.
    pub fn recipe_model_name(&self, id: &str) -> String {
        self.0.recipe_model_name(id)
    }

    /// What to send to hear which models there are now, a GET to each
    /// provider a key is kept for: `[{ url, headers: [{ name, value }],
    /// number }]`. Each holds that provider's key and goes to it alone;
    /// `number` is not sent.
    pub fn recipe_model_requests(&mut self) -> JsResult<String> {
        to_json(&self.0.recipe_model_requests(true))
    }

    /// Keeps the models in the answer to one of `recipe_model_requests`,
    /// on this device alone. Says whether that changed anything; an answer
    /// that is no list of models changes nothing.
    pub fn take_recipe_models(&mut self, request_json: &str, response_json: &str, now: f64) -> JsResult<bool> {
        let request: recipes::ListRequest = serde_json::from_str(request_json)?;
        Ok(self.0.take_recipe_models(&request, &answer(response_json)?, now as i64))
    }

    pub fn set_recipe_model(&mut self, model: &str, now: f64) -> JsResult<()> {
        self.0.set_recipe_model(model, now as i64).map_err(|error| fail(error.into()))
    }

    /// Keeps the key recipes are read with; an empty one forgets it.
    pub fn set_recipe_key(&mut self, key: &str, now: f64) -> JsResult<()> {
        self.0.set_recipe_key(key, now as i64).map_err(|error| fail(error.into()))
    }

    /// What to send to have a recipe read: `{ url, headers: [{ name,
    /// value }], body, source }`, a POST. `source` is "paper", "dish",
    /// "text" or "link"; `text` the pasted text, the page's address, or a
    /// word about the pictures. The pictures come one after the other in
    /// `bytes`, each as long as `sizes` says and of the kind `mimes` names
    /// (separated by commas). It holds the account's key and goes to the
    /// model's provider alone. Fails, with the reason, when there is
    /// nothing to read or no key.
    pub fn scan_recipe_request(
        &self,
        source: &str,
        text: &str,
        mimes: &str,
        bytes: &[u8],
        sizes: &[u32],
    ) -> JsResult<String> {
        let source = match source {
            "paper" => recipes::Origin::Paper,
            "dish" => recipes::Origin::Dish,
            "text" => recipes::Origin::Text,
            "link" => recipes::Origin::Link,
            _ => recipes::Origin::Typed,
        };
        let mut pictures = Vec::new();
        let mut rest = bytes;
        for (mime, size) in mimes.split(',').filter(|mime| !mime.is_empty()).zip(sizes) {
            let (picture, more) = rest.split_at_checked(*size as usize).ok_or_else(|| JsError::new("not pictures"))?;
            pictures.push(recipes::Picture { mime: mime.into(), bytes: picture.into() });
            rest = more;
        }
        let scan = recipes::Scan { source, pictures, text: text.into() };
        to_json(&self.0.scan_request(&scan, true).map_err(|error| fail(error.into()))?)
    }

    /// Every recipe that is not in the bin, as JSON. Nothing in it is encrypted.
    pub fn export_recipes_json(&self) -> String {
        self.0.export_recipes_json()
    }

    pub fn finance_report(&self, plan: &str) -> JsResult<String> {
        Ok(self.0.finance_report(plan)?)
    }

    pub fn save_finance(&mut self, id: &str, revision: &str, input: &str, now: f64) -> JsResult<String> {
        Ok(self.0.save_finance(id, revision, input, now as i64)?)
    }

    pub fn delete_finance(&mut self, id: &str, revision: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_finance(id, revision, now as i64)?)
    }

    /// The accounts whose repositories are shown, without their tokens.
    pub fn repo_accounts(&self) -> JsResult<String> {
        to_json(&self.0.repo_accounts())
    }

    /// Writes an account with GitHub or GitLab, a new one when `id` is
    /// empty; `typed_json` is `{ provider, host, name, token }`. Says which
    /// account it is.
    pub fn save_repo_account(&mut self, id: &str, typed_json: &str, now: f64) -> JsResult<String> {
        let typed: repos::Typed = serde_json::from_str(typed_json)?;
        self.0.save_repo_account((!id.is_empty()).then_some(id), &typed, now as i64).map_err(|error| fail(error.into()))
    }

    pub fn delete_repo_account(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_repo_account(id, now as i64)?)
    }

    /// The request that lists an account's repositories, to send to the
    /// provider; `after` is the `next` of the answer before, empty at first.
    pub fn repos_request(&self, id: &str, after: &str) -> JsResult<String> {
        to_json(&self.0.repos_request(id, (!after.is_empty()).then_some(after))?)
    }

    /// Reads the provider's answer: `{ login, repos, next }`.
    pub fn repos_page(&self, id: &str, response: &str) -> JsResult<String> {
        sent(self.0.repos_page(id, &answer(response)?))
    }

    /// Every repository by name, with how its copies compare; `loaded_json`
    /// is `[{ account, repos, partial }]`, the accounts that were read,
    /// `partial` for one that is still being read.
    pub fn repo_overview(&self, loaded_json: &str) -> JsResult<String> {
        let loaded: Vec<repos::Loaded> = serde_json::from_str(loaded_json)?;
        to_json(&self.0.repo_overview(&loaded))
    }

    /// Seals what the providers last said, for the app to keep in the
    /// browser; `cached_json` is `[{ account, login, at, cut, repos }]`.
    pub fn seal_repo_cache(&self, cached_json: &str) -> JsResult<String> {
        let cached: Vec<repos::Cached> = serde_json::from_str(cached_json)?;
        Ok(self.0.seal_repo_cache(&cached)?)
    }

    /// What `seal_repo_cache` sealed, for the accounts that are still
    /// there; an empty list when it cannot be read.
    pub fn open_repo_cache(&self, sealed: &str) -> JsResult<String> {
        to_json(&self.0.open_repo_cache(sealed))
    }

    /// Bringing one copy of a repository up to date with another, as a
    /// line for a terminal; `from_json` and `to_json` are `{ account, path }`,
    /// `branch` the default branch of the first. No token is in it.
    pub fn repo_update_command(&self, from_json: &str, to_json: &str, branch: &str) -> JsResult<String> {
        let from: crate::repo_update::Place = serde_json::from_str(from_json)?;
        let to: crate::repo_update::Place = serde_json::from_str(to_json)?;
        self.0.repo_update_command(&from, &to, branch).map_err(|error| fail(error.into()))
    }

    /// Every login as a CSV file; nothing in it is encrypted.
    pub fn export_logins_csv(&self) -> String {
        self.0.export_logins_csv()
    }

    pub fn export_vault_json(&self) -> String {
        self.0.export_vault_json()
    }

    pub fn export_repo_accounts_json(&self) -> String {
        self.0.export_repo_accounts_json()
    }

    pub fn linking_to(&self, id: &str) -> JsResult<String> {
        to_json(&self.0.linking_to(id))
    }

    pub fn unsent(&self) -> u32 {
        self.0.unsent() as u32
    }

    /// A new note; gives back its id.
    pub fn create_note(&mut self, title: &str, text: &str, tags_json: &str, now: f64) -> JsResult<String> {
        let tags: Vec<String> = serde_json::from_str(tags_json)?;
        Ok(self.0.create_note(title, text, &tags, now as i64)?)
    }

    /// Changes some of a note: `changes_json` is `{ title, text, tags }`,
    /// and what it leaves out stays as it is. Says whether anything changed.
    pub fn edit_note(&mut self, id: &str, changes_json: &str, now: f64) -> JsResult<bool> {
        let changes: NoteChanges = serde_json::from_str(changes_json)?;
        Ok(self.0.edit_note(id, changes.title, changes.text, changes.tags, now as i64)?)
    }

    /// Saves a search under a name; an empty `id` makes a new view. Gives back the view's id.
    pub fn save_view(&mut self, id: &str, name: &str, query_json: &str, now: f64) -> JsResult<String> {
        Ok(self.0.save_view(Some(id).filter(|id| !id.is_empty()), name, query_json, now as i64)?)
    }

    /// Deletes a view for good. Notes go through `trash` instead.
    pub fn delete_view(&mut self, id: &str, now: f64) -> JsResult<()> {
        Ok(self.0.delete_view(id, now as i64)?)
    }

    /// Turns links written with a title into links by id; says how many notes changed.
    pub fn convert_title_links(&mut self, now: f64) -> JsResult<u32> {
        Ok(self.0.convert_title_links(now as i64)? as u32)
    }

    pub fn drain_persist(&mut self) -> JsResult<String> {
        to_json(&self.0.drain_persist()?)
    }
}
