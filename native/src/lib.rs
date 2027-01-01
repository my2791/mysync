//! The mysync core as a native app sees it.
//!
//! Swift (and later Kotlin) code is generated from this file. It adds nothing
//! of its own: every rule is the core's, and this only gives the core's types
//! a shape those languages can hold. The browser has the same thing in
//! `core/src/wasm.rs`.
//!
//! An app does three things itself: it draws the screens, it stores the
//! records [`Replica::drain_persist`] hands it, and it carries each
//! [`Request`] to the server and brings the [`Response`] back.

use mysync_core::{
    books, client, contacts, crypto, import, notes, passkeys, recipes, repo_update, reports, repos, tables, tasks,
    vault,
};
use std::sync::{Arc, Mutex, MutexGuard};

uniffi::setup_scaffolding!();

/// Why something did not work, in words fit to show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum MysyncError {
    #[error("{message}")]
    Failed {
        /// The server's status code; 0 when this is not the server's answer.
        status: u16,
        message: String,
        /// The server could not be reached: nothing is wrong, try again later.
        unreachable: bool,
        /// Signing in needs the code from the authenticator app.
        code_required: bool,
        /// The code from the authenticator app was not accepted.
        wrong_code: bool,
    },
}

impl From<client::Failure> for MysyncError {
    fn from(failure: client::Failure) -> MysyncError {
        MysyncError::Failed {
            status: failure.status,
            message: failure.message,
            unreachable: failure.unreachable,
            code_required: failure.code_required,
            wrong_code: failure.wrong_code,
        }
    }
}

impl From<mysync_core::Error> for MysyncError {
    fn from(error: mysync_core::Error) -> MysyncError {
        client::Failure::from(error).into()
    }
}

type Result<T> = std::result::Result<T, MysyncError>;

fn invalid(what: impl std::fmt::Display) -> MysyncError {
    mysync_core::Error::Invalid(what.to_string()).into()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere must not make the notes unreachable for good.
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn query(json: &str) -> Result<notes::Query> {
    notes::Query::parse(json).ok_or_else(|| invalid("not a search"))
}

// ---------------------------------------------------------------- records

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Note {
    pub id: String,
    pub text: String,
    /// What the user typed as the title; may be empty.
    pub own_title: String,
    /// What to show as the title.
    pub title: String,
    pub untitled: bool,
    /// The beginning of the text, on one line, for lists.
    pub preview: String,
    pub tags: Vec<String>,
    /// Milliseconds since 1970.
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the note it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the note is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

impl From<notes::Note> for Note {
    fn from(note: notes::Note) -> Note {
        Note {
            id: note.id,
            text: note.text,
            own_title: note.own_title,
            title: note.title,
            untitled: note.untitled,
            preview: note.preview,
            tags: note.tags,
            created_at: note.created_at,
            updated_at: note.updated_at,
            conflict_of: note.conflict_of,
            unsent: note.unsent,
            trashed_at: note.trashed_at,
        }
    }
}

fn all(notes: Vec<notes::Note>) -> Vec<Note> {
    notes.into_iter().map(Note::from).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TagCount {
    pub tag: String,
    pub count: u32,
}

/// A saved search. `query_json` is missing when what was stored cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    pub query_json: Option<String>,
    /// The search in words.
    pub description: String,
    /// How many notes it finds.
    pub count: u32,
}

/// One sign-in of the account, for its list of them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Milliseconds since 1970, by the server's clock.
    pub signed_in_at: i64,
    /// To within a few minutes; None when the server has not seen it since
    /// it began to keep track.
    pub last_used_at: Option<i64>,
    /// The sign-in that asked: this device.
    pub current: bool,
}

/// The account's settings, the same on every device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Settings {
    pub typing_assistance: bool,
    /// Let a book be given half a star. Off at the start.
    pub half_stars: bool,
}

/// What importing a backup would do, in words fit to show before it is confirmed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ImportSummary {
    pub headline: String,
    pub facts: Vec<String>,
    /// How many notes are not here yet.
    pub fresh: u32,
    /// What the button that imports says.
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueryInfo {
    pub description: String,
    pub blank: bool,
}

/// One record of the device's own storage; the value is already encrypted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StoredRecord {
    pub key: String,
    pub value: String,
}

/// A change to the device's own storage. No value means: remove the record.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StorageChange {
    pub key: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Conflict {
    /// The note, which now holds the other device's version.
    pub id: String,
    /// A new note holding this device's version.
    pub copy_id: String,
}

/// What a sync changed, for the app to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncOutcome {
    pub pushed: u32,
    pub changed: Vec<String>,
    pub merged: Vec<String>,
    pub conflicts: Vec<Conflict>,
    pub unreadable: Vec<String>,
    pub refused: Vec<String>,
    pub server_rolled_back: bool,
    /// There is more to send or to fetch: sync again right away.
    pub more: bool,
    /// What the notes app should tell the user about this sync; empty when nothing.
    pub note_notice: String,
    /// The same for the password vault.
    pub login_notice: String,
    /// The same for the tasks.
    pub task_notice: String,
    /// The same for the contacts.
    pub contact_notice: String,
    /// The same for the books.
    pub book_notice: String,
    /// The same for the recipes.
    pub recipe_notice: String,
}

impl From<mysync_core::SyncOutcome> for SyncOutcome {
    fn from(outcome: mysync_core::SyncOutcome) -> SyncOutcome {
        SyncOutcome {
            pushed: outcome.pushed as u32,
            changed: outcome.changed,
            merged: outcome.merged,
            conflicts: outcome.conflicts.into_iter().map(|c| Conflict { id: c.id, copy_id: c.copy_id }).collect(),
            unreadable: outcome.unreadable,
            refused: outcome.refused,
            server_rolled_back: outcome.server_rolled_back,
            more: outcome.more,
            note_notice: outcome.note_notice,
            login_notice: outcome.login_notice,
            task_notice: outcome.task_notice,
            contact_notice: outcome.contact_notice,
            book_notice: outcome.book_notice,
            recipe_notice: outcome.recipe_notice,
        }
    }
}

/// An account with GitHub or GitLab, without its token: that stays in the core.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoAccount {
    pub id: String,
    /// "github" or "gitlab".
    pub provider: String,
    /// Where the provider is: `https://github.com`, or a server of one's own.
    pub host: String,
    /// What the user calls it.
    pub name: String,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set on a conflict copy: the id of the account it collided with.
    pub conflict_of: Option<String>,
}

/// What a person fills in for an account. `host` is empty for the
/// provider's own site, `name` for the provider's name, and `token` to keep
/// the one the account has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypedRepoAccount {
    pub provider: String,
    pub host: String,
    pub name: String,
    pub token: String,
}

/// A repository as a provider has it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Repo {
    /// What copies are matched by.
    pub name: String,
    /// With its owner: `ada/engine`.
    pub path: String,
    pub url: String,
    pub private: bool,
    pub archived: bool,
    pub fork: bool,
    /// The default branch; empty in a repository with nothing in it.
    pub branch: String,
    /// The latest commit of the default branch.
    pub commit: String,
    /// When that commit was made, in milliseconds since 1970.
    pub committed_at: Option<i64>,
    /// The first line of its message.
    pub title: String,
    /// How the checks of that commit went: "passed", "failed", "running", or empty when there are none.
    pub ci: String,
    /// Open pull requests, or merge requests.
    pub requests: u32,
    /// When it was last pushed to (GitHub) or last saw any activity (GitLab).
    pub active_at: Option<i64>,
}

impl From<repos::Repo> for Repo {
    fn from(repo: repos::Repo) -> Repo {
        Repo {
            name: repo.name,
            path: repo.path,
            url: repo.url,
            private: repo.private,
            archived: repo.archived,
            fork: repo.fork,
            branch: repo.branch,
            commit: repo.commit,
            committed_at: repo.committed_at,
            title: repo.title,
            ci: repo.ci,
            requests: repo.requests,
            active_at: repo.active_at,
        }
    }
}

impl From<Repo> for repos::Repo {
    fn from(repo: Repo) -> repos::Repo {
        repos::Repo {
            name: repo.name,
            path: repo.path,
            url: repo.url,
            private: repo.private,
            archived: repo.archived,
            fork: repo.fork,
            branch: repo.branch,
            commit: repo.commit,
            committed_at: repo.committed_at,
            title: repo.title,
            ci: repo.ci,
            requests: repo.requests,
            active_at: repo.active_at,
        }
    }
}

/// One answer of a provider: some repositories, and whether there are more.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoPage {
    /// Whose token it is, as the provider knows them.
    pub login: String,
    pub repos: Vec<Repo>,
    /// What to ask the next ones with; nothing when these were the last.
    pub next: Option<String>,
}

/// The repositories an account was found to have.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoadedRepos {
    /// The account's id.
    pub account: String,
    pub repos: Vec<Repo>,
    /// Not all of them yet: the account is still being read. Nothing is
    /// said to be missing from it.
    pub partial: bool,
}

/// What an account's provider last said, kept on the device between runs
/// so that the app opens with it at once.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CachedRepos {
    /// The account's id.
    pub account: String,
    /// Whose token it is, as the provider knows them.
    pub login: String,
    /// When it was read, in milliseconds since 1970.
    pub at: i64,
    /// There are more repositories than were read.
    pub cut: bool,
    pub repos: Vec<Repo>,
}

/// One copy of a repository.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoCopy {
    /// The id of the account it is in.
    pub account: String,
    /// Against the other copies: "same", "newest", "behind", "differs",
    /// "empty", or nothing when it is the only one.
    pub state: String,
    pub repo: Repo,
}

/// A repository by its name, with every copy of it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoRow {
    pub name: String,
    /// The worst that is to say of it: "behind", "missing", "same", or
    /// "only" when there is one account and so nothing to compare.
    pub state: String,
    /// Not all copies are at the same commit.
    pub behind: bool,
    /// The ids of the accounts that have no copy.
    pub missing: Vec<String>,
    /// The state in words: "GitLab is behind".
    pub text: String,
    pub copies: Vec<RepoCopy>,
}

/// One copy of a repository: the account it is in and its path there.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoPlace {
    /// The account's id.
    pub account: String,
    /// With its owner: `ada/engine`.
    pub path: String,
}

impl From<RepoPlace> for repo_update::Place {
    fn from(place: RepoPlace) -> repo_update::Place {
        repo_update::Place { account: place.account, path: place.path }
    }
}

/// A tag to add, and the commit or tag object it names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoTag {
    pub name: String,
    pub id: String,
}

/// What bringing a copy of a repository up to date would do. The app shows
/// `text` and `note` and hands the plan back for each step.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoPlan {
    /// There is nothing to do: the copy has it all.
    pub nothing: bool,
    /// What it would do, or why there is nothing to do, in a sentence.
    pub text: String,
    /// What is left alone, in a sentence; empty when nothing is.
    pub note: String,
    pub branch: String,
    /// The commit the branch is at in the copy behind; empty when it is not there.
    pub old: String,
    /// The commit it is brought to; empty when the branch stays as it is.
    pub new: String,
    /// Whether the copy is only behind has to be asked before anything is sent.
    pub check: bool,
    pub tags: Vec<RepoTag>,
    pub haves: Vec<String>,
    pub ofs_delta: bool,
}

impl From<repo_update::Plan> for RepoPlan {
    fn from(plan: repo_update::Plan) -> RepoPlan {
        RepoPlan {
            nothing: plan.nothing,
            text: plan.text,
            note: plan.note,
            branch: plan.branch,
            old: plan.old,
            new: plan.new,
            check: plan.check,
            tags: plan.tags.into_iter().map(|(name, id)| RepoTag { name, id }).collect(),
            haves: plan.haves,
            ofs_delta: plan.ofs_delta,
        }
    }
}

impl From<RepoPlan> for repo_update::Plan {
    fn from(plan: RepoPlan) -> repo_update::Plan {
        repo_update::Plan {
            nothing: plan.nothing,
            text: plan.text,
            note: plan.note,
            branch: plan.branch,
            old: plan.old,
            new: plan.new,
            check: plan.check,
            tags: plan.tags.into_iter().map(|tag| (tag.name, tag.id)).collect(),
            haves: plan.haves,
            ofs_delta: plan.ofs_delta,
        }
    }
}

/// A request in git's protocol, to a provider. Unlike a [`Request`] its
/// body is not text, and its answer can be too large to keep in memory.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GitRequest {
    pub method: String,
    pub url: String,
    /// The whole `Authorization` header.
    pub authorization: String,
    pub content_type: Option<String>,
    pub accept: String,
    pub body: Option<Vec<u8>>,
}

impl From<repo_update::GitRequest> for GitRequest {
    fn from(request: repo_update::GitRequest) -> GitRequest {
        GitRequest {
            method: request.method.into(),
            url: request.url,
            authorization: request.authorization,
            content_type: request.content_type.map(String::from),
            accept: request.accept.into(),
            body: request.body,
        }
    }
}

/// What to send to the server.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Request {
    pub method: String,
    pub url: String,
    /// Goes in the `Authorization` header, after `Bearer `.
    pub token: Option<String>,
    /// JSON, to send as `application/json`.
    pub body: Option<String>,
}

impl From<client::Request> for Request {
    fn from(request: client::Request) -> Request {
        Request { method: request.method.into(), url: request.url, token: request.token, body: request.body }
    }
}

/// What came back. `status` is 0 when the server could not be reached.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

impl From<Response> for client::Response {
    fn from(response: Response) -> client::Response {
        client::Response { status: response.status, body: response.body }
    }
}

impl From<client::Response> for Response {
    fn from(response: client::Response) -> Response {
        Response { status: response.status, body: response.body }
    }
}

/// A device that is signed in. Apps keep this between runs, in the keychain.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionInfo {
    pub server: String,
    pub username: String,
    pub token: String,
    /// The key the notes are sealed with. It never goes to the server.
    pub master_key: String,
}

impl From<SessionInfo> for client::Session {
    fn from(info: SessionInfo) -> client::Session {
        client::Session { server: info.server, username: info.username, token: info.token, master_key: info.master_key }
    }
}

/// What an authenticator app needs to be set up.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TwoStepSetup {
    pub secret: String,
    pub uri: String,
}

/// One version of a note the server has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoteVersion {
    pub rev: u64,
    /// Milliseconds since 1970, by the server's clock.
    pub at: i64,
    pub deleted: bool,
    /// Missing for a deletion, and for a version that cannot be read.
    pub note: Option<Note>,
    /// What this version changed, in words: "Changed title, text".
    pub what: String,
}

/// One line of a card, an identity or an SSH key in the vault.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginDetail {
    /// Which line it is: `number`, `fullName`.
    pub key: String,
    /// What to call it.
    pub label: String,
    pub value: String,
    /// Hidden until asked for.
    pub secret: bool,
    /// Runs over many lines, as a private key does: it wants a box, not a line.
    pub long: bool,
}

impl From<vault::Detail> for LoginDetail {
    fn from(detail: vault::Detail) -> LoginDetail {
        LoginDetail {
            key: detail.key,
            label: detail.label,
            value: detail.value,
            secret: detail.secret,
            long: detail.long,
        }
    }
}

impl From<LoginDetail> for vault::Detail {
    fn from(detail: LoginDetail) -> vault::Detail {
        vault::Detail {
            key: detail.key,
            label: detail.label,
            value: detail.value,
            secret: detail.secret,
            long: detail.long,
        }
    }
}

/// The lines a new entry of the vault has, all empty: those of a `card`, an
/// `identity` or an `ssh` key; none for a `login` or a `note`.
#[uniffi::export]
pub fn login_details(kind: String) -> Vec<LoginDetail> {
    vault::details_of(&kind).into_iter().map(LoginDetail::from).collect()
}

/// One login of the password vault, or a card, an identity, a note or an SSH key kept with them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Login {
    pub id: String,
    /// What it is: `login`, `card`, `identity`, `note`, `ssh` or `passkey`.
    pub kind: String,
    /// What to show under the name in a list.
    pub subtitle: String,
    /// The lines of a card or an identity, the empty ones too.
    pub details: Vec<LoginDetail>,
    /// What the user typed as the name; may be empty.
    pub name: String,
    /// What to show as the name.
    pub title: String,
    pub username: String,
    /// The email address and the phone number the account goes by; a login's only.
    pub email: String,
    pub phone: String,
    /// What to sign in with: the username, without one the email, without that the phone.
    pub account: String,
    pub password: String,
    /// The website, as typed.
    pub url: String,
    /// The website's name alone, for lists.
    pub host: String,
    /// The address to open: a login's website when it is one that can be
    /// opened, or an SSH key's server (`ssh://ann@example.org`) for an SSH app.
    pub link: Option<String>,
    /// What a terminal takes to reach an SSH key's server: `ssh -p 2222 ann@example.org`.
    /// Empty when it is not an SSH key or names no server.
    pub command: String,
    /// The key for one-time codes; empty when there is none.
    pub totp: String,
    pub notes: String,
    /// Milliseconds since 1970.
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the login it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the login is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

impl From<vault::Login> for Login {
    fn from(login: vault::Login) -> Login {
        Login {
            id: login.id,
            kind: login.kind,
            subtitle: login.subtitle,
            details: login.details.into_iter().map(LoginDetail::from).collect(),
            name: login.name,
            title: login.title,
            username: login.username,
            email: login.email,
            phone: login.phone,
            account: login.account,
            password: login.password,
            url: login.url,
            host: login.host,
            link: login.link,
            command: login.command,
            totp: login.totp,
            notes: login.notes,
            created_at: login.created_at,
            updated_at: login.updated_at,
            conflict_of: login.conflict_of,
            unsent: login.unsent,
            trashed_at: login.trashed_at,
        }
    }
}

fn all_logins(logins: Vec<vault::Login>) -> Vec<Login> {
    logins.into_iter().map(Login::from).collect()
}

/// A report on the vault: what looking through every login found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginReport {
    /// Stays the same from one version to the next: `duplicates`.
    pub id: String,
    pub title: String,
    /// What the report looks for, in a sentence.
    pub about: String,
    /// What it found, in a few words.
    pub summary: String,
    /// Each thing it found; empty when all is well.
    pub groups: Vec<LoginReportGroup>,
}

/// One thing a report found, and the logins it is about.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginReportGroup {
    pub title: String,
    pub detail: String,
    pub logins: Vec<Login>,
}

impl From<reports::Report> for LoginReport {
    fn from(report: reports::Report) -> LoginReport {
        LoginReport {
            id: report.id,
            title: report.title,
            about: report.about,
            summary: report.summary,
            groups: report
                .groups
                .into_iter()
                .map(|group| LoginReportGroup {
                    title: group.title,
                    detail: group.detail,
                    logins: all_logins(group.logins),
                })
                .collect(),
        }
    }
}

/// A number, an email address or a website of a contact, and what it is
/// ("mobile", "work", or a label of the user's own).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactEntry {
    pub label: String,
    pub value: String,
}

/// Where a contact lives or works. The street may be several lines.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactAddress {
    pub label: String,
    pub street: String,
    pub city: String,
    pub region: String,
    pub postcode: String,
    pub country: String,
}

fn entries(entries: Vec<contacts::Labelled>) -> Vec<ContactEntry> {
    entries.into_iter().map(|entry| ContactEntry { label: entry.label, value: entry.value }).collect()
}

fn labelled(entries: Vec<ContactEntry>) -> Vec<contacts::Labelled> {
    entries.into_iter().map(|entry| contacts::Labelled { label: entry.label, value: entry.value }).collect()
}

/// What a person fills in for a contact.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypedContact {
    pub given: String,
    pub family: String,
    pub middle: String,
    pub nickname: String,
    pub company: String,
    pub job: String,
    pub phones: Vec<ContactEntry>,
    pub emails: Vec<ContactEntry>,
    pub websites: Vec<ContactEntry>,
    pub addresses: Vec<ContactAddress>,
    /// `1990-05-17`, or `--05-17` when the year is not known; empty for none.
    pub birthday: String,
    pub notes: String,
}

impl From<TypedContact> for contacts::Typed {
    fn from(typed: TypedContact) -> contacts::Typed {
        contacts::Typed {
            given: typed.given,
            family: typed.family,
            middle: typed.middle,
            nickname: typed.nickname,
            company: typed.company,
            job: typed.job,
            phones: labelled(typed.phones),
            emails: labelled(typed.emails),
            websites: labelled(typed.websites),
            addresses: typed
                .addresses
                .into_iter()
                .map(|a| contacts::Address {
                    label: a.label,
                    street: a.street,
                    city: a.city,
                    region: a.region,
                    postcode: a.postcode,
                    country: a.country,
                })
                .collect(),
            birthday: typed.birthday,
            notes: typed.notes,
        }
    }
}

impl From<contacts::Typed> for TypedContact {
    fn from(typed: contacts::Typed) -> TypedContact {
        TypedContact {
            given: typed.given,
            family: typed.family,
            middle: typed.middle,
            nickname: typed.nickname,
            company: typed.company,
            job: typed.job,
            phones: entries(typed.phones),
            emails: entries(typed.emails),
            websites: entries(typed.websites),
            addresses: typed
                .addresses
                .into_iter()
                .map(|a| ContactAddress {
                    label: a.label,
                    street: a.street,
                    city: a.city,
                    region: a.region,
                    postcode: a.postcode,
                    country: a.country,
                })
                .collect(),
            birthday: typed.birthday,
            notes: typed.notes,
        }
    }
}

/// One contact.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Contact {
    pub id: String,
    /// What to show as its name: the person's, else the company's, else
    /// whatever there is.
    pub title: String,
    /// What was filled in for it.
    pub typed: TypedContact,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the contact it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the contact is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
    /// Whether this is the user's own card; one at most is.
    pub me: bool,
}

impl From<contacts::Contact> for Contact {
    fn from(contact: contacts::Contact) -> Contact {
        Contact {
            typed: contact.typed().into(),
            id: contact.id,
            title: contact.title,
            created_at: contact.created_at,
            updated_at: contact.updated_at,
            conflict_of: contact.conflict_of,
            unsent: contact.unsent,
            trashed_at: contact.trashed_at,
            me: contact.me,
        }
    }
}

fn all_contacts(contacts: Vec<contacts::Contact>) -> Vec<Contact> {
    contacts.into_iter().map(Contact::from).collect()
}

/// One version of a contact the server has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactVersion {
    pub rev: u64,
    /// Milliseconds since 1970, by the server's clock.
    pub at: i64,
    pub deleted: bool,
    /// Missing for a deletion, and for a version that cannot be read.
    pub contact: Option<Contact>,
    /// What this version changed, in words.
    pub what: String,
}

/// What a person fills in for a login.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypedLogin {
    /// `login`, `card`, `identity` or `note`; empty keeps what it is.
    pub kind: String,
    /// The lines of a card or an identity.
    pub details: Vec<LoginDetail>,
    pub name: String,
    pub username: String,
    pub email: String,
    pub phone: String,
    pub password: String,
    pub url: String,
    pub totp: String,
    pub notes: String,
}

impl From<TypedLogin> for vault::Typed {
    fn from(typed: TypedLogin) -> vault::Typed {
        vault::Typed {
            kind: typed.kind,
            details: typed.details.into_iter().map(vault::Detail::from).collect(),
            name: typed.name,
            username: typed.username,
            email: typed.email,
            phone: typed.phone,
            password: typed.password,
            url: typed.url,
            totp: typed.totp,
            notes: typed.notes,
            // Nobody types a passkey.
            passkey: None,
        }
    }
}

/// A passkey of the vault, as much of it as the system is told so that it
/// can offer it on its site. Nothing here is secret.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Passkey {
    /// The entry of the vault it is kept in.
    pub id: String,
    /// What to show as its name.
    pub title: String,
    /// The site, as the site names itself: `example.org`.
    pub rp_id: String,
    pub user_name: String,
    pub credential_id: Vec<u8>,
    pub user_handle: Vec<u8>,
}

/// A passkey that was just made: what the site is given of it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PasskeyRegistration {
    /// The entry of the vault it is kept in.
    pub id: String,
    pub credential_id: Vec<u8>,
    pub attestation_object: Vec<u8>,
}

/// A sign-in with a passkey: what the site is given.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PasskeyAssertion {
    pub rp_id: String,
    pub credential_id: Vec<u8>,
    pub user_handle: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
}

/// One version of a login the server has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginVersion {
    pub rev: u64,
    /// Milliseconds since 1970, by the server's clock.
    pub at: i64,
    pub deleted: bool,
    /// Missing for a deletion, and for a version that cannot be read.
    pub login: Option<Login>,
    /// What this version changed, in words; never the password itself.
    pub what: String,
}

/// Where a book stands: still to be read, being read, or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BookStatus {
    Want,
    Reading,
    Read,
}

impl From<books::Status> for BookStatus {
    fn from(status: books::Status) -> BookStatus {
        match status {
            books::Status::Want => BookStatus::Want,
            books::Status::Reading => BookStatus::Reading,
            books::Status::Read => BookStatus::Read,
        }
    }
}

impl From<BookStatus> for books::Status {
    fn from(status: BookStatus) -> books::Status {
        match status {
            BookStatus::Want => books::Status::Want,
            BookStatus::Reading => books::Status::Reading,
            BookStatus::Read => books::Status::Read,
        }
    }
}

/// The order books are listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BookSort {
    /// As the shelf has them.
    Shelf,
    Title,
    /// By the family name of the first author.
    Author,
    Year,
    Pages,
    Rating,
    /// By when the book was added.
    Added,
    /// By the day it was last finished.
    Finished,
}

impl From<books::Sort> for BookSort {
    fn from(sort: books::Sort) -> BookSort {
        match sort {
            books::Sort::Shelf => BookSort::Shelf,
            books::Sort::Title => BookSort::Title,
            books::Sort::Author => BookSort::Author,
            books::Sort::Year => BookSort::Year,
            books::Sort::Pages => BookSort::Pages,
            books::Sort::Rating => BookSort::Rating,
            books::Sort::Added => BookSort::Added,
            books::Sort::Finished => BookSort::Finished,
        }
    }
}

impl From<BookSort> for books::Sort {
    fn from(sort: BookSort) -> books::Sort {
        match sort {
            BookSort::Shelf => books::Sort::Shelf,
            BookSort::Title => books::Sort::Title,
            BookSort::Author => books::Sort::Author,
            BookSort::Year => books::Sort::Year,
            BookSort::Pages => books::Sort::Pages,
            BookSort::Rating => books::Sort::Rating,
            BookSort::Added => books::Sort::Added,
            BookSort::Finished => books::Sort::Finished,
        }
    }
}

/// Which books to list, and in which order. Without anything set: every
/// book, in the order of the shelf.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BookListing {
    /// Those of a shelf; all of them without one.
    pub shelf: Option<BookStatus>,
    /// Those that carry this tag, where one is named.
    pub tag: String,
    /// Those of this genre, where one is named.
    pub genre: String,
    /// Those with every word of this somewhere in them.
    pub text: String,
    /// Those a search finds: the search as JSON (`describe_book_query`).
    pub query_json: Option<String>,
    pub sort: BookSort,
    /// The other way round: Z to A, the most pages first.
    pub descending: bool,
}

/// A genre, and how many books are of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct BookGenre {
    pub genre: String,
    pub count: u32,
}

/// A saved search of the books. `query_json` is missing when what was
/// stored cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct BookView {
    pub id: String,
    pub name: String,
    pub query_json: Option<String>,
    /// The search in words.
    pub description: String,
    /// How many books it finds.
    pub count: u32,
    /// The order its books are shown in.
    pub sort: BookSort,
    pub descending: bool,
}

fn book_query(json: &str) -> Result<books::Query> {
    books::Query::parse(json).ok_or_else(|| invalid("not a search"))
}

/// How deep a search of the books goes at most: its outermost group is at
/// 0, and nothing in it is deeper than this.
#[uniffi::export]
pub fn book_query_depth() -> u32 {
    books::QUERY_DEPTH as u32
}

/// A search of the books in words, and whether it says anything yet.
#[uniffi::export]
pub fn describe_book_query(query_json: String) -> Result<QueryInfo> {
    let query = book_query(&query_json)?;
    Ok(QueryInfo { description: query.describe(), blank: query.is_blank() })
}

/// One time a book was read, or is being read. A day is written `2026-03-31`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct BookReading {
    /// Tells it from the book's other readings; empty for a new one.
    pub id: String,
    /// The day it was started; empty when that is not known.
    pub start: String,
    /// The day it was finished; empty while it is under way, and when that
    /// is not known.
    pub finish: String,
    /// Read to the end. A reading that is not is the one under way.
    pub done: bool,
}

impl From<books::Reading> for BookReading {
    fn from(reading: books::Reading) -> BookReading {
        BookReading { id: reading.id, start: reading.start, finish: reading.finish, done: reading.done }
    }
}

impl From<BookReading> for books::Reading {
    fn from(reading: BookReading) -> books::Reading {
        books::Reading { id: reading.id, start: reading.start, finish: reading.finish, done: reading.done }
    }
}

fn readings(readings: Vec<BookReading>) -> Vec<books::Reading> {
    readings.into_iter().map(books::Reading::from).collect()
}

/// One book.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    /// The year it came out; empty when not known.
    pub year: String,
    /// How many pages it has, if that is known.
    pub pages: Option<u32>,
    /// Thirteen digits, or the ten of an older book; empty for none.
    pub isbn: String,
    /// The language it is written in, as its reader names it; empty when not said.
    pub language: String,
    /// What kind of book it is, in the reader's words.
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    /// Where it stands, worked out from its readings.
    pub status: BookStatus,
    /// Half a star to five stars, if it was rated: `3.5`.
    pub rating: Option<f64>,
    pub notes: String,
    /// The page it has been read to, while it is being read.
    pub page: Option<u32>,
    /// Every time it was read, the earliest first; the reading under way last.
    pub readings: Vec<BookReading>,
    /// The day the reading under way was started, if one is and the day is known.
    pub started: Option<String>,
    /// The day it was last finished, if it was and the day is known.
    pub finished: Option<String>,
    /// How many times it was read to the end.
    pub times_read: u32,
    /// Names its cover as it is now, empty when it has none: another cover
    /// has another name, so an app can keep the picture it has shown.
    pub cover: String,
    /// How many quotes are kept out of it.
    pub quotes: u32,
    /// How many photos are kept with it.
    pub photos: u32,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the book it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the book is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

impl From<books::Book> for Book {
    fn from(book: books::Book) -> Book {
        Book {
            id: book.id,
            title: book.title,
            authors: book.authors,
            publisher: book.publisher,
            year: book.year,
            pages: book.pages,
            isbn: book.isbn,
            language: book.language,
            genres: book.genres,
            tags: book.tags,
            status: book.status.into(),
            rating: book.rating.map(books::Stars::count),
            notes: book.notes,
            page: book.page,
            readings: book.readings.into_iter().map(BookReading::from).collect(),
            started: book.started,
            finished: book.finished,
            times_read: book.times_read as u32,
            cover: book.cover,
            quotes: book.quotes as u32,
            photos: book.photos as u32,
            created_at: book.created_at,
            updated_at: book.updated_at,
            conflict_of: book.conflict_of,
            unsent: book.unsent,
            trashed_at: book.trashed_at,
        }
    }
}

fn all_books(books: Vec<books::Book>) -> Vec<Book> {
    books.into_iter().map(Book::from).collect()
}

/// What a person fills in for a book.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TypedBook {
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    /// The year it came out, or empty.
    pub year: String,
    pub pages: Option<u32>,
    pub isbn: String,
    /// The language it is written in, in the reader's own words.
    pub language: String,
    /// What kind of book it is: any words, a few of them.
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    /// Half a star to five stars (`3.5`); none for no rating.
    pub rating: Option<f64>,
    pub notes: String,
    /// Every time it was read. Without them they stay as they are.
    pub readings: Option<Vec<BookReading>>,
    /// The fields the form left as it found them, by name ("title",
    /// "genres"): in a book that is there already they stay as they are
    /// now, whatever another device made of them while the form was open.
    pub untouched: Vec<String>,
}

impl From<TypedBook> for books::Typed {
    fn from(typed: TypedBook) -> books::Typed {
        books::Typed {
            title: typed.title,
            authors: typed.authors,
            publisher: typed.publisher,
            year: typed.year,
            pages: typed.pages,
            isbn: typed.isbn,
            language: typed.language,
            genres: typed.genres,
            tags: typed.tags,
            rating: typed.rating.map(books::Stars::of),
            notes: typed.notes,
            readings: typed.readings.map(readings),
            untouched: typed.untouched,
        }
    }
}

/// A passage kept out of a book.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct BookQuote {
    pub id: String,
    /// The id of the book it is from.
    pub book: String,
    /// What that book is called; empty when the book is gone.
    pub book_title: String,
    /// Who wrote that book.
    pub book_by: String,
    pub text: String,
    /// Where in the book it is, as typed: "214", "xii", "ch. 3". Empty for nowhere.
    pub page: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the quote it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the quote is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

impl From<books::Quote> for BookQuote {
    fn from(quote: books::Quote) -> BookQuote {
        BookQuote {
            id: quote.id,
            book: quote.book,
            book_title: quote.book_title,
            book_by: quote.book_by,
            text: quote.text,
            page: quote.page,
            created_at: quote.created_at,
            updated_at: quote.updated_at,
            conflict_of: quote.conflict_of,
            unsent: quote.unsent,
            trashed_at: quote.trashed_at,
        }
    }
}

fn all_quotes(quotes: Vec<books::Quote>) -> Vec<BookQuote> {
    quotes.into_iter().map(BookQuote::from).collect()
}

/// How many books stand where, and what else there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct BookCounts {
    pub want: u32,
    pub reading: u32,
    pub read: u32,
    /// The quotes that are not in the bin, whose book is not either.
    pub quotes: u32,
    /// The photos of the books that are not in the bin.
    pub photos: u32,
    /// The books in the bin, and the quotes that are there on their own.
    pub binned: u32,
}

/// A photo kept with a book. Its small picture and the photo itself are
/// asked for by its id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct BookPhoto {
    pub id: String,
    /// The id of the book it belongs to.
    pub book: String,
    pub book_title: String,
    /// "image/jpeg", "image/heic": what the photo is, as it was taken.
    pub mime: String,
    /// How much it weighs, in bytes.
    pub size: u64,
    /// When it was added.
    pub created_at: i64,
    /// Not yet on the server.
    pub unsent: bool,
}

impl From<books::Photo> for BookPhoto {
    fn from(photo: books::Photo) -> BookPhoto {
        BookPhoto {
            id: photo.id,
            book: photo.book,
            book_title: photo.book_title,
            mime: photo.mime,
            size: photo.size,
            created_at: photo.created_at,
            unsent: photo.unsent,
        }
    }
}

/// A tag, and how many books carry it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct BookTag {
    pub tag: String,
    pub count: u32,
}

/// A book as Open Library knows it: what a looked-up book is filled in from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FoundBook {
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    /// The year it came out.
    pub year: String,
    pub pages: Option<u32>,
    /// Thirteen digits, or empty.
    pub isbn: String,
    /// The language of that edition, by its English name; empty when Open
    /// Library does not say.
    pub language: String,
    /// The few genres Open Library's subjects for it name most; none when
    /// they name none.
    pub genres: Vec<String>,
    /// Where its cover is, on Open Library's own server; empty when it has none.
    pub cover_url: String,
    /// The id of a book here that is the same one.
    pub known: Option<String>,
}

/// The questions to send to Open Library for what was typed. Some words
/// search titles and authors: one question. An ISBN asks for that very
/// book, and a second question asks for the language of that edition.
/// Fails, with the reason, when nothing was typed or an ISBN has a wrong digit.
#[uniffi::export]
pub fn book_lookup_requests(typed: String) -> Result<Vec<Request>> {
    Ok(books::lookup_requests(&typed)?.into_iter().map(Request::from).collect())
}

/// The longer side of a cover as the app stores it, in pixels.
#[uniffi::export]
pub fn book_cover_side() -> u32 {
    books::COVER_SIDE
}

/// The most a cover may weigh, in bytes.
#[uniffi::export]
pub fn book_cover_limit() -> u32 {
    books::COVER_LIMIT as u32
}

/// The longer side of the small picture of a photo, in pixels.
#[uniffi::export]
pub fn book_thumb_side() -> u32 {
    books::THUMB_SIDE
}

/// The most the small picture of a photo may weigh, in bytes.
#[uniffi::export]
pub fn book_thumb_limit() -> u32 {
    books::THUMB_LIMIT as u32
}

/// The most a photo of a book may weigh, in bytes.
#[uniffi::export]
pub fn book_photo_limit() -> u64 {
    books::PHOTO_LIMIT
}

// ---- The recipes ----

/// Where a recipe came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RecipeOrigin {
    /// Typed in.
    Typed,
    /// Read from a photo of a page or a card.
    Paper,
    /// Made up from a photo of the finished dish: a suggestion.
    Dish,
    /// Read from pasted text.
    Text,
    /// Read from a page on the web.
    Link,
}

impl From<recipes::Origin> for RecipeOrigin {
    fn from(origin: recipes::Origin) -> RecipeOrigin {
        match origin {
            recipes::Origin::Typed => RecipeOrigin::Typed,
            recipes::Origin::Paper => RecipeOrigin::Paper,
            recipes::Origin::Dish => RecipeOrigin::Dish,
            recipes::Origin::Text => RecipeOrigin::Text,
            recipes::Origin::Link => RecipeOrigin::Link,
        }
    }
}

impl From<RecipeOrigin> for recipes::Origin {
    fn from(origin: RecipeOrigin) -> recipes::Origin {
        match origin {
            RecipeOrigin::Typed => recipes::Origin::Typed,
            RecipeOrigin::Paper => recipes::Origin::Paper,
            RecipeOrigin::Dish => recipes::Origin::Dish,
            RecipeOrigin::Text => recipes::Origin::Text,
            RecipeOrigin::Link => recipes::Origin::Link,
        }
    }
}

/// One line of what goes into a dish, or a heading over the lines after it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeIngredient {
    /// Tells it from the recipe's other lines; empty for a new one.
    pub id: String,
    /// A heading, "For the dough", and no ingredient: `name` is its words.
    pub heading: bool,
    /// How much, as written: "250", "1/2", "2-3". Empty for "some".
    pub amount: String,
    /// "g", "cups", "tbsp"; empty for things that are counted.
    pub unit: String,
    pub name: String,
    /// What else is said of it: "finely chopped".
    pub note: String,
}

impl From<recipes::Ingredient> for RecipeIngredient {
    fn from(line: recipes::Ingredient) -> RecipeIngredient {
        RecipeIngredient {
            id: line.id,
            heading: line.heading,
            amount: line.amount,
            unit: line.unit,
            name: line.name,
            note: line.note,
        }
    }
}

impl From<RecipeIngredient> for recipes::Ingredient {
    fn from(line: RecipeIngredient) -> recipes::Ingredient {
        recipes::Ingredient {
            id: line.id,
            heading: line.heading,
            amount: line.amount,
            unit: line.unit,
            name: line.name,
            note: line.note,
        }
    }
}

fn recipe_lines(lines: Vec<recipes::Ingredient>) -> Vec<RecipeIngredient> {
    lines.into_iter().map(RecipeIngredient::from).collect()
}

/// What a serving holds, as far as anyone knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeNutrition {
    pub kcal: u32,
    /// Grams of protein, of carbohydrates and of fat.
    pub protein: u32,
    pub carbs: u32,
    pub fat: u32,
    /// Worked out by the model from the ingredients, not measured.
    pub estimated: bool,
}

impl From<recipes::Nutrition> for RecipeNutrition {
    fn from(said: recipes::Nutrition) -> RecipeNutrition {
        RecipeNutrition {
            kcal: said.kcal,
            protein: said.protein,
            carbs: said.carbs,
            fat: said.fat,
            estimated: said.estimated,
        }
    }
}

impl From<RecipeNutrition> for recipes::Nutrition {
    fn from(said: RecipeNutrition) -> recipes::Nutrition {
        recipes::Nutrition {
            kcal: said.kcal,
            protein: said.protein,
            carbs: said.carbs,
            fat: said.fat,
            estimated: said.estimated,
        }
    }
}

/// One recipe.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Recipe {
    pub id: String,
    pub title: String,
    /// Where it is from: a book, a person, the address of a page.
    pub source: String,
    /// How many it feeds as written, if that is said.
    pub servings: Option<u32>,
    /// Minutes of getting ready, of cooking, and of both together.
    pub prep_minutes: Option<u32>,
    pub cook_minutes: Option<u32>,
    pub total_minutes: Option<u32>,
    pub ingredients: Vec<RecipeIngredient>,
    /// What to do, one step after the other.
    pub steps: Vec<String>,
    pub notes: String,
    pub tags: Vec<String>,
    /// What a serving holds, where that is said.
    pub nutrition: Option<RecipeNutrition>,
    pub origin: RecipeOrigin,
    /// The id of the photo shown for it; empty when it has none.
    pub picture: String,
    /// How many photos are kept with it.
    pub photos: u32,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on the copy made when two devices changed the same recipe.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// When it went to the bin, if it is there.
    pub trashed_at: Option<i64>,
}

impl From<recipes::Recipe> for Recipe {
    fn from(recipe: recipes::Recipe) -> Recipe {
        Recipe {
            id: recipe.id,
            title: recipe.title,
            source: recipe.source,
            servings: recipe.servings,
            prep_minutes: recipe.prep_minutes,
            cook_minutes: recipe.cook_minutes,
            total_minutes: recipe.total_minutes,
            ingredients: recipe_lines(recipe.ingredients),
            steps: recipe.steps,
            notes: recipe.notes,
            tags: recipe.tags,
            nutrition: recipe.nutrition.map(RecipeNutrition::from),
            origin: recipe.origin.into(),
            picture: recipe.picture,
            photos: recipe.photos as u32,
            created_at: recipe.created_at,
            updated_at: recipe.updated_at,
            conflict_of: recipe.conflict_of,
            unsent: recipe.unsent,
            trashed_at: recipe.trashed_at,
        }
    }
}

fn all_recipes(recipes: Vec<recipes::Recipe>) -> Vec<Recipe> {
    recipes.into_iter().map(Recipe::from).collect()
}

/// What a person fills in for a recipe.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct TypedRecipe {
    pub title: String,
    pub source: String,
    /// How many it feeds; none when that is not said.
    pub servings: Option<u32>,
    pub prep_minutes: Option<u32>,
    pub cook_minutes: Option<u32>,
    pub ingredients: Vec<RecipeIngredient>,
    pub steps: Vec<String>,
    pub notes: String,
    pub tags: Vec<String>,
    pub nutrition: Option<RecipeNutrition>,
    /// Where it came from. Said once, when the recipe is made: a recipe
    /// that is there keeps its own.
    pub origin: Option<RecipeOrigin>,
    /// The fields the form left as it found them, by name ("title",
    /// "prepMinutes"): in a recipe that is there already they stay as they
    /// are now, whatever another device made of them while the form was open.
    pub untouched: Vec<String>,
}

impl From<TypedRecipe> for recipes::Typed {
    fn from(typed: TypedRecipe) -> recipes::Typed {
        recipes::Typed {
            title: typed.title,
            source: typed.source,
            servings: typed.servings,
            prep_minutes: typed.prep_minutes,
            cook_minutes: typed.cook_minutes,
            ingredients: typed.ingredients.into_iter().map(recipes::Ingredient::from).collect(),
            steps: typed.steps,
            notes: typed.notes,
            tags: typed.tags,
            nutrition: typed.nutrition.map(recipes::Nutrition::from),
            origin: typed.origin.map(recipes::Origin::from),
            untouched: typed.untouched,
        }
    }
}

impl From<recipes::Typed> for TypedRecipe {
    fn from(typed: recipes::Typed) -> TypedRecipe {
        TypedRecipe {
            title: typed.title,
            source: typed.source,
            servings: typed.servings,
            prep_minutes: typed.prep_minutes,
            cook_minutes: typed.cook_minutes,
            ingredients: recipe_lines(typed.ingredients),
            steps: typed.steps,
            notes: typed.notes,
            tags: typed.tags,
            nutrition: typed.nutrition.map(RecipeNutrition::from),
            origin: typed.origin.map(RecipeOrigin::from),
            untouched: typed.untouched,
        }
    }
}

/// How many recipes there are, and what else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct RecipeCounts {
    /// The recipes that are not in the bin.
    pub recipes: u32,
    /// Their photos.
    pub photos: u32,
    /// The recipes in the bin.
    pub binned: u32,
}

/// A tag, and how many recipes carry it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeTag {
    pub tag: String,
    pub count: u32,
}

/// The order recipes are listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RecipeSort {
    Title,
    /// By when the recipe was added.
    Added,
    /// By how long it takes, getting ready and cooking together.
    Time,
    /// By what a serving holds.
    Calories,
}

impl From<recipes::Sort> for RecipeSort {
    fn from(sort: recipes::Sort) -> RecipeSort {
        match sort {
            recipes::Sort::Title => RecipeSort::Title,
            recipes::Sort::Added => RecipeSort::Added,
            recipes::Sort::Time => RecipeSort::Time,
            recipes::Sort::Calories => RecipeSort::Calories,
        }
    }
}

impl From<RecipeSort> for recipes::Sort {
    fn from(sort: RecipeSort) -> recipes::Sort {
        match sort {
            RecipeSort::Title => recipes::Sort::Title,
            RecipeSort::Added => recipes::Sort::Added,
            RecipeSort::Time => recipes::Sort::Time,
            RecipeSort::Calories => recipes::Sort::Calories,
        }
    }
}

/// Which recipes to list, and in which order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeListing {
    /// Those that carry this tag; empty for any.
    pub tag: String,
    /// Those with every word of this somewhere in them.
    pub text: String,
    /// Those a search finds, as the search builder writes it.
    pub query_json: Option<String>,
    pub sort: RecipeSort,
    /// The other way round: Z to A, the longest first.
    pub descending: bool,
}

/// A saved search of the recipes. `query_json` is missing when what was
/// stored cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeView {
    pub id: String,
    pub name: String,
    pub query_json: Option<String>,
    /// The search in words.
    pub description: String,
    /// How many recipes it finds.
    pub count: u32,
    /// The order its recipes are shown in.
    pub sort: RecipeSort,
    pub descending: bool,
}

fn recipe_query(json: &str) -> Result<recipes::Query> {
    recipes::Query::parse(json).ok_or_else(|| invalid("not a search"))
}

/// A search of the recipes in words, and whether it says anything yet.
#[uniffi::export]
pub fn describe_recipe_query(query_json: String) -> Result<QueryInfo> {
    let query = recipe_query(&query_json)?;
    Ok(QueryInfo { description: query.describe(), blank: query.is_blank() })
}

/// What a photo of a recipe shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RecipePhotoRole {
    /// The dish, or anything else.
    Dish,
    /// The page or the card the recipe was read from.
    Page,
}

/// A photo kept with a recipe. Its small picture and the photo itself are
/// asked for by its id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipePhoto {
    pub id: String,
    /// The id of the recipe it belongs to.
    pub recipe: String,
    pub recipe_title: String,
    pub role: RecipePhotoRole,
    /// "image/jpeg", "image/heic": what the photo is, as it was taken.
    pub mime: String,
    /// How much it weighs, in bytes.
    pub size: u64,
    /// When it was added.
    pub created_at: i64,
    /// Not yet on the server.
    pub unsent: bool,
}

impl From<recipes::Photo> for RecipePhoto {
    fn from(photo: recipes::Photo) -> RecipePhoto {
        RecipePhoto {
            id: photo.id,
            recipe: photo.recipe,
            recipe_title: photo.recipe_title,
            role: match photo.role {
                recipes::Role::Dish => RecipePhotoRole::Dish,
                recipes::Role::Page => RecipePhotoRole::Page,
            },
            mime: photo.mime,
            size: photo.size,
            created_at: photo.created_at,
            unsent: photo.unsent,
        }
    }
}

/// A model recipes can be read by.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeModel {
    /// What the provider knows it by.
    pub id: String,
    /// What it is called.
    pub name: String,
}

/// The account's settings for recipes, the same on every device.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RecipeSettings {
    /// The language every recipe that is read is written down in.
    pub language: String,
    /// The id of the model that reads.
    pub model: String,
    /// Whether it can still be used, as far as this device knows. Where it
    /// cannot, nothing is read until another is chosen.
    pub model_available: bool,
    /// Whether a key is kept. The key itself is not handed out.
    pub has_key: bool,
    /// How the key ends, to tell it from another. Empty without one.
    pub key_ending: String,
}

/// A picture for the model to read: a JPEG, PNG, WebP or GIF the app has
/// made no larger than [`recipe_picture_side`] and [`recipe_picture_limit`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecipePicture {
    /// "image/jpeg", "image/png", "image/webp" or "image/gif".
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// One header of a [`ModelRequest`] or a [`ModelListRequest`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelHeader {
    pub name: String,
    pub value: String,
}

impl From<recipes::Header> for ModelHeader {
    fn from(header: recipes::Header) -> ModelHeader {
        ModelHeader { name: header.name, value: header.value }
    }
}

impl From<ModelHeader> for recipes::Header {
    fn from(header: ModelHeader) -> recipes::Header {
        recipes::Header { name: header.name, value: header.value }
    }
}

/// What to ask a provider for its models: a GET of `url` with these
/// headers. It holds the account's key and is for that address alone: it
/// is not to be written down or shown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelListRequest {
    pub url: String,
    pub headers: Vec<ModelHeader>,
    /// Which question it is. Not sent: a later answer is told from an
    /// earlier one by it.
    pub number: u64,
}

impl From<recipes::ListRequest> for ModelListRequest {
    fn from(request: recipes::ListRequest) -> ModelListRequest {
        ModelListRequest {
            url: request.url,
            headers: request.headers.into_iter().map(Into::into).collect(),
            number: request.number,
        }
    }
}

impl From<ModelListRequest> for recipes::ListRequest {
    fn from(request: ModelListRequest) -> recipes::ListRequest {
        recipes::ListRequest {
            url: request.url,
            headers: request.headers.into_iter().map(Into::into).collect(),
            number: request.number,
        }
    }
}

/// What to send to the model's provider: a POST of `body` to `url`, with
/// these headers. It holds the account's key and is for that address
/// alone: it is not to be written down or shown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelRequest {
    pub url: String,
    pub headers: Vec<ModelHeader>,
    /// JSON.
    pub body: String,
    /// What was handed over. Not sent: the answer is read by it.
    pub source: RecipeOrigin,
}

impl From<recipes::ModelRequest> for ModelRequest {
    fn from(request: recipes::ModelRequest) -> ModelRequest {
        ModelRequest {
            url: request.url,
            headers: request.headers.into_iter().map(Into::into).collect(),
            body: request.body,
            source: request.source.into(),
        }
    }
}

impl From<ModelRequest> for recipes::ModelRequest {
    fn from(request: ModelRequest) -> recipes::ModelRequest {
        recipes::ModelRequest {
            url: request.url,
            headers: request.headers.into_iter().map(Into::into).collect(),
            body: request.body,
            source: request.source.into(),
        }
    }
}

/// A recipe as it was read: what goes into the form.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScannedRecipe {
    pub typed: TypedRecipe,
    /// What could not be read for certain, each in a few words.
    pub unclear: Vec<String>,
    /// The model that read it.
    pub model: String,
}

/// What the provider's answer comes to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RecipeScanStep {
    /// The recipe, for the form.
    Done { scanned: ScannedRecipe },
    /// The provider paused: send this, and read its answer the same way.
    More { request: ModelRequest },
}

/// Reads the answer to [`Replica::scan_recipe_request`], or to the request
/// an earlier answer asked for. Fails, with the reason in words fit to
/// show, when there is no recipe.
#[uniffi::export]
pub fn read_recipe_scan(request: ModelRequest, response: Response) -> Result<RecipeScanStep> {
    Ok(match recipes::read_scan(&request.into(), &response.into())? {
        recipes::ScanStep::Done(scanned) => RecipeScanStep::Done {
            scanned: ScannedRecipe { typed: scanned.typed.into(), unclear: scanned.unclear, model: scanned.model },
        },
        recipes::ScanStep::More(request) => RecipeScanStep::More { request: request.into() },
    })
}

/// The longer side of a picture as the model reads it, in pixels: a
/// larger one is made smaller before it is sent.
#[uniffi::export]
pub fn recipe_picture_side() -> u32 {
    recipes::scan::PICTURE_SIDE
}

/// The most a picture to read may weigh, in bytes.
#[uniffi::export]
pub fn recipe_picture_limit() -> u32 {
    recipes::scan::PICTURE_LIMIT as u32
}

/// How many pictures are read at once at most.
#[uniffi::export]
pub fn recipe_scan_pages() -> u32 {
    recipes::scan::PAGES as u32
}

/// The longest text that is read, in characters.
#[uniffi::export]
pub fn recipe_scan_text_limit() -> u32 {
    recipes::scan::TEXT_LIMIT as u32
}

/// What a task's rhythm is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RepeatUnit {
    Day,
    Week,
    Month,
    Year,
}

/// How a task comes round again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TaskRepeat {
    /// Every so many days, weeks, months or years: 1 to 999.
    pub every: u32,
    pub unit: RepeatUnit,
    /// Counted from the day it was last done, and not from the day it was due.
    pub after_done: bool,
}

impl From<tasks::Repeat> for TaskRepeat {
    fn from(repeat: tasks::Repeat) -> TaskRepeat {
        let unit = match repeat.unit {
            tasks::Unit::Day => RepeatUnit::Day,
            tasks::Unit::Week => RepeatUnit::Week,
            tasks::Unit::Month => RepeatUnit::Month,
            tasks::Unit::Year => RepeatUnit::Year,
        };
        TaskRepeat { every: repeat.every, unit, after_done: repeat.after_done }
    }
}

impl From<TaskRepeat> for tasks::Repeat {
    fn from(repeat: TaskRepeat) -> tasks::Repeat {
        let unit = match repeat.unit {
            RepeatUnit::Day => tasks::Unit::Day,
            RepeatUnit::Week => tasks::Unit::Week,
            RepeatUnit::Month => tasks::Unit::Month,
            RepeatUnit::Year => tasks::Unit::Year,
        };
        tasks::Repeat { every: repeat.every, unit, after_done: repeat.after_done }
    }
}

/// One task. (Not `Task`: that is Swift's own word.) A day is written `2026-03-31`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TaskItem {
    pub id: String,
    pub title: String,
    pub notes: String,
    /// The id of its list; empty in the inbox.
    pub list: String,
    /// The day it is due, if it has one.
    pub due: Option<String>,
    /// The day it shows from, if it has one: before it, the task is not yet
    /// among what is to do. (Not `from`, which Swift reads as a label.)
    pub shows_from: Option<String>,
    /// How it comes round again, if it does. (Not `repeat`: that is Swift's own word too.)
    pub repeats: Option<TaskRepeat>,
    /// The same in words; empty when it does not repeat.
    pub repeat_text: String,
    /// When it was ticked off, in milliseconds since 1970. A repeating task
    /// is never done: ticking it off moves it to its next time.
    pub done_at: Option<i64>,
    /// The day a repeating task was last ticked off.
    pub last_done: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the task it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the task is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
    /// The ids of the tasks it was told to wait for, those still there.
    pub after: Vec<String>,
    /// The titles of the tasks it is waiting for now; empty when it is free.
    pub waiting_for: Vec<String>,
    /// The titles of the tasks waiting for this one.
    pub blocks: Vec<String>,
    /// It waits for a task that waits for it; neither holds the other.
    pub in_loop: bool,
}

impl From<tasks::Task> for TaskItem {
    fn from(task: tasks::Task) -> TaskItem {
        TaskItem {
            id: task.id,
            title: task.title,
            notes: task.notes,
            list: task.list,
            due: task.due,
            shows_from: task.from,
            repeats: task.repeat.map(TaskRepeat::from),
            repeat_text: task.repeat_text,
            done_at: task.done_at,
            last_done: task.last_done,
            created_at: task.created_at,
            updated_at: task.updated_at,
            conflict_of: task.conflict_of,
            unsent: task.unsent,
            trashed_at: task.trashed_at,
            after: task.after,
            waiting_for: task.waiting_for,
            blocks: task.blocks,
            in_loop: task.in_loop,
        }
    }
}

fn all_tasks(tasks: Vec<tasks::Task>) -> Vec<TaskItem> {
    tasks.into_iter().map(TaskItem::from).collect()
}

/// A list of tasks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TaskList {
    pub id: String,
    pub name: String,
    /// How many tasks in it are still to do.
    pub open_count: u32,
}

/// What a person fills in for a task.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypedTask {
    pub title: String,
    pub notes: String,
    /// The id of a list; empty for the inbox.
    pub list: String,
    /// A day, or empty for none.
    pub due: String,
    /// The day it shows from, or empty for none.
    pub shows_from: String,
    pub repeats: Option<TaskRepeat>,
    /// The ids of the tasks it waits for.
    pub after: Vec<String>,
}

impl From<TypedTask> for tasks::Typed {
    fn from(typed: TypedTask) -> tasks::Typed {
        tasks::Typed {
            title: typed.title,
            notes: typed.notes,
            list: typed.list,
            due: typed.due,
            from: Some(typed.shows_from),
            repeat: typed.repeats.map(tasks::Repeat::from),
            after: Some(typed.after),
        }
    }
}

/// A one-time code, and how long it is still good for.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OneTimeCode {
    pub code: String,
    pub seconds_left: u32,
    /// How many seconds each code lasts.
    pub period: u32,
}

fn summary(summary: import::Summary) -> ImportSummary {
    ImportSummary {
        headline: summary.headline,
        facts: summary.facts,
        fresh: summary.fresh as u32,
        action: summary.action,
    }
}

/// One cell of a table; positions count UTF-16 units from the start of its line.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TableCell {
    pub from: u32,
    pub to: u32,
    pub text_from: u32,
    pub text_to: u32,
    /// Characters of room to add after the cell so that its column lines up.
    pub pad: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TextTable {
    /// The line the table starts on, counting from 0.
    pub line: u32,
    pub rows: Vec<Vec<TableCell>>,
}

// ---------------------------------------------------------- free functions

/// Tidies what was typed as the server's address: `sync.example.org` works.
#[uniffi::export]
pub fn server_url(text: String) -> String {
    client::server_url(&text)
}

/// Whether anything may be sent to this address: only where it travels
/// encrypted (`https://`), or not at all (this device itself). The one rule
/// for every request an app makes with a session or a token.
#[uniffi::export]
pub fn encrypted_address(url: String) -> bool {
    client::encrypted_address(&url)
}

/// The answer to give in place of sending a request to this address, if it
/// would travel unencrypted: the core reads it and says why nothing was sent.
#[uniffi::export]
pub fn request_refused(url: String) -> Option<Response> {
    let request = client::Request { method: "GET", url, token: None, body: None };
    request.refused().map(Response::from)
}

/// The sync in a few words, for the line every app shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncStatus {
    pub text: String,
    /// "ok" when everything is saved, "waiting" while something is not on
    /// the server yet, "error" when something is wrong.
    pub kind: String,
}

/// `problem` is what went wrong, if anything did; `offline` that the server
/// could not be reached; `fetching` that the device is still getting what the
/// account holds for the first time.
#[uniffi::export]
pub fn sync_status(unsent: u32, syncing: bool, fetching: bool, offline: bool, problem: String) -> SyncStatus {
    let status = client::sync_status(unsent as usize, syncing, fetching, offline, &problem);
    SyncStatus { text: status.text, kind: status.kind.into() }
}

/// Tidies a tag as typed: lower case, no leading #, no commas or spaces.
#[uniffi::export]
pub fn clean_tag(text: String) -> String {
    notes::clean_tag(&text)
}

#[uniffi::export]
pub fn describe_query(query_json: String) -> Result<QueryInfo> {
    let query = query(&query_json)?;
    Ok(QueryInfo { description: query.describe(), blank: query.is_blank() })
}

/// The tables in a note's text, for an editor to line up.
#[uniffi::export]
pub fn table_layout(text: String) -> Vec<TextTable> {
    let cell = |cell: tables::Cell| TableCell {
        from: cell.from as u32,
        to: cell.to as u32,
        text_from: cell.text_from as u32,
        text_to: cell.text_to as u32,
        pad: cell.pad as u32,
    };
    tables::layout(&text)
        .into_iter()
        .map(|table| TextTable {
            line: table.line as u32,
            rows: table.rows.into_iter().map(|row| row.into_iter().map(cell).collect()).collect(),
        })
        .collect()
}

/// The text of a new, empty table row.
#[uniffi::export]
pub fn table_row(columns: u32) -> String {
    tables::empty_row(columns as usize)
}

/// The text of a new table.
#[uniffi::export]
pub fn table_skeleton(columns: u32) -> String {
    tables::skeleton(columns as usize)
}

/// Asks whether the server takes new accounts; read with [`registration_open`].
#[uniffi::export]
pub fn registration_request(server: String) -> Request {
    client::registration_request(&server).into()
}

#[uniffi::export]
pub fn registration_open(response: Response) -> bool {
    client::registration_open(&response.into())
}

/// Creates an account; signing in comes after. Takes a second or two: not
/// for the main thread.
#[uniffi::export]
pub fn register_request(server: String, username: String, password: String) -> Result<Request> {
    Ok(client::register_request(&server, &username, &password)?.into())
}

/// What is wrong with a password about to be set; nothing when it will do.
#[uniffi::export]
pub fn new_password_problem(password: String, repeat: String) -> Option<String> {
    client::new_password_problem(&password, &repeat)
}

/// What a Standard Notes backup holds, read but not yet imported.
#[derive(uniffi::Object)]
pub struct Backup(import::Backup);

/// Reads the backup file the user chose: the text file or the zip around it.
/// `now` dates a note that has no date of its own.
#[uniffi::export]
pub fn read_backup(file: Vec<u8>, now: i64) -> Result<Arc<Backup>> {
    Ok(Arc::new(Backup(import::read_backup(&file, now)?)))
}

/// The books of a Goodreads CSV file, read but not yet imported.
#[derive(uniffi::Object)]
pub struct BookFile(books::BookFile);

#[uniffi::export]
pub fn read_books(file: Vec<u8>) -> Result<Arc<BookFile>> {
    Ok(Arc::new(BookFile(books::read_books(&file)?)))
}

/// The contacts of a vCard file, read but not yet imported.
#[derive(uniffi::Object)]
pub struct ContactFile(contacts::ContactFile);

/// Reads the file the user chose: a vCard file (`.vcf`), as address books
/// export them.
#[uniffi::export]
pub fn read_vcards(file: Vec<u8>) -> Result<Arc<ContactFile>> {
    Ok(Arc::new(ContactFile(contacts::read_vcards(&file)?)))
}

/// The logins of another password manager's file, read but not yet imported.
#[derive(uniffi::Object)]
pub struct LoginFile(vault::LoginFile);

/// Reads the file the user chose: Bitwarden's JSON, or the CSV that
/// Bitwarden, 1Password and the browsers write.
#[uniffi::export]
pub fn read_logins(file: Vec<u8>) -> Result<Arc<LoginFile>> {
    Ok(Arc::new(LoginFile(vault::read_logins(&file)?)))
}

/// A random password of `length` characters (8 to 128). Small letters are
/// always in it; the rest is as asked.
#[uniffi::export]
pub fn generate_password(length: u32, upper: bool, digits: bool, symbols: bool) -> Result<String> {
    let options = vault::PasswordOptions { length: length as usize, upper, digits, symbols };
    Ok(vault::generate_password(&options)?)
}

/// A pair of SSH keys, each as OpenSSH writes it to a file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SshKeyPair {
    /// The whole `-----BEGIN OPENSSH PRIVATE KEY-----` block, not protected by a passphrase.
    pub private_key: String,
    /// The one line a server's `authorized_keys` takes.
    pub public_key: String,
}

/// A new Ed25519 pair of SSH keys; the comment is what the public key says it is for.
#[uniffi::export]
pub fn generate_ssh_key(comment: String) -> Result<SshKeyPair> {
    let pair = mysync_core::ssh::generate_key(&comment)?;
    Ok(SshKeyPair { private_key: pair.private_key, public_key: pair.public_key })
}

/// The private half of a pair of SSH keys, bare: what the vault's own SSH
/// client signs in with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SshSigningKey {
    /// `ed25519`, `p256` or `p384`.
    pub algorithm: String,
    /// An Ed25519 key's 32-byte seed, or an ECDSA key's number.
    pub secret: Vec<u8>,
}

/// Whether a passphrase protects this private key: ask for it before `ssh_signing_key`.
#[uniffi::export]
pub fn ssh_key_needs_passphrase(private_key: String) -> bool {
    mysync_core::ssh::needs_passphrase(&private_key)
}

/// The key to sign in with, out of an SSH key's private key; the passphrase
/// is empty for a key that has none. Throws, in words fit to show, for a key
/// in another format than OpenSSH's, a wrong passphrase, and a kind of key
/// (RSA) the SSH client does not sign with.
#[uniffi::export]
pub fn ssh_signing_key(private_key: String, passphrase: String) -> Result<SshSigningKey> {
    let key = mysync_core::ssh::signing_key(&private_key, &passphrase)?;
    Ok(SshSigningKey { algorithm: key.algorithm.to_string(), secret: key.secret.to_vec() })
}

/// The one-time code a login's key gives now; nothing when the key cannot be read.
#[uniffi::export]
pub fn totp_code(key: String, now: i64) -> Option<OneTimeCode> {
    vault::totp_code(&key, now).map(|code| OneTimeCode {
        code: code.code,
        seconds_left: code.seconds_left as u32,
        period: code.period as u32,
    })
}

#[uniffi::export]
pub fn check(response: Response) -> Result<()> {
    client::Response::from(response).ok().map(|_| ()).map_err(MysyncError::from)
}

// ------------------------------------------------------------------ SignIn

/// Signing in, in three steps: [`SignIn::params_request`], then
/// [`SignIn::login_request`] with its answer, then [`SignIn::session`].
#[derive(uniffi::Object)]
pub struct SignIn(Mutex<client::SignIn>);

#[uniffi::export]
impl SignIn {
    #[uniffi::constructor]
    /// `device` is what the account's list of sign-ins calls this one: "iPhone".
    pub fn new(server: String, username: String, device: String) -> Arc<SignIn> {
        Arc::new(SignIn(Mutex::new(client::SignIn::new(&server, &username, &device))))
    }

    pub fn params_request(&self) -> Request {
        lock(&self.0).params_request().into()
    }

    /// `code` is the one from the authenticator app, or empty. Takes a second
    /// or two: not for the main thread.
    pub fn login_request(&self, password: String, code: String, params: Response) -> Result<Request> {
        Ok(lock(&self.0).login_request(&password, &code, &params.into())?.into())
    }

    pub fn session(&self, login: Response) -> Result<SessionInfo> {
        let session = lock(&self.0).session(&login.into())?;
        Ok(SessionInfo {
            server: session.server,
            username: session.username,
            token: session.token,
            master_key: session.master_key,
        })
    }
}

// ----------------------------------------------------------------- Replica

/// The notes on this device.
#[derive(uniffi::Object)]
pub struct Replica(Mutex<mysync_core::Replica>);

#[derive(uniffi::Object)]
pub struct FileUpload(Mutex<mysync_core::files::Manifest>);

#[uniffi::export]
impl FileUpload {
    #[uniffi::constructor]
    pub fn new(size: u64, mime: String) -> Result<Arc<Self>> {
        Ok(Arc::new(Self(Mutex::new(mysync_core::files::Manifest::new(size, mime)?))))
    }

    pub fn push(&self, bytes: Vec<u8>) -> Result<Vec<u8>> {
        Ok(lock(&self.0).push(&bytes)?)
    }
    pub fn last_hash(&self) -> Option<String> {
        lock(&self.0).chunks.last().cloned()
    }
    pub fn manifest(&self) -> Result<String> {
        serde_json::to_string(&*lock(&self.0)).map_err(invalid)
    }
}

#[derive(uniffi::Object)]
pub struct FileDownload(mysync_core::files::Manifest);

#[uniffi::export]
impl FileDownload {
    #[uniffi::constructor]
    pub fn new(manifest: String) -> Result<Arc<Self>> {
        let m: mysync_core::files::Manifest = serde_json::from_str(&manifest).map_err(invalid)?;
        m.validate()?;
        Ok(Arc::new(Self(m)))
    }

    pub fn read(&self, index: u32, bytes: Vec<u8>) -> Result<Vec<u8>> {
        Ok(self.0.read(index as usize, &bytes)?)
    }
}

#[uniffi::export]
impl Replica {
    pub fn file_manifest(&self, id: String, key: String) -> Result<String> {
        serde_json::to_string(&lock(&self.0).file_manifest(&id, &key)?).map_err(invalid)
    }
    pub fn file_records(&self) -> Result<String> {
        serde_json::to_string(&lock(&self.0).files()).map_err(invalid)
    }
    pub fn delete_binned_file(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_binned_file(&id, now)?)
    }
    pub fn empty_file_bin(&self, now: i64) -> Result<()> {
        Ok(lock(&self.0).empty_file_bin(now)?)
    }
    /// The files deleted for good whose data the server can remove now.
    /// Store what `drain_persist` gives after it.
    pub fn file_removals(&self) -> Vec<String> {
        lock(&self.0).file_removals()
    }
    pub fn save_file(&self, id: String, patch: String, now: i64) -> Result<String> {
        let mut replica = lock(&self.0);
        let mut fields = replica.get(&id).map(|i| i.content.fields).unwrap_or_default();
        let changes: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&patch).map_err(invalid)?;
        for (key, value) in changes {
            if value.is_null() {
                fields.remove(&key);
            } else {
                fields.insert(key, value);
            }
        }
        Ok(replica.save_file(&id, fields, now)?)
    }
}

#[uniffi::export]
impl Replica {
    /// `records` is everything stored from [`Replica::drain_persist`] so far.
    #[uniffi::constructor]
    pub fn new(master_key: String, records: Vec<StoredRecord>) -> Result<Arc<Replica>> {
        let key = crypto::decode_key(&master_key)?;
        let replica = mysync_core::Replica::load(key, records.iter().map(|r| (r.key.as_str(), r.value.as_str())))?;
        Ok(Arc::new(Replica(Mutex::new(replica))))
    }

    /// Takes in what an extension of the app stored beside this replica's
    /// records while the app was running (the passkey the vault's AutoFill
    /// extension made); says how many items. `records` is everything that is
    /// stored. Only when all of [`Replica::drain_persist`] is stored and no
    /// sync is under way.
    pub fn adopt(&self, records: Vec<StoredRecord>) -> u32 {
        lock(&self.0).adopt(records.iter().map(|r| (r.key.as_str(), r.value.as_str()))) as u32
    }

    /// What to write to the device's storage now. Call it after every change
    /// and every sync, and store all of it before anything else is stored.
    pub fn drain_persist(&self) -> Result<Vec<StorageChange>> {
        let ops = lock(&self.0).drain_persist()?;
        Ok(ops.into_iter().map(|op| StorageChange { key: op.key, value: op.value }).collect())
    }

    /// Those of `drain_persist`'s records that say which chunks the server
    /// is still to remove, and none of the others: for an extension that
    /// stores no copy of the account, and has only what its uploads have
    /// sent to remember. A replica made from them alone knows, once it has
    /// synced, which are left to remove (`file_removals`).
    pub fn drain_removals(&self) -> Result<Vec<StorageChange>> {
        let ops = lock(&self.0).drain_removals()?;
        Ok(ops.into_iter().map(|op| StorageChange { key: op.key, value: op.value }).collect())
    }

    /// Every note that is not in the bin, the most recently changed first.
    pub fn notes(&self) -> Vec<Note> {
        all(lock(&self.0).notes())
    }

    pub fn note(&self, id: String) -> Option<Note> {
        lock(&self.0).note(&id).map(Note::from)
    }

    /// The notes in the bin, the most recently binned first.
    pub fn bin(&self) -> Vec<Note> {
        all(lock(&self.0).bin())
    }

    /// The ids of the notes a search finds.
    pub fn matching(&self, query_json: String) -> Result<Vec<String>> {
        Ok(lock(&self.0).matching(&query(&query_json)?))
    }

    /// Every tag in use, with the number of notes that carry it.
    pub fn tags(&self) -> Vec<TagCount> {
        lock(&self.0).tags().into_iter().map(|t| TagCount { tag: t.tag, count: t.count as u32 }).collect()
    }

    /// The saved searches, by name.
    pub fn views(&self) -> Vec<SavedView> {
        let views = lock(&self.0).views();
        views
            .into_iter()
            .map(|view| SavedView {
                id: view.id,
                name: view.name,
                query_json: view.query.and_then(|query| serde_json::to_string(&query).ok()),
                description: view.description,
                count: view.count as u32,
            })
            .collect()
    }

    /// The account's settings, the same on every device.
    pub fn settings(&self) -> Settings {
        let settings = lock(&self.0).settings();
        Settings { typing_assistance: settings.typing_assistance, half_stars: settings.half_stars }
    }

    /// Whether a book may be given half a star. Turned off again, the
    /// halves that books have stay.
    pub fn set_half_stars(&self, on: bool, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_setting("halfStars", on.into(), now)?)
    }

    /// Whether the device may check spelling, correct and capitalise while typing.
    pub fn set_typing_assistance(&self, on: bool, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_setting("typingAssistance", on.into(), now)?)
    }

    /// What importing the backup would do, in words.
    pub fn import_summary(&self, backup: &Backup) -> ImportSummary {
        summary(lock(&self.0).import_summary(&backup.0))
    }

    /// Brings in the notes of the backup that are not here yet, with their
    /// titles, tags, dates and links; a note imported before is left alone.
    /// Says how many came.
    pub fn import_notes(&self, backup: &Backup) -> Result<u32> {
        Ok(lock(&self.0).import_notes(&backup.0)? as u32)
    }

    /// A zip with one Markdown file per note that is not in the bin, readable
    /// without mysync. Nothing in it is encrypted.
    pub fn export_zip(&self) -> Vec<u8> {
        lock(&self.0).export_zip()
    }

    /// The notes whose text links to this note.
    pub fn linking_to(&self, id: String) -> Vec<Note> {
        all(lock(&self.0).linking_to(&id))
    }

    pub fn theme(&self) -> String {
        lock(&self.0).theme().into()
    }

    pub fn set_theme(&self, theme: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_theme(&theme, now)?)
    }

    /// Number of changes not yet confirmed by the server.
    pub fn unsent(&self) -> u32 {
        lock(&self.0).unsent() as u32
    }

    // ---- The password vault ----

    /// Every contact that is not in the bin, by name.
    pub fn contacts(&self) -> Vec<Contact> {
        all_contacts(lock(&self.0).contacts())
    }

    /// The contacts in the bin, the most recently binned first.
    pub fn contact_bin(&self) -> Vec<Contact> {
        all_contacts(lock(&self.0).contact_bin())
    }

    pub fn contact(&self, id: String) -> Option<Contact> {
        lock(&self.0).contact(&id).map(Contact::from)
    }

    /// The contacts that fit what was typed in the search field.
    pub fn find_contacts(&self, text: String) -> Vec<Contact> {
        all_contacts(lock(&self.0).find_contacts(&text))
    }

    /// Stores what was filled in: a new contact when `id` is missing,
    /// otherwise that contact changed. Gives back the contact's id.
    pub fn save_contact(&self, id: Option<String>, typed: TypedContact, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_contact(id.as_deref(), &typed.into(), now)?)
    }

    /// Makes a contact what it was in an earlier version. That is one more
    /// change: the versions in between stay in the history.
    pub fn revert_contact(&self, id: String, version: TypedContact, now: i64) -> Result<()> {
        Ok(lock(&self.0).revert_contact(&id, &version.into(), now)?)
    }

    /// Says that a contact is the user's own card, or no longer is. One at
    /// most is, and it leads the list.
    pub fn set_my_contact(&self, id: String, mine: bool, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_my_contact(&id, mine, now)?)
    }

    /// Deleting: the contact goes to the bin and stays there.
    pub fn trash_contact(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash_contact(&id, now)?)
    }

    pub fn restore_contact(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_contact(&id, now)?)
    }

    /// Deletes the contacts in the bin for good; says how many.
    pub fn empty_contact_bin(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).empty_contact_bin(now)? as u32)
    }

    /// What importing the file would do, in words.
    pub fn contact_import_summary(&self, file: &ContactFile) -> ImportSummary {
        summary(lock(&self.0).contact_import_summary(&file.0))
    }

    /// Brings in the contacts of the file that are not here yet; says how many.
    pub fn import_contacts(&self, file: &ContactFile, now: i64) -> Result<u32> {
        Ok(lock(&self.0).import_contacts(&file.0, now)? as u32)
    }

    /// Every contact that is not in the bin as a vCard file other address
    /// books read. Nothing in it is encrypted.
    pub fn export_contacts_vcf(&self) -> String {
        lock(&self.0).export_contacts_vcf()
    }

    /// Every login that is not in the bin, by name.
    pub fn logins(&self) -> Vec<Login> {
        all_logins(lock(&self.0).logins())
    }

    /// The logins in the bin, the most recently binned first.
    pub fn login_bin(&self) -> Vec<Login> {
        all_logins(lock(&self.0).login_bin())
    }

    pub fn login(&self, id: String) -> Option<Login> {
        lock(&self.0).login(&id).map(Login::from)
    }

    /// The logins that fit what was typed in the search field; a password is
    /// never searched.
    pub fn find_logins(&self, text: String) -> Vec<Login> {
        all_logins(lock(&self.0).find_logins(&text))
    }

    /// The reports on the logins that are not in the bin; worked out on
    /// this device.
    pub fn login_reports(&self) -> Vec<LoginReport> {
        lock(&self.0).login_reports().into_iter().map(LoginReport::from).collect()
    }

    /// Stores what was filled in: a new login when `id` is missing, otherwise
    /// that login changed. Gives back the login's id.
    pub fn save_login(&self, id: Option<String>, typed: TypedLogin, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_login(id.as_deref(), &typed.into(), now)?)
    }

    /// Makes a login what it was in an earlier version. That is one more
    /// change: the versions in between stay in the history.
    pub fn revert_login(&self, id: String, version: Login, now: i64) -> Result<()> {
        let typed = TypedLogin {
            kind: version.kind,
            details: version.details,
            name: version.name,
            username: version.username,
            email: version.email,
            phone: version.phone,
            password: version.password,
            url: version.url,
            totp: version.totp,
            notes: version.notes,
        };
        Ok(lock(&self.0).revert_login(&id, &typed.into(), now)?)
    }

    /// Deleting: the login goes to the bin and stays there.
    pub fn trash_login(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash_login(&id, now)?)
    }

    pub fn restore_login(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_login(&id, now)?)
    }

    /// Deletes the logins in the bin for good; says how many.
    pub fn empty_login_bin(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).empty_login_bin(now)? as u32)
    }

    /// What importing the file would do, in words.
    pub fn login_import_summary(&self, file: &LoginFile) -> ImportSummary {
        summary(lock(&self.0).login_import_summary(&file.0))
    }

    /// Brings in the logins of the file that are not here yet; says how many.
    pub fn import_logins(&self, file: &LoginFile, now: i64) -> Result<u32> {
        Ok(lock(&self.0).import_logins(&file.0, now)? as u32)
    }

    /// Every login that is not in the bin as a CSV file other password
    /// managers read. Nothing in it is encrypted.
    pub fn export_logins_csv(&self) -> String {
        lock(&self.0).export_logins_csv()
    }

    pub fn export_vault_json(&self) -> String {
        lock(&self.0).export_vault_json()
    }

    pub fn export_repo_accounts_json(&self) -> String {
        lock(&self.0).export_repo_accounts_json()
    }

    /// Every passkey that is not in the bin.
    pub fn passkeys(&self) -> Vec<Passkey> {
        let passkeys = lock(&self.0).passkeys();
        passkeys
            .into_iter()
            .map(|passkey| Passkey {
                id: passkey.id,
                title: passkey.title,
                rp_id: passkey.rp_id,
                user_name: passkey.user_name,
                credential_id: passkey.credential_id,
                user_handle: passkey.user_handle,
            })
            .collect()
    }

    /// Makes a passkey for an account on a site and keeps it as an entry of
    /// the vault. `user_verified` says whether the device made sure who is
    /// holding it (Face ID, Touch ID or the passcode).
    pub fn create_passkey(
        &self,
        rp_id: String,
        user_name: String,
        user_handle: Vec<u8>,
        user_verified: bool,
        now: i64,
    ) -> Result<PasskeyRegistration> {
        let made: passkeys::Registered =
            lock(&self.0).create_passkey(&rp_id, &user_name, &user_handle, user_verified, now)?;
        Ok(PasskeyRegistration {
            id: made.id,
            credential_id: made.credential_id,
            attestation_object: made.attestation_object,
        })
    }

    /// Signs in with the passkey kept in the entry `id`: signs what the site
    /// sent, of which the system hands over the hash.
    pub fn passkey_assertion(
        &self,
        id: String,
        client_data_hash: Vec<u8>,
        user_verified: bool,
    ) -> Result<PasskeyAssertion> {
        let signed = lock(&self.0).passkey_assertion(&id, &client_data_hash, user_verified)?;
        Ok(PasskeyAssertion {
            rp_id: signed.rp_id,
            credential_id: signed.credential_id,
            user_handle: signed.user_handle,
            authenticator_data: signed.authenticator_data,
            signature: signed.signature,
        })
    }

    // ---- The books ----

    pub fn book(&self, id: String) -> Option<Book> {
        lock(&self.0).book(&id).map(Book::from)
    }

    /// The books that are not in the bin: those of a shelf, or all of them
    /// without one; with `tag`, those that carry it; with `text`, those a
    /// search finds. In the order of the shelf.
    pub fn books(&self, shelf: Option<BookStatus>, tag: String, text: String) -> Vec<Book> {
        all_books(lock(&self.0).books(shelf.map(books::Status::from), &tag, &text))
    }

    /// The books that are not in the bin and fit the listing, in its order.
    pub fn list_books(&self, listing: BookListing) -> Result<Vec<Book>> {
        let listing = books::Listing {
            shelf: listing.shelf.map(books::Status::from),
            tag: listing.tag,
            genre: listing.genre,
            text: listing.text,
            query: listing.query_json.as_deref().map(book_query).transpose()?,
            sort: listing.sort.into(),
            descending: listing.descending,
        };
        Ok(all_books(lock(&self.0).list_books(&listing)))
    }

    /// The genres the books are of, by name, each with how many are of it.
    pub fn book_genres(&self) -> Vec<BookGenre> {
        let genres = lock(&self.0).book_genres();
        genres.into_iter().map(|genre| BookGenre { genre: genre.genre, count: genre.count as u32 }).collect()
    }

    /// The saved searches of the books, by name.
    pub fn book_views(&self) -> Vec<BookView> {
        let views = lock(&self.0).book_views();
        views
            .into_iter()
            .map(|view| BookView {
                id: view.id,
                name: view.name,
                query_json: view.query.and_then(|query| serde_json::to_string(&query).ok()),
                description: view.description,
                count: view.count as u32,
                sort: view.sort.into(),
                descending: view.descending,
            })
            .collect()
    }

    /// Saves a search under a name, with the order its books are shown in;
    /// a new view when `id` is missing, which needs a name and a search.
    /// Of a view that is there already, what is missing here stays as it
    /// is now: a form says only what it changed. Gives back the view's id.
    pub fn save_book_view(
        &self,
        id: Option<String>,
        name: Option<String>,
        query_json: Option<String>,
        sort: Option<BookSort>,
        descending: Option<bool>,
        now: i64,
    ) -> Result<String> {
        let typed = books::TypedView { name, query: query_json, sort: sort.map(Into::into), descending };
        Ok(lock(&self.0).save_book_view(id.as_deref(), &typed, now)?)
    }

    /// A genre as the list of genres writes it, however it is written
    /// here; none when no book is of it.
    pub fn book_genre(&self, name: String) -> Option<String> {
        lock(&self.0).book_genre(&name)
    }

    /// Deletes a view for good; the books it shows are not touched.
    pub fn delete_book_view(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_book_view(&id, now)?)
    }

    /// The books in the bin, the most recently binned first.
    pub fn book_bin(&self) -> Vec<Book> {
        all_books(lock(&self.0).book_bin())
    }

    /// How many books stand where, how many quotes there are and how much is in the bin.
    pub fn book_counts(&self) -> BookCounts {
        let counts = lock(&self.0).book_counts();
        BookCounts {
            want: counts.want as u32,
            reading: counts.reading as u32,
            read: counts.read as u32,
            quotes: counts.quotes as u32,
            photos: counts.photos as u32,
            binned: counts.binned as u32,
        }
    }

    /// The tags the books carry, by name, each with how many carry it.
    pub fn book_tags(&self) -> Vec<BookTag> {
        let tags = lock(&self.0).book_tags();
        tags.into_iter().map(|tag| BookTag { tag: tag.tag, count: tag.count as u32 }).collect()
    }

    /// Stores what was filled in: a new book when `id` is missing, otherwise
    /// that book changed. Gives back the book's id.
    pub fn save_book(&self, id: Option<String>, typed: TypedBook, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_book(id.as_deref(), &typed.into(), now)?)
    }

    /// Starts reading a book on `today`.
    pub fn start_reading(&self, id: String, today: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).start_reading(&id, &today, now)?)
    }

    /// The book was read to the end on `day`; an empty one for a day nobody remembers.
    pub fn finish_reading(&self, id: String, day: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).finish_reading(&id, &day, now)?)
    }

    /// Puts a book that is being read back where it was.
    pub fn stop_reading(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).stop_reading(&id, now)?)
    }

    /// Makes a book's readings and the page it was read to what they were in `before`.
    pub fn restore_readings(&self, before: Book, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_readings(&before.id, &readings(before.readings), before.page, now)?)
    }

    /// Says which page a book has been read to; none for no page.
    pub fn set_book_page(&self, id: String, page: Option<u32>, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_book_page(&id, page, now)?)
    }

    /// Gives a book half a star to five stars (`3.5`); none takes them away.
    pub fn rate_book(&self, id: String, stars: Option<f64>, now: i64) -> Result<()> {
        Ok(lock(&self.0).rate_book(&id, stars.map(books::Stars::of), now)?)
    }

    /// Deleting: the book goes to the bin and stays there, its quotes and cover with it.
    pub fn trash_book(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash_book(&id, now)?)
    }

    pub fn restore_book(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_book(&id, now)?)
    }

    /// Puts several books in the bin; gives back the ids of those that went: the ones to restore.
    pub fn trash_books(&self, ids: Vec<String>, now: i64) -> Result<Vec<String>> {
        Ok(lock(&self.0).trash_books(&ids, now)?)
    }

    /// Takes several books back out of the bin; says how many came back.
    pub fn restore_books(&self, ids: Vec<String>, now: i64) -> Result<u32> {
        Ok(lock(&self.0).restore_books(&ids, now)? as u32)
    }

    /// Deletes what is in the books' bin for good; says how many books and quotes went.
    pub fn empty_book_bin(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).empty_book_bin(now)? as u32)
    }

    pub fn quote(&self, id: String) -> Option<BookQuote> {
        lock(&self.0).quote(&id).map(BookQuote::from)
    }

    /// The quotes kept out of a book, in the order they were written down.
    pub fn quotes_of(&self, book: String) -> Vec<BookQuote> {
        all_quotes(lock(&self.0).quotes_of(&book))
    }

    /// Every quote, the latest first; with `text`, those a search finds.
    pub fn quotes(&self, text: String) -> Vec<BookQuote> {
        all_quotes(lock(&self.0).quotes(&text))
    }

    /// The quotes that are in the bin on their own.
    pub fn quote_bin(&self) -> Vec<BookQuote> {
        all_quotes(lock(&self.0).quote_bin())
    }

    /// Writes a quote: a new one out of `book` when `id` is missing, else
    /// that one changed. Gives back the quote's id.
    pub fn save_quote(&self, id: Option<String>, book: String, text: String, page: String, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_quote(id.as_deref(), &book, &text, &page, now)?)
    }

    pub fn trash_quote(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash_quote(&id, now)?)
    }

    pub fn restore_quote(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_quote(&id, now)?)
    }

    /// A book's cover, if it has one: a JPEG, PNG or WebP picture.
    pub fn book_cover(&self, book: String) -> Option<Vec<u8>> {
        lock(&self.0).book_cover(&book).map(|cover| cover.bytes)
    }

    /// Gives a book a cover: a JPEG, PNG or WebP picture the app has made small.
    pub fn set_book_cover(&self, book: String, picture: Vec<u8>, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_book_cover(&book, &picture, now)?)
    }

    pub fn remove_book_cover(&self, book: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).remove_book_cover(&book, now)?)
    }

    /// The photos kept with a book, in the order they were added.
    pub fn photos_of(&self, book: String) -> Vec<BookPhoto> {
        lock(&self.0).photos_of(&book).into_iter().map(BookPhoto::from).collect()
    }

    /// Every photo of a book that is not in the bin, the newest first.
    pub fn book_photos(&self) -> Vec<BookPhoto> {
        lock(&self.0).book_photos().into_iter().map(BookPhoto::from).collect()
    }

    /// The small picture of a photo: a JPEG, PNG or WebP.
    pub fn book_photo_thumb(&self, id: String) -> Option<Vec<u8>> {
        lock(&self.0).book_photo_thumb(&id).map(|thumb| thumb.bytes)
    }

    /// What [`FileDownload`] reads the photo itself with. It holds the
    /// photo's key: it is not to leave the device.
    pub fn book_photo_manifest(&self, id: String) -> Result<String> {
        serde_json::to_string(&lock(&self.0).book_photo_manifest(&id)?).map_err(invalid)
    }

    /// Keeps a photo with a book: `manifest` is what [`FileUpload`] gave
    /// once the photo's chunks were sent, `thumb` the small picture of it
    /// the app made. Says which photo it is.
    pub fn add_book_photo(&self, book: String, manifest: String, thumb: Vec<u8>, now: i64) -> Result<String> {
        let manifest: mysync_core::files::Manifest = serde_json::from_str(&manifest).map_err(invalid)?;
        Ok(lock(&self.0).add_book_photo(&book, &manifest, &thumb, now)?)
    }

    /// Deletes a photo for good. What the server keeps of it goes with
    /// `file_removals`, once the deletion has synced.
    pub fn delete_book_photo(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_book_photo(&id, now)?)
    }

    /// Deletes for good the covers and photos of books whose deletion this
    /// device has seen the server take or hand out; says how many went.
    /// For after a sync.
    pub fn drop_lost_book_parts(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).drop_lost_book_parts(now)? as u32)
    }

    /// Begins an upload whose chunks are written down as they are sent, so
    /// that the server can be asked to remove them if it never finishes.
    /// Says under which name.
    pub fn begin_upload(&self) -> Result<String> {
        Ok(lock(&self.0).begin_upload()?)
    }

    /// Writes down a chunk the upload is about to send. Store the replica
    /// before sending it.
    pub fn upload_sends(&self, upload: String, chunk: String) -> Result<()> {
        Ok(lock(&self.0).upload_sends(&upload, &chunk)?)
    }

    /// The upload is over; `kept` when an item names its chunks now.
    /// Otherwise they are removed with `file_removals`.
    pub fn end_upload(&self, upload: String, kept: bool) {
        lock(&self.0).end_upload(&upload, kept)
    }

    /// Reads Open Library's answers to [`book_lookup_requests`], in the order
    /// of the questions: the books it found, the likeliest first.
    pub fn read_book_lookup(&self, responses: Vec<Response>) -> Result<Vec<FoundBook>> {
        let responses: Vec<client::Response> = responses.into_iter().map(Into::into).collect();
        let found = lock(&self.0).read_book_lookup(&responses)?;
        Ok(found
            .into_iter()
            .map(|book| FoundBook {
                title: book.title,
                authors: book.authors,
                publisher: book.publisher,
                year: book.year,
                pages: book.pages,
                isbn: book.isbn,
                language: book.language,
                genres: book.genres,
                cover_url: book.cover_url,
                known: book.known,
            })
            .collect())
    }

    /// What importing the file would do, in words.
    pub fn book_import_summary(&self, file: &BookFile) -> ImportSummary {
        summary(lock(&self.0).book_import_summary(&file.0))
    }

    /// Brings in the books of the file that are not here yet; says how many.
    pub fn import_books(&self, file: &BookFile, now: i64) -> Result<u32> {
        Ok(lock(&self.0).import_books(&file.0, now)? as u32)
    }

    pub fn import_book_ids(&self, file: &BookFile, now: i64) -> Result<Vec<String>> {
        Ok(lock(&self.0).import_book_ids(&file.0, now)?)
    }

    pub fn missing_imported_covers(&self) -> Vec<String> {
        lock(&self.0).missing_imported_covers()
    }

    pub fn imported_cover_query(&self, id: String, by_title: bool) -> Option<String> {
        lock(&self.0).imported_cover_query(&id, by_title)
    }

    pub fn imported_cover_url(&self, id: String, query: String, body: String) -> Result<Option<String>> {
        Ok(lock(&self.0).imported_cover_url(&id, &query, &body)?)
    }

    pub fn save_imported_cover(&self, id: String, query: String, picture: Vec<u8>, now: i64) -> Result<bool> {
        Ok(lock(&self.0).save_imported_cover(&id, &query, &picture, now)?)
    }

    /// Every book that is not in the bin, as JSON, each with its readings
    /// and its quotes. Nothing in it is encrypted.
    pub fn export_books_json(&self) -> String {
        lock(&self.0).export_books_json()
    }

    // ---- The recipes ----

    pub fn recipe(&self, id: String) -> Option<Recipe> {
        lock(&self.0).recipe(&id).map(Recipe::from)
    }

    /// The recipes that are not in the bin and fit the listing, in its order.
    pub fn list_recipes(&self, listing: RecipeListing) -> Result<Vec<Recipe>> {
        let listing = recipes::Listing {
            tag: listing.tag,
            text: listing.text,
            query: listing.query_json.as_deref().map(recipe_query).transpose()?,
            sort: listing.sort.into(),
            descending: listing.descending,
        };
        Ok(all_recipes(lock(&self.0).list_recipes(&listing)))
    }

    /// The recipes in the bin, the last one put there first.
    pub fn recipe_bin(&self) -> Vec<Recipe> {
        all_recipes(lock(&self.0).recipe_bin())
    }

    pub fn recipe_counts(&self) -> RecipeCounts {
        let counts = lock(&self.0).recipe_counts();
        RecipeCounts { recipes: counts.recipes as u32, photos: counts.photos as u32, binned: counts.binned as u32 }
    }

    /// The tags the recipes carry, by name, each with how many carry it.
    pub fn recipe_tags(&self) -> Vec<RecipeTag> {
        let tags = lock(&self.0).recipe_tags();
        tags.into_iter().map(|tag| RecipeTag { tag: tag.tag, count: tag.count as u32 }).collect()
    }

    /// Stores what was filled in: a new recipe when `id` is missing,
    /// otherwise that recipe changed. Gives back the recipe's id.
    pub fn save_recipe(&self, id: Option<String>, typed: TypedRecipe, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_recipe(id.as_deref(), &typed.into(), now)?)
    }

    /// A recipe's ingredients with their amounts for so many servings.
    pub fn recipe_ingredients(&self, id: String, servings: u32) -> Result<Vec<RecipeIngredient>> {
        Ok(recipe_lines(lock(&self.0).recipe_ingredients(&id, servings)?))
    }

    /// Says which of a recipe's photos is shown for it.
    pub fn set_recipe_picture(&self, id: String, photo: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_recipe_picture(&id, &photo, now)?)
    }

    pub fn trash_recipe(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash_recipe(&id, now)?)
    }

    pub fn restore_recipe(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_recipe(&id, now)?)
    }

    /// Deletes what is in the recipes' bin for good; says how many recipes went.
    pub fn empty_recipe_bin(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).empty_recipe_bin(now)? as u32)
    }

    /// Deletes for good the photos of recipes whose deletion this device
    /// has seen the server take or hand out; says how many went. For
    /// after a sync.
    pub fn drop_lost_recipe_parts(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).drop_lost_recipe_parts(now)? as u32)
    }

    /// The saved searches of the recipes, by name.
    pub fn recipe_views(&self) -> Vec<RecipeView> {
        let views = lock(&self.0).recipe_views();
        views
            .into_iter()
            .map(|view| RecipeView {
                id: view.id,
                name: view.name,
                query_json: view.query.and_then(|query| serde_json::to_string(&query).ok()),
                description: view.description,
                count: view.count as u32,
                sort: view.sort.into(),
                descending: view.descending,
            })
            .collect()
    }

    /// Saves a search under a name, with the order its recipes are shown
    /// in; a new view when `id` is missing, which needs a name and a
    /// search. Of a view that is there already, what is missing here stays
    /// as it is now. Gives back the view's id.
    pub fn save_recipe_view(
        &self,
        id: Option<String>,
        name: Option<String>,
        query_json: Option<String>,
        sort: Option<RecipeSort>,
        descending: Option<bool>,
        now: i64,
    ) -> Result<String> {
        let typed = recipes::TypedView { name, query: query_json, sort: sort.map(Into::into), descending };
        Ok(lock(&self.0).save_recipe_view(id.as_deref(), &typed, now)?)
    }

    /// Deletes a view for good; the recipes it shows are not touched.
    pub fn delete_recipe_view(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_recipe_view(&id, now)?)
    }

    /// The photos kept with a recipe, in the order they were added.
    pub fn recipe_photos_of(&self, recipe: String) -> Vec<RecipePhoto> {
        lock(&self.0).recipe_photos_of(&recipe).into_iter().map(RecipePhoto::from).collect()
    }

    /// Every photo of a recipe that is not in the bin, the newest first.
    pub fn recipe_photos(&self) -> Vec<RecipePhoto> {
        lock(&self.0).recipe_photos().into_iter().map(RecipePhoto::from).collect()
    }

    /// The small picture of a photo: a JPEG, PNG or WebP.
    pub fn recipe_photo_thumb(&self, id: String) -> Option<Vec<u8>> {
        lock(&self.0).recipe_photo_thumb(&id).map(|thumb| thumb.bytes)
    }

    /// What [`FileDownload`] reads the photo itself with. It holds the
    /// photo's key: it is not to leave the device.
    pub fn recipe_photo_manifest(&self, id: String) -> Result<String> {
        serde_json::to_string(&lock(&self.0).recipe_photo_manifest(&id)?).map_err(invalid)
    }

    /// Keeps a photo with a recipe: `manifest` is what [`FileUpload`] gave
    /// once the photo's chunks were sent, `thumb` the small picture of it
    /// the app made. Says which photo it is.
    pub fn add_recipe_photo(
        &self,
        recipe: String,
        manifest: String,
        thumb: Vec<u8>,
        role: RecipePhotoRole,
        now: i64,
    ) -> Result<String> {
        let manifest: mysync_core::files::Manifest = serde_json::from_str(&manifest).map_err(invalid)?;
        let role = match role {
            RecipePhotoRole::Dish => recipes::Role::Dish,
            RecipePhotoRole::Page => recipes::Role::Page,
        };
        Ok(lock(&self.0).add_recipe_photo(&recipe, &manifest, &thumb, role, now)?)
    }

    /// Deletes a photo for good. What the server keeps of it goes with
    /// `file_removals`, once the deletion has synced.
    pub fn delete_recipe_photo(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_recipe_photo(&id, now)?)
    }

    /// The account's settings for recipes. The key itself is not in them.
    pub fn recipe_settings(&self) -> RecipeSettings {
        let settings = lock(&self.0).recipe_settings();
        RecipeSettings {
            language: settings.language,
            model: settings.model,
            model_available: settings.model_available,
            has_key: settings.has_key,
            key_ending: settings.key_ending,
        }
    }

    /// The language every recipe that is read is written down in.
    pub fn set_recipe_language(&self, language: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_recipe_language(&language, now)?)
    }

    /// The models a recipe can be read by, grouped by provider: those each
    /// provider last said it has.
    pub fn recipe_models(&self) -> Vec<RecipeModel> {
        let models = lock(&self.0).recipe_models();
        models.into_iter().map(|model| RecipeModel { id: model.id, name: model.name }).collect()
    }

    /// The model to begin with of a provider: OpenAI, or else Anthropic.
    /// Where it has none to offer, one it no longer has stands for it.
    pub fn default_recipe_model(&self, openai: bool) -> String {
        let provider = if openai { recipes::Provider::OpenAi } else { recipes::Provider::Anthropic };
        lock(&self.0).default_recipe_model(provider)
    }

    /// What a model is called, whether or not it is still there; its id
    /// where nothing more is known.
    pub fn recipe_model_name(&self, id: String) -> String {
        lock(&self.0).recipe_model_name(&id)
    }

    /// What to send to hear which models there are now: a request to each
    /// provider a key is kept for.
    pub fn recipe_model_requests(&self) -> Vec<ModelListRequest> {
        lock(&self.0).recipe_model_requests(false).into_iter().map(Into::into).collect()
    }

    /// Keeps the models in the answer to one of `recipe_model_requests`,
    /// on this device alone. Says whether that changed anything; an answer
    /// that is no list of models changes nothing.
    pub fn take_recipe_models(&self, request: ModelListRequest, response: Response, now: i64) -> bool {
        lock(&self.0).take_recipe_models(&request.into(), &response.into(), now)
    }

    /// The model that reads: the id of one of `recipe_models`.
    pub fn set_recipe_model(&self, model: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_recipe_model(&model, now)?)
    }

    /// Keeps the key recipes are read with; an empty one forgets it.
    pub fn set_recipe_key(&self, key: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).set_recipe_key(&key, now)?)
    }

    /// What to send to have a recipe read. `source` says what is handed
    /// over: pages, a dish, text or a link; `text` is the pasted text, the
    /// page's address, or a word about the pictures. Fails, with the
    /// reason, when there is nothing to read or no key.
    pub fn scan_recipe_request(
        &self,
        source: RecipeOrigin,
        text: String,
        pictures: Vec<RecipePicture>,
    ) -> Result<ModelRequest> {
        let scan = recipes::Scan {
            source: source.into(),
            pictures: pictures
                .into_iter()
                .map(|picture| recipes::Picture { mime: picture.mime, bytes: picture.bytes })
                .collect(),
            text,
        };
        Ok(lock(&self.0).scan_request(&scan, false)?.into())
    }

    /// Every recipe that is not in the bin, as JSON. Nothing in it is
    /// encrypted; the photos and the key are not in it.
    pub fn export_recipes_json(&self) -> String {
        lock(&self.0).export_recipes_json()
    }

    // ---- The tasks ----

    /// Every task that is not in the bin, done or not, as JSON: the inbox,
    /// then each list with its tasks. Nothing in it is encrypted.
    pub fn export_tasks_json(&self) -> String {
        lock(&self.0).export_tasks_json()
    }

    pub fn task(&self, id: String) -> Option<TaskItem> {
        lock(&self.0).task(&id).map(TaskItem::from)
    }

    /// The lists, by name, each with how many tasks are to do in it on
    /// `today`. The inbox is not one of them: it is always there.
    pub fn task_lists(&self, today: String) -> Result<Vec<TaskList>> {
        let lists = lock(&self.0).task_lists(&today)?;
        Ok(lists
            .into_iter()
            .map(|list| TaskList { id: list.id, name: list.name, open_count: list.open as u32 })
            .collect())
    }

    /// What is to do in a list on `today`, the soonest first; the inbox is
    /// `""`. A task that shows from a later day is not among it.
    pub fn tasks_in(&self, list: String, today: String) -> Result<Vec<TaskItem>> {
        Ok(all_tasks(lock(&self.0).tasks_in(&list, &today)?))
    }

    /// The tasks of a list that show from a day after `today`, the first to
    /// show first.
    pub fn tasks_later_in(&self, list: String, today: String) -> Result<Vec<TaskItem>> {
        Ok(all_tasks(lock(&self.0).tasks_later_in(&list, &today)?))
    }

    /// Everything still to do, whichever list it is in and whether it shows
    /// yet or not.
    pub fn tasks_open(&self) -> Vec<TaskItem> {
        all_tasks(lock(&self.0).tasks_open())
    }

    /// What was ticked off in a list, the most recent first.
    pub fn tasks_done_in(&self, list: String) -> Vec<TaskItem> {
        all_tasks(lock(&self.0).tasks_done_in(&list))
    }

    /// Everything for `today`, where the user is: due then or before, or
    /// showing from then or before.
    pub fn tasks_due(&self, today: String) -> Result<Vec<TaskItem>> {
        Ok(all_tasks(lock(&self.0).tasks_due(&today)?))
    }

    /// Everything that comes after `today`, the soonest first: what shows
    /// from a later day, and what is due on one.
    pub fn tasks_upcoming(&self, today: String) -> Result<Vec<TaskItem>> {
        Ok(all_tasks(lock(&self.0).tasks_upcoming(&today)?))
    }

    /// The tasks in the bin, the most recently binned first.
    pub fn task_bin(&self) -> Vec<TaskItem> {
        all_tasks(lock(&self.0).task_bin())
    }

    /// Stores what was filled in: a new task when `id` is missing, otherwise
    /// that task changed. Gives back the task's id.
    pub fn save_task(&self, id: Option<String>, typed: TypedTask, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_task(id.as_deref(), &typed.into(), now)?)
    }

    /// Ticks a task off. One that repeats is due again instead, at its next
    /// time after `today`.
    pub fn complete_task(&self, id: String, now: i64, today: String) -> Result<()> {
        Ok(lock(&self.0).complete_task(&id, now, &today)?)
    }

    /// Takes a tick back: the task is to do again, due, last done and showing from as `before` was.
    pub fn untick_task(&self, before: TaskItem, now: i64) -> Result<()> {
        let (due, last_done) = (before.due.unwrap_or_default(), before.last_done.unwrap_or_default());
        let from = before.shows_from.unwrap_or_default();
        Ok(lock(&self.0).untick_task(&before.id, &due, &last_done, &from, now)?)
    }

    /// Makes a task that was ticked off one to do again.
    pub fn reopen_task(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).reopen_task(&id, now)?)
    }

    /// Deleting: the task goes to the bin and stays there.
    pub fn trash_task(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash_task(&id, now)?)
    }

    pub fn restore_task(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore_task(&id, now)?)
    }

    /// Deletes the tasks in the bin for good; says how many.
    pub fn empty_task_bin(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).empty_task_bin(now)? as u32)
    }

    /// Makes a list when `id` is missing, otherwise gives that one another
    /// name. Gives back the list's id.
    pub fn save_task_list(&self, id: Option<String>, name: String, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_task_list(id.as_deref(), &name, now)?)
    }

    /// Deletes a list; its tasks go to the bin. Says how many.
    pub fn delete_task_list(&self, id: String, now: i64) -> Result<u32> {
        Ok(lock(&self.0).delete_task_list(&id, now)? as u32)
    }

    pub fn finance_report(&self, plan: String) -> Result<String> {
        Ok(lock(&self.0).finance_report(&plan)?)
    }

    pub fn save_finance(&self, id: String, revision: String, input: String, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_finance(&id, &revision, &input, now)?)
    }

    pub fn delete_finance(&self, id: String, revision: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_finance(&id, &revision, now)?)
    }

    /// The accounts with GitHub and GitLab whose repositories are shown, by
    /// name, without their tokens.
    pub fn repo_accounts(&self) -> Vec<RepoAccount> {
        let accounts = lock(&self.0).repo_accounts();
        accounts
            .into_iter()
            .map(|account| RepoAccount {
                id: account.id,
                provider: account.provider,
                host: account.host,
                name: account.name,
                unsent: account.unsent,
                conflict_of: account.conflict_of,
            })
            .collect()
    }

    /// Writes an account, a new one when `id` is missing. Gives back the
    /// account's id.
    pub fn save_repo_account(&self, id: Option<String>, typed: TypedRepoAccount, now: i64) -> Result<String> {
        let typed = repos::Typed { provider: typed.provider, host: typed.host, name: typed.name, token: typed.token };
        Ok(lock(&self.0).save_repo_account(id.as_deref(), &typed, now)?)
    }

    /// Removes an account, and its token with it.
    pub fn delete_repo_account(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_repo_account(&id, now)?)
    }

    /// The request that lists an account's repositories, to send to the
    /// provider: the first ones, or those after `after`, which is the
    /// `next` of the answer before.
    pub fn repos_request(&self, id: String, after: Option<String>) -> Result<Request> {
        Ok(lock(&self.0).repos_request(&id, after.as_deref())?.into())
    }

    /// Reads the provider's answer to [`Replica::repos_request`].
    pub fn repos_page(&self, id: String, response: Response) -> Result<RepoPage> {
        let page = lock(&self.0).repos_page(&id, &response.into())?;
        Ok(RepoPage { login: page.login, repos: page.repos.into_iter().map(Repo::from).collect(), next: page.next })
    }

    /// Every repository of the accounts that were read, by name, with how
    /// its copies compare. An account that could not be read is left out,
    /// and then nothing is said to be missing from it.
    pub fn repo_overview(&self, loaded: Vec<LoadedRepos>) -> Vec<RepoRow> {
        let loaded: Vec<repos::Loaded> = loaded
            .into_iter()
            .map(|account| repos::Loaded {
                account: account.account,
                repos: account.repos.into_iter().map(repos::Repo::from).collect(),
                partial: account.partial,
            })
            .collect();
        let rows = lock(&self.0).repo_overview(&loaded);
        rows.into_iter()
            .map(|row| RepoRow {
                name: row.name,
                state: row.state.into(),
                behind: row.behind,
                missing: row.missing,
                text: row.text,
                copies: row
                    .copies
                    .into_iter()
                    .map(|copy| RepoCopy { account: copy.account, state: copy.state.into(), repo: copy.repo.into() })
                    .collect(),
            })
            .collect()
    }

    /// Seals what the providers last said, for the app to keep on the
    /// device: encrypted with the account's key, as it names private
    /// repositories.
    pub fn seal_repo_cache(&self, cached: Vec<CachedRepos>) -> Result<String> {
        let cached: Vec<repos::Cached> = cached
            .into_iter()
            .map(|cached| repos::Cached {
                account: cached.account,
                login: cached.login,
                at: cached.at,
                cut: cached.cut,
                repos: cached.repos.into_iter().map(repos::Repo::from).collect(),
            })
            .collect();
        Ok(lock(&self.0).seal_repo_cache(&cached)?)
    }

    /// What [`Replica::seal_repo_cache`] sealed, for the accounts that are
    /// still there; nothing when it cannot be read.
    pub fn open_repo_cache(&self, sealed: String) -> Vec<CachedRepos> {
        let cached = lock(&self.0).open_repo_cache(&sealed);
        cached
            .into_iter()
            .map(|cached| CachedRepos {
                account: cached.account,
                login: cached.login,
                at: cached.at,
                cut: cached.cut,
                repos: cached.repos.into_iter().map(Repo::from).collect(),
            })
            .collect()
    }

    /// The question of what a copy of a repository has: its branches and
    /// tags. `writing` for the copy that is to be brought up to date, so
    /// that a token that may only read is found out before anything is
    /// fetched.
    pub fn repo_refs_request(&self, place: RepoPlace, writing: bool) -> Result<GitRequest> {
        Ok(lock(&self.0).repo_refs_request(&place.into(), writing)?.into())
    }

    /// Works out what bringing `to` up to date with `from` would do, from
    /// their answers to [`Replica::repo_refs_request`]: the status and the
    /// body of each. `branch` is the default branch of `from`, `to_branch`
    /// that of `to`, empty when it has nothing in it.
    #[allow(clippy::too_many_arguments)]
    pub fn repo_update_plan(
        &self,
        from: RepoPlace,
        to: RepoPlace,
        branch: String,
        to_branch: String,
        from_status: u16,
        from_refs: Vec<u8>,
        to_status: u16,
        to_refs: Vec<u8>,
    ) -> Result<RepoPlan> {
        let plan = lock(&self.0).repo_update_plan(
            &from.into(),
            &to.into(),
            &branch,
            &to_branch,
            (from_status, &from_refs),
            (to_status, &to_refs),
        )?;
        Ok(plan.into())
    }

    /// The question, to the provider of `from`, of whether `to` is only
    /// behind: to send when the plan says `check`.
    pub fn repo_ancestry_request(&self, from: RepoPlace, plan: RepoPlan) -> Result<Request> {
        Ok(lock(&self.0).repo_ancestry_request(&from.into(), &plan.into())?.into())
    }

    /// Reads the answer to [`Replica::repo_ancestry_request`]: fails, with
    /// the reason in words, when `to` has commits that `from` does not have.
    pub fn repo_ancestry(&self, from: RepoPlace, to: RepoPlace, plan: RepoPlan, response: Response) -> Result<()> {
        Ok(lock(&self.0).repo_ancestry(&from.into(), &to.into(), &plan.into(), &response.into())?)
    }

    /// Asks `from` for what `to` lacks, as one pack. The answer is for a
    /// file: it can be large.
    pub fn repo_fetch_request(&self, from: RepoPlace, plan: RepoPlan) -> Result<GitRequest> {
        Ok(lock(&self.0).repo_fetch_request(&from.into(), &plan.into())?.into())
    }

    /// Where the pack starts in the answer to [`Replica::repo_fetch_request`],
    /// of which `head` is the first few hundred bytes.
    pub fn repo_pack_start(&self, from: RepoPlace, status: u16, head: Vec<u8>) -> Result<u64> {
        Ok(lock(&self.0).repo_pack_start(&from.into(), status, &head)?)
    }

    /// Hands `to` what was fetched: the `body` is what to send first, with
    /// the pack right behind it.
    pub fn repo_push_request(&self, to: RepoPlace, plan: RepoPlan) -> Result<GitRequest> {
        Ok(lock(&self.0).repo_push_request(&to.into(), &plan.into())?.into())
    }

    /// Reads what `to` answered to [`Replica::repo_push_request`]: what was
    /// done, in a sentence.
    pub fn repo_push_result(&self, to: RepoPlace, plan: RepoPlan, status: u16, body: Vec<u8>) -> Result<String> {
        Ok(lock(&self.0).repo_push_result(&to.into(), &plan.into(), status, &body)?)
    }

    /// A new note; gives back its id. `now` is milliseconds since 1970.
    pub fn create_note(&self, title: String, text: String, tags: Vec<String>, now: i64) -> Result<String> {
        Ok(lock(&self.0).create_note(&title, &text, &tags, now)?)
    }

    /// Changes a note's title, text or tags; what is left out stays as it is.
    /// Says whether anything changed.
    pub fn edit_note(
        &self,
        id: String,
        title: Option<String>,
        text: Option<String>,
        tags: Option<Vec<String>>,
        now: i64,
    ) -> Result<bool> {
        Ok(lock(&self.0).edit_note(&id, title, text, tags, now)?)
    }

    /// Takes in what was typed into a note's text: `shown` is the text the
    /// editor held before, `typed` what it holds now. Gives back the text the
    /// note has afterwards; where that is not `typed`, a sync changed the
    /// note in between and the editor shows what came back.
    pub fn type_note(&self, id: String, shown: String, typed: String, now: i64) -> Result<String> {
        Ok(lock(&self.0).type_note(&id, &shown, &typed, now)?)
    }

    /// Saves a search under a name; `id` names the view to change. Gives back the view's id.
    pub fn save_view(&self, id: Option<String>, name: String, query_json: String, now: i64) -> Result<String> {
        Ok(lock(&self.0).save_view(id.as_deref(), &name, &query_json, now)?)
    }

    /// Deletes a view for good. Notes go through [`Replica::trash`] instead.
    pub fn delete_view(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).delete_view(&id, now)?)
    }

    /// Deleting a note: it goes to the bin, where it stays until it is
    /// restored or the bin is emptied.
    pub fn trash(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).trash(&id, now)?)
    }

    pub fn restore(&self, id: String, now: i64) -> Result<()> {
        Ok(lock(&self.0).restore(&id, now)?)
    }

    /// Deletes what is in the bin for good. Gives back how many notes went.
    pub fn empty_bin(&self, now: i64) -> Result<u32> {
        Ok(lock(&self.0).empty_bin(now)? as u32)
    }

    pub fn trash_all(&self, ids: Vec<String>, now: i64) -> Result<u32> {
        Ok(lock(&self.0).trash_all(&ids, now)? as u32)
    }

    pub fn restore_all(&self, ids: Vec<String>, now: i64) -> Result<u32> {
        Ok(lock(&self.0).restore_all(&ids, now)? as u32)
    }

    /// Adds a tag to the notes, or takes it off them; how many changed.
    pub fn tag_all(&self, ids: Vec<String>, tag: String, add: bool, now: i64) -> Result<u32> {
        Ok(lock(&self.0).tag_all(&ids, &tag, add, now)? as u32)
    }
}

// ----------------------------------------------------------------- Session

/// A signed-in device: writes the requests and reads the answers.
#[derive(uniffi::Object)]
pub struct Session(client::Session);

#[uniffi::export]
impl Session {
    #[uniffi::constructor]
    pub fn new(info: SessionInfo) -> Arc<Session> {
        Arc::new(Session(info.into()))
    }

    /// Starts a sync; its answer goes to [`Session::finish_sync`].
    pub fn sync_request(&self, replica: &Replica) -> Result<Request> {
        Ok(self.0.sync_request(&mut lock(&replica.0))?.into())
    }

    /// Starts a sync that fetches what is new and sends nothing, for where
    /// the server will not take what waits here; its answer goes to
    /// [`Session::finish_sync`] like any other, and its `more` says only
    /// whether the server has more to give.
    pub fn fetch_request(&self, replica: &Replica) -> Result<Request> {
        Ok(self.0.fetch_request(&mut lock(&replica.0))?.into())
    }

    /// Takes in the answer to a sync. After a failure nothing is lost: every
    /// change stays marked as unsent, and the next sync sends it again.
    pub fn finish_sync(&self, replica: &Replica, response: Response) -> Result<SyncOutcome> {
        Ok(self.0.finish_sync(&mut lock(&replica.0), &response.into())?.into())
    }

    pub fn logout_request(&self) -> Request {
        self.0.logout_request().into()
    }

    /// Ends every other sign-in of the account; this one stays.
    pub fn logout_others_request(&self) -> Request {
        self.0.logout_others_request().into()
    }

    /// Asks for the account's sign-ins; read with [`Session::devices`].
    /// `device` is this device's name, as at signing in.
    pub fn devices_request(&self, device: String) -> Request {
        self.0.devices_request(&device).into()
    }

    /// The account's sign-ins, this one first. None from a server too old
    /// to keep the list.
    pub fn devices(&self, response: Response) -> Result<Option<Vec<Device>>> {
        let devices = self.0.devices(&response.into())?;
        Ok(devices.map(|devices| {
            devices
                .into_iter()
                .map(|device| Device {
                    id: device.id,
                    name: device.name,
                    signed_in_at: device.signed_in_at,
                    last_used_at: device.last_used_at,
                    current: device.current,
                })
                .collect()
        }))
    }

    /// Ends one other sign-in from the list; the server refuses to end this one.
    pub fn end_device_request(&self, id: String) -> Request {
        self.0.end_device_request(&id).into()
    }

    pub fn history_request(&self, id: String) -> Request {
        self.0.history_request(&id).into()
    }

    /// The request for the next page of an item's versions, after the page
    /// in `response`; none after the last. `sendHistory` in the Swift
    /// package follows them.
    pub fn next_history_request(&self, id: String, response: Response) -> Result<Option<Request>> {
        Ok(self.0.next_history_request(&id, &response.into())?.map(Request::from))
    }

    /// Joins fetched pages before a history reader compares adjacent versions.
    pub fn combine_history_pages(&self, responses: Vec<Response>) -> Result<Response> {
        let responses: Vec<_> = responses.into_iter().map(client::Response::from).collect();
        Ok(self.0.combine_revision_pages(&responses)?.into())
    }

    /// The requests that remove from the server the data of a file deleted
    /// for good, one of `Replica::file_removals`. `history` is what
    /// `sendHistory` gave for it. Send them in order, up to the first that
    /// fails, and give the answers to `finish_file_removal`.
    pub fn file_removal_requests(&self, replica: &Replica, id: String, history: Response) -> Result<Vec<Request>> {
        let requests = self.0.file_removal_requests(&mut lock(&replica.0), &id, &history.into())?;
        Ok(requests.into_iter().map(Request::from).collect())
    }

    /// The same for what an upload sent (`id`) that was made into the file
    /// `file` in a sync whose answer never came, where this replica, made
    /// anew and synced, does not have that file. The server gives up the
    /// file with the chunks, and does not make it when that sync arrives
    /// late. The answers go to `finish_file_removal`, with `id`.
    pub fn upload_removal_requests(
        &self,
        replica: &Replica,
        id: String,
        file: String,
        history: Response,
    ) -> Result<Vec<Request>> {
        let requests = self.0.upload_removal_requests(&mut lock(&replica.0), &id, &file, &history.into())?;
        Ok(requests.into_iter().map(Request::from).collect())
    }

    /// Takes in their answers. When all are good the file is forgotten
    /// here; otherwise it is asked again later. False when the server is
    /// one from before it could remove data.
    pub fn finish_file_removal(&self, replica: &Replica, id: String, responses: Vec<Response>) -> Result<bool> {
        let responses: Vec<_> = responses.into_iter().map(client::Response::from).collect();
        Ok(self.0.finish_file_removal(&mut lock(&replica.0), &id, &responses)?)
    }

    /// One fetched page, or combined pages, of a note's versions, newest first.
    pub fn history(&self, replica: &Replica, id: String, response: Response) -> Result<Vec<NoteVersion>> {
        let versions = self.0.history(&lock(&replica.0), &id, &response.into())?;
        Ok(versions
            .into_iter()
            .map(|v| NoteVersion {
                rev: v.rev,
                at: v.at,
                deleted: v.deleted,
                note: v.note.map(Note::from),
                what: v.what,
            })
            .collect())
    }

    /// Every version of a contact the server has, newest first; the request
    /// is [`Session::history_request`].
    pub fn contact_history(&self, replica: &Replica, id: String, response: Response) -> Result<Vec<ContactVersion>> {
        let versions = self.0.contact_history(&lock(&replica.0), &id, &response.into())?;
        Ok(versions
            .into_iter()
            .map(|v| ContactVersion {
                rev: v.rev,
                at: v.at,
                deleted: v.deleted,
                contact: v.contact.map(Contact::from),
                what: v.what,
            })
            .collect())
    }

    /// Every version of a login the server has, newest first; the request
    /// is [`Session::history_request`].
    pub fn login_history(&self, replica: &Replica, id: String, response: Response) -> Result<Vec<LoginVersion>> {
        let versions = self.0.login_history(&lock(&replica.0), &id, &response.into())?;
        Ok(versions
            .into_iter()
            .map(|v| LoginVersion {
                rev: v.rev,
                at: v.at,
                deleted: v.deleted,
                login: v.login.map(Login::from),
                what: v.what,
            })
            .collect())
    }

    /// First step of a new password: the account's current parameters.
    pub fn password_params_request(&self) -> Request {
        self.0.password_params_request().into()
    }

    /// Takes a few seconds: not for the main thread.
    pub fn password_request(&self, current: String, new: String, params: Response) -> Result<Request> {
        Ok(self.0.password_request(&current, &new, &params.into())?.into())
    }

    pub fn account_request(&self) -> Request {
        self.0.account_request().into()
    }

    /// Whether two-step sign-in is on, from the answer to [`Session::account_request`].
    pub fn two_step_on(&self, response: Response) -> Result<bool> {
        Ok(self.0.two_step_on(&response.into())?)
    }

    /// How many items the account holds on the server, from the answer to
    /// [`Session::account_request`]. None from a server too old to say.
    pub fn stored_items(&self, response: Response) -> Result<Option<u64>> {
        Ok(self.0.stored_items(&response.into())?)
    }

    /// Takes a few seconds: not for the main thread.
    pub fn two_step_setup_request(&self, current: String, params: Response) -> Result<Request> {
        Ok(self.0.two_step_setup_request(&current, &params.into())?.into())
    }

    pub fn two_step_setup(&self, response: Response) -> Result<TwoStepSetup> {
        let setup = self.0.two_step_setup(&response.into())?;
        Ok(TwoStepSetup { secret: setup.secret, uri: setup.uri })
    }

    pub fn two_step_enable_request(&self, code: String) -> Result<Request> {
        Ok(self.0.two_step_enable_request(&code)?.into())
    }

    pub fn two_step_disable_request(&self, code: String) -> Result<Request> {
        Ok(self.0.two_step_disable_request(&code)?.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_compared_through_the_bindings() {
        let replica = Replica::new(crypto::encode(&[7; 32]), vec![]).unwrap();
        let account = |provider: &str, token: &str| TypedRepoAccount {
            provider: provider.into(),
            host: String::new(),
            name: String::new(),
            token: token.into(),
        };
        let hub = replica.save_repo_account(None, account("github", "one"), 1).unwrap();
        let lab = replica.save_repo_account(None, account("gitlab", "two"), 1).unwrap();
        assert!(replica.save_repo_account(None, account("gitlab", ""), 1).is_err());
        let names: Vec<String> = replica.repo_accounts().into_iter().map(|account| account.name).collect();
        assert_eq!(names, ["GitHub", "GitLab"]);

        let request = replica.repos_request(lab.clone(), None).unwrap();
        assert_eq!((request.url.as_str(), request.token.as_deref()), ("https://gitlab.com/api/graphql", Some("two")));
        let refused = replica.repos_page(lab.clone(), Response { status: 401, body: String::new() }).unwrap_err();
        assert!(refused.to_string().contains("did not accept the token"));
        let body = r#"{"data":{"viewer":{"login":"ada","repositories":{"pageInfo":{"hasNextPage":false},"nodes":[
            {"name":"engine","nameWithOwner":"ada/engine","defaultBranchRef":{"name":"main","target":{"oid":"abc",
            "committedDate":"2026-12-07T16:58:32Z"}}}]}}}}"#;
        let page = replica.repos_page(hub.clone(), Response { status: 200, body: body.into() }).unwrap();
        assert_eq!((page.login.as_str(), page.repos.len(), page.next), ("ada", 1, None));

        let rows = replica.repo_overview(vec![
            LoadedRepos { account: hub.clone(), repos: page.repos.clone(), partial: false },
            LoadedRepos { account: lab.clone(), repos: vec![], partial: false },
        ]);
        assert_eq!(
            (rows[0].name.as_str(), rows[0].state.as_str(), rows[0].text.as_str()),
            ("engine", "missing", "Not on GitLab")
        );
        assert_eq!(rows[0].missing, std::slice::from_ref(&lab));
        let sealed = replica
            .seal_repo_cache(vec![CachedRepos {
                account: hub,
                login: page.login,
                at: 3,
                cut: false,
                repos: page.repos,
            }])
            .unwrap();
        assert_eq!(replica.open_repo_cache(sealed)[0].repos[0].name, "engine");
        replica.delete_repo_account(lab, 2).unwrap();
        assert_eq!(replica.repo_accounts().len(), 1);
    }

    #[test]
    fn notes_survive_a_restart_through_the_bindings() {
        let key = crypto::encode(&[7; 32]);
        let replica = Replica::new(key.clone(), vec![]).unwrap();
        let id = replica.create_note("Plan".into(), "one".into(), vec!["home".into()], 1).unwrap();
        assert!(replica.edit_note(id.clone(), None, Some("two".into()), None, 2).unwrap());
        assert!(!replica.edit_note(id.clone(), None, Some("two".into()), None, 3).unwrap());
        assert_eq!(replica.type_note(id.clone(), "two".into(), "two!".into(), 3).unwrap(), "two!");
        assert_eq!(replica.type_note(id.clone(), "two!".into(), "two".into(), 3).unwrap(), "two");
        let query = r#"{"kind":"group","items":[{"kind":"cond","field":"tag","value":"home"}]}"#;
        let view = replica.save_view(None, "At home".into(), query.into(), 4).unwrap();
        assert_eq!(replica.save_view(Some(view.clone()), "Home".into(), query.into(), 5).unwrap(), view);

        let stored: Vec<StoredRecord> = replica
            .drain_persist()
            .unwrap()
            .into_iter()
            .filter_map(|change| change.value.map(|value| StoredRecord { key: change.key, value }))
            .collect();
        let again = Replica::new(key, stored).unwrap();
        let note = again.note(id.clone()).unwrap();
        assert_eq!((note.title.as_str(), note.text.as_str(), note.unsent), ("Plan", "two", true));
        let views = again.views();
        assert_eq!((views[0].name.as_str(), views[0].count, views[0].description.as_str()), ("Home", 1, "tag: home"));
        assert_eq!(again.matching(views[0].query_json.clone().unwrap()).unwrap(), std::slice::from_ref(&id));

        again.trash(id.clone(), 6).unwrap();
        assert_eq!((again.notes().len(), again.bin().len(), again.empty_bin(7).unwrap()), (0, 1, 1));
        assert!(matches!(again.trash(id, 8), Err(MysyncError::Failed { status: 0, .. })));
        assert!(Replica::new("not a key".into(), vec![]).is_err());
    }

    #[test]
    fn recipe_models_are_refreshed_through_the_bindings() {
        let replica = Replica::new(crypto::encode(&[7; 32]), vec![]).unwrap();
        assert!(replica.recipe_model_requests().is_empty());
        replica.set_recipe_model("gpt-5.4".into(), 1).unwrap();
        replica.set_recipe_key("sk-proj-test".into(), 1).unwrap();
        let request = replica.recipe_model_requests().remove(0);
        assert_eq!(
            request.headers,
            [ModelHeader { name: "authorization".into(), value: "Bearer sk-proj-test".into() }]
        );
        assert!(!replica.take_recipe_models(request.clone(), Response { status: 0, body: String::new() }, 2));
        assert!(replica.recipe_settings().model_available);

        let list = Response { status: 200, body: r#"{"data":[{"id":"gpt-6.2-sol"}]}"#.into() };
        assert!(replica.take_recipe_models(request, list, 2));
        let models = replica.recipe_models();
        assert_eq!(models.last().unwrap(), &RecipeModel { id: "gpt-6.2-sol".into(), name: "GPT-6.2 Sol".into() });
        let settings = replica.recipe_settings();
        assert_eq!((settings.model.as_str(), settings.model_available), ("gpt-5.4", false));
        assert_eq!(replica.recipe_model_name(settings.model), "GPT-5.4");
    }

    #[test]
    fn book_import_goes_through_the_bindings() {
        let replica = Replica::new(crypto::encode(&[7; 32]), vec![]).unwrap();
        let file = read_books(b"Title,Author,Exclusive Shelf\nEmma,Jane Austen,read".to_vec()).unwrap();
        assert_eq!(replica.book_import_summary(&file).action, "Import 1 book");
        assert_eq!(replica.import_books(&file, 1).unwrap(), 1);
        assert_eq!(replica.book_counts().read, 1);
        assert_eq!(replica.import_books(&file, 2).unwrap(), 0);
        let id = replica.missing_imported_covers().remove(0);
        assert!(replica.imported_cover_query(id.clone(), false).is_none());
        let query = replica.imported_cover_query(id.clone(), true).unwrap();
        let body = r#"{"docs":[{"title":"Emma","author_name":["Jane Austen"],"cover_i":123}]}"#;
        let url = replica.imported_cover_url(id.clone(), query.clone(), body.into()).unwrap();
        assert_eq!(url.unwrap(), "https://covers.openlibrary.org/b/id/123-L.jpg?default=false");
        assert!(replica.save_imported_cover(id, query, vec![0xff, 0xd8, 0xff, 0xe0, 1, 2, 3], 3).unwrap());
        assert!(replica.missing_imported_covers().is_empty());
    }

    #[test]
    fn contacts_go_through_the_bindings() {
        let replica = Replica::new(crypto::encode(&[7; 32]), vec![]).unwrap();
        let vcf = "BEGIN:VCARD\nVERSION:3.0\nN:Lovelace;Ada;;;\nTEL;TYPE=CELL:079 1\nADR;TYPE=HOME:;;1 Main St;London;;W1;UK\nEND:VCARD\n";
        let file = read_vcards(vcf.as_bytes().to_vec()).unwrap();
        assert_eq!(replica.contact_import_summary(&file).action, "Import 1 contact");
        assert_eq!(replica.import_contacts(&file, 1).unwrap(), 1);
        let ada = replica.contacts().remove(0);
        assert_eq!((ada.title.as_str(), ada.typed.phones[0].label.as_str()), ("Ada Lovelace", "mobile"));
        assert_eq!(ada.typed.addresses[0].city, "London");
        let mut typed = ada.typed.clone();
        typed.birthday = "10.12.1815".into();
        assert!(replica.save_contact(Some(ada.id.clone()), typed.clone(), 2).is_err());
        typed.birthday = "1815-12-10".into();
        assert_eq!(replica.save_contact(Some(ada.id.clone()), typed, 2).unwrap(), ada.id);
        assert_eq!((replica.find_contacts("0791".into()).len(), replica.notes().len()), (1, 0));
        replica.revert_contact(ada.id.clone(), ada.typed.clone(), 3).unwrap();
        assert_eq!(replica.contact(ada.id.clone()).unwrap().typed, ada.typed);
        replica.set_my_contact(ada.id.clone(), true, 3).unwrap();
        assert!(replica.contacts()[0].me);
        replica.set_my_contact(ada.id.clone(), false, 3).unwrap();
        assert!(!replica.contact(ada.id.clone()).unwrap().me);
        replica.trash_contact(ada.id.clone(), 4).unwrap();
        assert!(replica.export_contacts_vcf().is_empty());
        assert_eq!((replica.contact_bin().len(), replica.empty_contact_bin(5).unwrap()), (1, 1));
        assert!(read_vcards(b"nothing".to_vec()).is_err());
    }

    #[test]
    fn logins_go_through_the_bindings() {
        let replica = Replica::new(crypto::encode(&[7; 32]), vec![]).unwrap();
        let typed = |password: &str, totp: &str| TypedLogin {
            kind: String::new(),
            details: vec![],
            name: "Bank".into(),
            username: "ann".into(),
            email: "ann@example.org".into(),
            phone: String::new(),
            password: password.into(),
            url: "bank.example".into(),
            totp: totp.into(),
            notes: String::new(),
        };
        let id = replica.save_login(None, typed("one", ""), 1).unwrap();
        assert_eq!(replica.save_login(Some(id.clone()), typed("two", "JBSWY3DPEHPK3PXP"), 2).unwrap(), id);
        assert!(replica.save_login(Some(id.clone()), typed("two", "not a key!"), 3).is_err());
        let login = replica.login(id.clone()).unwrap();
        assert_eq!((login.password.as_str(), login.host.as_str()), ("two", "bank.example"));
        assert_eq!((login.email.as_str(), login.account.as_str()), ("ann@example.org", "ann"));
        assert_eq!(totp_code(login.totp, 0).unwrap().code.len(), 6);
        assert_eq!((replica.find_logins("bank".into()).len(), replica.notes().len()), (1, 0));
        replica.save_login(None, typed("two", ""), 3).unwrap();
        let reports = replica.login_reports();
        assert_eq!((reports[0].id.as_str(), reports[0].groups[0].logins.len()), ("duplicates", 2));

        // A card: its lines are the core's to list, and come back filled in.
        let mut details = login_details("card".into());
        assert_eq!(details.len(), 6);
        details[2].value = "4111111111111111".into();
        let card = TypedLogin { kind: "card".into(), details, ..typed("", "") };
        let card = replica.save_login(None, card, 3).unwrap();
        let card = replica.login(card).unwrap();
        assert_eq!((card.kind.as_str(), card.subtitle.as_str()), ("card", "•••• 1111"));
        assert!(card.details[2].secret && login_details("note".into()).is_empty());
        replica.trash_login(card.id, 4).unwrap();
        assert_eq!(replica.empty_login_bin(4).unwrap(), 1);

        replica.trash_login(id, 4).unwrap();
        assert_eq!((replica.logins().len(), replica.login_bin().len()), (1, 1));
        assert_eq!(replica.empty_login_bin(5).unwrap(), 1);
        assert_eq!(generate_password(24, true, true, false).unwrap().chars().count(), 24);

        // An SSH key: a new pair, the server it opens, and how to reach it.
        let pair = generate_ssh_key("ann@phone".into()).unwrap();
        let mut details = login_details("ssh".into());
        assert!(details[4].secret && details[4].long && !details[3].long);
        for (detail, value) in details.iter_mut().zip(["example.org", "", "ann", "", &pair.private_key]) {
            detail.value = value.into();
        }
        let key = replica.save_login(None, TypedLogin { kind: "ssh".into(), details, ..typed("", "") }, 6).unwrap();
        let key = replica.login(key).unwrap();
        assert_eq!((key.link.as_deref(), key.command.as_str()), (Some("ssh://ann@example.org"), "ssh ann@example.org"));
        // What the app's own SSH client signs in with.
        assert!(!ssh_key_needs_passphrase(pair.private_key.clone()));
        let signing = ssh_signing_key(pair.private_key.clone(), String::new()).unwrap();
        assert_eq!((signing.algorithm.as_str(), signing.secret.len()), ("ed25519", 32));
        assert!(ssh_signing_key("no key".into(), String::new()).is_err());
        assert_eq!(key.details[3].value, pair.public_key);
    }
}
