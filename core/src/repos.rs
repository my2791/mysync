//! Repositories: one overview of the git repositories kept with several
//! providers, GitHub and GitLab, so that it shows at a glance whether a
//! backup copy is up to date.
//!
//! What is stored is only the accounts: for each, the provider, where it is
//! and a read-only token. An account is an encrypted item like a note, of
//! its own kind, so the token reaches the mysync server sealed and no other
//! app sees it. The repositories themselves are never stored: the app asks
//! the providers for them, straight from the device, with the requests
//! written here, and what comes back is read and compared here.
//!
//! Repositories are matched by name, whoever they belong to: `ada/engine` on
//! GitHub and `backup/engine` on GitLab are two copies of `engine`. Copies
//! are compared by the latest commit of their default branch.

use crate::client::{self, Failure, Request, Response};
use crate::replica::ItemView;
use crate::{Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const ACCOUNT: &str = "repo-account";
pub(crate) const GITHUB: &str = "github";
pub(crate) const GITLAB: &str = "gitlab";
/// How many repositories are asked for at once. GitHub works out the
/// checks of each as it answers, and is slow with more; GitLab is not.
const GITHUB_PAGE: u32 = 50;
const GITLAB_PAGE: u32 = 100;
/// What the cache of the repositories is sealed for.
const CACHE: &[u8] = b"mysync repos cache";

/// Whether an item of this kind is the repositories app's.
pub(crate) fn is_theirs(kind: &str) -> bool {
    kind == ACCOUNT
}

/// An account with a provider, without its token: that stays in the core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoAccount {
    pub id: String,
    /// "github" or "gitlab".
    pub provider: String,
    /// Where the provider is: `https://github.com`, or a server of one's own.
    pub host: String,
    /// What the user calls it.
    pub name: String,
    pub unsent: bool,
    pub conflict_of: Option<String>,
}

/// What a person fills in for an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Typed {
    pub provider: String,
    /// Empty for the provider's own site.
    pub host: String,
    /// Empty for the provider's name.
    pub name: String,
    /// Empty to keep the one the account has.
    pub token: String,
}

/// A repository as a provider has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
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

/// One answer of a provider: some repositories, and whether there are more.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RepoPage {
    /// Whose token it is, as the provider knows them.
    pub login: String,
    pub repos: Vec<Repo>,
    /// What to ask the next ones with; `None` when these were the last.
    pub next: Option<String>,
}

/// The repositories an account was found to have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Loaded {
    /// The account's id.
    pub account: String,
    pub repos: Vec<Repo>,
    /// Not all of them yet: the account is still being read. Nothing is
    /// said to be missing from it.
    pub partial: bool,
}

/// What an account's provider last said, kept on the device between runs
/// so that the app opens with it at once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cached {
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Copy {
    /// The id of the account it is in.
    pub account: String,
    /// Against the other copies: "same", "newest", "behind", "differs",
    /// "empty", or nothing when it is the only one.
    pub state: &'static str,
    #[serde(flatten)]
    pub repo: Repo,
}

/// A repository by its name, with every copy of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub name: String,
    /// The worst that is to say of it: "behind", "missing", "same", or
    /// "only" when there is one account and so nothing to compare.
    pub state: &'static str,
    /// Not all copies are at the same commit.
    pub behind: bool,
    /// The ids of the accounts that have no copy.
    pub missing: Vec<String>,
    /// The state in words: "GitLab is behind".
    pub text: String,
    pub copies: Vec<Copy>,
}

pub(crate) fn text(item: &ItemView, name: &str) -> String {
    item.content.fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string()
}

pub(crate) fn provider_name(provider: &str) -> &'static str {
    if provider == GITLAB {
        "GitLab"
    } else {
        "GitHub"
    }
}

pub(crate) fn own_site(provider: &str) -> &'static str {
    if provider == GITLAB {
        "https://gitlab.com"
    } else {
        "https://github.com"
    }
}

/// Tidies what was typed as the address of a provider: `git.example.org`
/// works, and so does a whole address copied from the browser.
fn host(typed: &str, provider: &str) -> Result<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(own_site(provider).into());
    }
    let (scheme, rest) = match typed.split_once("://") {
        Some((scheme, rest)) => (scheme.to_lowercase(), rest),
        None => ("https".into(), typed),
    };
    let name = rest.split(['/', '?', '#']).next().unwrap_or_default().to_lowercase();
    let plain = !name.is_empty()
        && !name.starts_with(['.', '-', ':'])
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
    if !plain || (scheme != "https" && scheme != "http") {
        return Err(Error::Refused(format!("“{typed}” is not an address; one is written like gitlab.example.org")));
    }
    let secure = scheme == "https";
    #[cfg(debug_assertions)]
    let secure = secure || (scheme == "http" && loopback(name));
    if !secure {
        return Err(Error::Refused(format!("“{typed}” is not a secure address; use HTTPS")));
    }
    // The API of github.com is on a name of its own; whatever way its
    // address was typed, it is the one site.
    let name = if provider == GITHUB && (name == "www.github.com" || name == "api.github.com") {
        "github.com".to_string()
    } else {
        name
    };
    Ok(format!("{scheme}://{name}"))
}

/// Plain HTTP is useful only for a development provider on this machine.
#[cfg(debug_assertions)]
fn loopback(name: &str) -> bool {
    let bracketed = name.strip_prefix('[').and_then(|name| name.split_once(']')).map(|(name, _)| name);
    let name = if let Some(name) = bracketed {
        name
    } else {
        name.split_once(':').map_or(name, |(name, _)| name)
    };
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// Checks hosts read from older stored accounts as well as newly typed ones.
pub(crate) fn checked_host(value: &str) -> Result<&str> {
    let (scheme, rest) = value.split_once("://").unwrap_or_default();
    let name = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let secure = scheme.eq_ignore_ascii_case("https");
    #[cfg(debug_assertions)]
    let secure = secure || (scheme.eq_ignore_ascii_case("http") && loopback(name));
    if secure {
        Ok(value)
    } else {
        Err(Error::Refused("a repository account needs an HTTPS address".into()))
    }
}

impl RepoAccount {
    pub(crate) fn of(item: &ItemView) -> RepoAccount {
        let provider = if text(item, "provider") == GITLAB { GITLAB } else { GITHUB };
        let stored = text(item, "host");
        RepoAccount {
            id: item.id.clone(),
            provider: provider.into(),
            host: if stored.is_empty() { own_site(provider).into() } else { stored },
            name: text(item, "name"),
            unsent: item.dirty,
            conflict_of: item.content.conflict_of.clone(),
        }
    }

    /// Where its questions are sent.
    fn endpoint(&self) -> Result<String> {
        checked_host(&self.host)?;
        if self.provider == GITHUB && self.host == own_site(GITHUB) {
            Ok("https://api.github.com/graphql".into())
        } else {
            Ok(format!("{}/api/graphql", self.host))
        }
    }
}

const GITHUB_QUERY: &str = "query($first: Int!, $after: String) { viewer { login repositories(first: $first, after: $after, \
    affiliations: [OWNER, ORGANIZATION_MEMBER, COLLABORATOR], ownerAffiliations: [OWNER, ORGANIZATION_MEMBER, COLLABORATOR], \
    orderBy: { field: NAME, direction: ASC }) { pageInfo { hasNextPage endCursor } nodes { name nameWithOwner url isPrivate \
    isFork isArchived pushedAt defaultBranchRef { name target { ... on Commit { oid committedDate messageHeadline \
    statusCheckRollup { state } } } } pullRequests(states: OPEN) { totalCount } } } } }";

const GITLAB_QUERY: &str = "query($first: Int!, $after: String) { currentUser { username } projects(membership: true, \
    first: $first, after: $after) { pageInfo { hasNextPage endCursor } nodes { path fullPath webUrl visibility archived \
    lastActivityAt mergeRequests(state: opened) { count } repository { rootRef \
    tree { lastCommit { sha committedDate title pipelines(first: 1) { nodes { status } } } } } } } }";

/// A moment as the providers write it, `2026-12-07T17:58:32+01:00` or with
/// a `Z`, in milliseconds since 1970.
fn moment(text: &str) -> Option<i64> {
    if !text.is_ascii() || text.len() < 20 {
        return None;
    }
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let zone = &text[19 + text[19..].find(['Z', '+', '-'])?..];
    let ahead = if zone == "Z" {
        0
    } else {
        let minutes = zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(zone.len() - 2..)?.parse::<i64>().ok()?;
        if zone.starts_with('-') {
            -minutes
        } else {
            minutes
        }
    };
    // Days from a date, counting from 1 March in 400-year eras (Howard
    // Hinnant's "days_from_civil").
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468;
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - ahead * 60) * 1000)
}

fn said<'a>(value: &'a Value, path: &str) -> &'a str {
    value.pointer(path).and_then(Value::as_str).unwrap_or_default()
}

fn flag(value: &Value, path: &str) -> bool {
    value.pointer(path).and_then(Value::as_bool).unwrap_or(false)
}

fn count(value: &Value, path: &str) -> u32 {
    value.pointer(path).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
}

fn github_repo(node: &Value) -> Repo {
    let ci = match said(node, "/defaultBranchRef/target/statusCheckRollup/state") {
        "SUCCESS" => "passed",
        "FAILURE" | "ERROR" => "failed",
        "PENDING" | "EXPECTED" => "running",
        _ => "",
    };
    Repo {
        name: said(node, "/name").into(),
        path: said(node, "/nameWithOwner").into(),
        url: said(node, "/url").into(),
        private: flag(node, "/isPrivate"),
        archived: flag(node, "/isArchived"),
        fork: flag(node, "/isFork"),
        branch: said(node, "/defaultBranchRef/name").into(),
        commit: said(node, "/defaultBranchRef/target/oid").into(),
        committed_at: moment(said(node, "/defaultBranchRef/target/committedDate")),
        title: said(node, "/defaultBranchRef/target/messageHeadline").into(),
        ci: ci.into(),
        requests: count(node, "/pullRequests/totalCount"),
        active_at: moment(said(node, "/pushedAt")),
    }
}

fn gitlab_repo(node: &Value) -> Repo {
    let commit = "/repository/tree/lastCommit";
    let ci = match said(node, &format!("{commit}/pipelines/nodes/0/status")) {
        "SUCCESS" => "passed",
        "FAILED" => "failed",
        "" | "CANCELED" | "CANCELING" | "SKIPPED" => "",
        _ => "running",
    };
    Repo {
        name: said(node, "/path").into(),
        path: said(node, "/fullPath").into(),
        url: said(node, "/webUrl").into(),
        private: said(node, "/visibility") != "public",
        archived: flag(node, "/archived"),
        // Whether it is a fork is costly to ask of GitLab, and is not asked.
        fork: false,
        branch: if said(node, &format!("{commit}/sha")).is_empty() { "" } else { said(node, "/repository/rootRef") }
            .into(),
        commit: said(node, &format!("{commit}/sha")).into(),
        committed_at: moment(said(node, &format!("{commit}/committedDate"))),
        title: said(node, &format!("{commit}/title")).into(),
        ci: ci.into(),
        requests: count(node, "/mergeRequests/count"),
        active_at: moment(said(node, "/lastActivityAt")),
    }
}

pub(crate) fn failure(status: u16, message: String) -> Failure {
    Failure { status, message, unreachable: status == 0, code_required: false, wrong_code: false }
}

/// Reads an account's answer to `repos_request`.
fn read_page(account: &RepoAccount, response: &Response) -> client::Result<RepoPage> {
    let who = if account.name.is_empty() { provider_name(&account.provider) } else { &account.name };
    let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    // Both say what is wrong in `message`, or in a list of `errors`.
    let reason = [said(&body, "/message"), said(&body, "/errors/0/message"), said(&body, "/error")]
        .into_iter()
        .find(|reason| !reason.is_empty())
        .map(|reason| format!(" It says: {}", reason.trim_end_matches('.')))
        .unwrap_or_default();
    let message = match response.status {
        0 => return Err(failure(0, format!("{who} cannot be reached."))),
        401 => format!("{who} did not accept the token; it may have expired.{reason}."),
        403 | 429 => {
            format!("{who} refused: the token may not allow this, or too much was asked in a short time.{reason}.")
        }
        status if !(200..300).contains(&status) => format!("{who} answered with an error ({status}).{reason}."),
        _ => String::new(),
    };
    if !message.is_empty() {
        return Err(failure(response.status, message.replace("..", ".")));
    }
    let (list, login) = if account.provider == GITLAB {
        ("/data/projects", "/data/currentUser/username")
    } else {
        ("/data/viewer/repositories", "/data/viewer/login")
    };
    // A part that could not be read (the checks, with some tokens) comes
    // back empty beside an error; the rest is still good.
    let Some(nodes) = body.pointer(&format!("{list}/nodes")).and_then(Value::as_array) else {
        let reason = if reason.is_empty() { " The answer is not one a git provider gives.".into() } else { reason };
        return Err(failure(
            response.status,
            format!("{who} did not list the repositories.{reason}.").replace("..", "."),
        ));
    };
    let read = if account.provider == GITLAB { gitlab_repo } else { github_repo };
    let more = flag(&body, &format!("{list}/pageInfo/hasNextPage"));
    let cursor = said(&body, &format!("{list}/pageInfo/endCursor"));
    Ok(RepoPage {
        login: said(&body, login).into(),
        repos: nodes.iter().filter(|node| !node.is_null()).map(read).filter(|repo| !repo.name.is_empty()).collect(),
        next: (more && !cursor.is_empty()).then(|| cursor.to_string()),
    })
}

/// "a", "a and b", "a, b and c".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// Every repository of the accounts by its name, with how its copies
/// compare. `names` says what each account is called.
fn overview(loaded: &[Loaded], names: &BTreeMap<String, String>) -> Vec<Row> {
    let name_of = |id: &String| names.get(id).cloned().unwrap_or_else(|| "an account".into());
    let mut found: BTreeMap<String, Vec<Copy>> = BTreeMap::new();
    for account in loaded {
        for repo in &account.repos {
            let copy = Copy { account: account.account.clone(), state: "", repo: repo.clone() };
            found.entry(repo.name.to_lowercase()).or_default().push(copy);
        }
    }
    let mut rows: Vec<Row> = found
        .into_values()
        .map(|mut copies| {
            let missing: Vec<String> = loaded
                .iter()
                .filter(|account| !account.partial)
                .map(|account| &account.account)
                .filter(|id| !copies.iter().any(|copy| &copy.account == *id))
                .cloned()
                .collect();
            let alike = copies.iter().all(|copy| copy.repo.commit == copies[0].repo.commit);
            let mut behind: Vec<String> = Vec::new();
            if copies.len() > 1 && alike {
                copies.iter_mut().for_each(|copy| copy.state = "same");
            } else if !alike {
                // The copy with the latest commit is taken to be the one the
                // others are after; two different commits of the same moment
                // cannot be told apart.
                let when = |copy: &Copy| copy.repo.committed_at.filter(|_| !copy.repo.commit.is_empty());
                let latest = copies.iter().map(when).max().flatten();
                let mut newest: Vec<&str> =
                    copies.iter().filter(|copy| when(copy) == latest).map(|copy| copy.repo.commit.as_str()).collect();
                newest.sort_unstable();
                newest.dedup();
                let newest = if newest.len() == 1 { newest[0].to_string() } else { String::new() };
                for copy in &mut copies {
                    copy.state = match () {
                        () if copy.repo.commit.is_empty() => "empty",
                        () if copy.repo.commit == newest => "newest",
                        () if newest.is_empty() => "differs",
                        () => "behind",
                    };
                    if matches!(copy.state, "empty" | "behind") && !behind.contains(&name_of(&copy.account)) {
                        behind.push(name_of(&copy.account));
                    }
                }
            }
            let absent: Vec<String> = missing.iter().map(name_of).collect();
            let mut parts: Vec<String> = Vec::new();
            if !alike && behind.is_empty() {
                parts.push("The copies differ".into());
            } else if !alike {
                parts.push(format!("{} {} behind", listed(&behind), if behind.len() == 1 { "is" } else { "are" }));
            }
            if !absent.is_empty() {
                let not = if parts.is_empty() { "Not on" } else { "not on" };
                parts.push(format!("{not} {}", listed(&absent)));
            }
            if parts.is_empty() && copies.len() > 1 {
                parts.push(if loaded.len() == 2 { "Same on both" } else { "Same everywhere" }.into());
            }
            Row {
                name: copies[0].repo.name.clone(),
                state: match () {
                    () if !alike => "behind",
                    () if !missing.is_empty() => "missing",
                    () if copies.len() > 1 => "same",
                    () => "only",
                },
                behind: !alike,
                missing,
                text: parts.join("; "),
                copies,
            }
        })
        .collect();
    rows.sort_by_key(|row| row.name.to_lowercase());
    rows
}

impl Replica {
    pub(crate) fn repo_account_item(&self, id: &str) -> Result<ItemView> {
        self.get(id).filter(|item| item.content.kind == ACCOUNT).ok_or(Error::NotFound(id.into()))
    }

    /// The accounts whose repositories are shown, by name.
    pub fn repo_accounts(&self) -> Vec<RepoAccount> {
        let mut accounts: Vec<RepoAccount> =
            self.list().iter().filter(|item| item.content.kind == ACCOUNT).map(RepoAccount::of).collect();
        accounts.sort_by(|a, b| (a.name.to_lowercase(), &a.id).cmp(&(b.name.to_lowercase(), &b.id)));
        accounts
    }

    /// Writes an account, a new one without `id`. Says which account it is.
    pub fn save_repo_account(&mut self, id: Option<&str>, typed: &Typed, now: i64) -> Result<String> {
        let provider = match typed.provider.as_str() {
            GITHUB => GITHUB,
            GITLAB => GITLAB,
            _ => return Err(Error::Refused("an account is with GitHub or with GitLab".into())),
        };
        let host = host(&typed.host, provider)?;
        let mut name = typed.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            name = provider_name(provider).into();
        }
        let taken = |account: &RepoAccount| {
            Some(account.id.as_str()) != id
                && account.conflict_of.is_none()
                && account.name.to_lowercase() == name.to_lowercase()
        };
        if self.repo_accounts().iter().any(taken) {
            return Err(Error::Refused(format!(
                "there is an account called “{name}” already; give this one a name of its own"
            )));
        }
        let mut fields = match id {
            Some(id) => self.repo_account_item(id)?.content.fields,
            None => Default::default(),
        };
        let token = typed.token.trim();
        if token.is_empty() && !fields.get("token").and_then(Value::as_str).is_some_and(|token| !token.is_empty()) {
            return Err(Error::Refused("an account needs a token to read its repositories with".into()));
        }
        if !token.is_empty() {
            fields.insert("token".into(), token.into());
        }
        fields.insert("provider".into(), provider.into());
        fields.insert("host".into(), host.into());
        fields.insert("name".into(), name.into());
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(ACCOUNT, fields, now),
        }
    }

    /// Removes an account, and its token with it.
    pub fn delete_repo_account(&mut self, id: &str, now: i64) -> Result<()> {
        self.repo_account_item(id)?;
        self.delete(id, now)
    }

    /// The question that lists an account's repositories, to send to the
    /// provider: the first ones, or those after `after`, which is what
    /// [`Replica::repos_page`] gave as `next`.
    pub fn repos_request(&self, id: &str, after: Option<&str>) -> Result<Request> {
        let item = self.repo_account_item(id)?;
        let account = RepoAccount::of(&item);
        let query = if account.provider == GITLAB { GITLAB_QUERY } else { GITHUB_QUERY };
        let first = if account.provider == GITLAB { GITLAB_PAGE } else { GITHUB_PAGE };
        let body = json!({ "query": query, "variables": { "first": first, "after": after } });
        Ok(Request {
            method: "POST",
            url: account.endpoint()?,
            token: Some(text(&item, "token")),
            body: Some(body.to_string()),
        })
    }

    /// Reads the provider's answer to [`Replica::repos_request`].
    pub fn repos_page(&self, id: &str, response: &Response) -> client::Result<RepoPage> {
        read_page(&RepoAccount::of(&self.repo_account_item(id)?), response)
    }

    /// Seals what the providers last said, for the app to keep on the
    /// device: the names of private repositories are in it, so it is
    /// encrypted with the account's key like everything else.
    pub fn seal_repo_cache(&self, cached: &[Cached]) -> Result<String> {
        let plain = serde_json::to_vec(cached).map_err(|error| Error::Invalid(error.to_string()))?;
        crate::crypto::seal_text(self.key(), CACHE, &plain)
    }

    /// What [`Replica::seal_repo_cache`] sealed, without what belongs to
    /// an account that is gone. Nothing when it cannot be read, as after
    /// signing in to another account: it is only a cache.
    pub fn open_repo_cache(&self, sealed: &str) -> Vec<Cached> {
        let cached: Vec<Cached> = crate::crypto::open_text(self.key(), CACHE, sealed)
            .ok()
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .unwrap_or_default();
        let accounts = self.repo_accounts();
        cached.into_iter().filter(|cached| accounts.iter().any(|account| account.id == cached.account)).collect()
    }

    /// Every repository of the accounts that were read, by name, with how
    /// its copies compare. An account that could not be read is left out of
    /// `loaded`, and then nothing is said to be missing from it.
    pub fn repo_overview(&self, loaded: &[Loaded]) -> Vec<Row> {
        let names = self.repo_accounts().into_iter().map(|account| (account.id, account.name)).collect();
        overview(loaded, &names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;

    fn replica() -> Replica {
        Replica::new(crypto::generate_key().unwrap())
    }

    fn typed(provider: &str, host: &str, name: &str, token: &str) -> Typed {
        Typed { provider: provider.into(), host: host.into(), name: name.into(), token: token.into() }
    }

    fn answer(body: Value) -> Response {
        Response { status: 200, body: body.to_string() }
    }

    fn repo(name: &str, commit: &str, at: i64) -> Repo {
        Repo { name: name.into(), commit: commit.into(), committed_at: (at > 0).then_some(at), ..Default::default() }
    }

    #[test]
    fn an_account_is_kept_without_handing_out_its_token() {
        let mut replica = replica();
        let id = replica.save_repo_account(None, &typed("github", "", "", " ghp_one "), 1).unwrap();
        let accounts = replica.repo_accounts();
        assert_eq!(accounts.len(), 1);
        assert_eq!(
            (accounts[0].name.as_str(), accounts[0].host.as_str(), accounts[0].provider.as_str()),
            ("GitHub", "https://github.com", "github")
        );
        assert!(!serde_json::to_string(&accounts).unwrap().contains("ghp_one"));
        let file: serde_json::Value = serde_json::from_str(&replica.export_repo_accounts_json()).unwrap();
        assert_eq!(file["accounts"][0]["token"], "ghp_one");
        assert_eq!(file["accounts"][0]["host"], "https://github.com");
        assert!(!replica.export_vault_json().contains("ghp_one"));
        let request = replica.repos_request(&id, None).unwrap();
        assert_eq!(request.url, "https://api.github.com/graphql");
        assert_eq!(request.token.as_deref(), Some("ghp_one"));

        // No token typed keeps the one it has; a new one replaces it.
        replica.save_repo_account(Some(&id), &typed("github", "", "Main", ""), 2).unwrap();
        assert_eq!(replica.repos_request(&id, None).unwrap().token.as_deref(), Some("ghp_one"));
        replica.save_repo_account(Some(&id), &typed("github", "", "Main", "ghp_two"), 3).unwrap();
        assert_eq!(replica.repos_request(&id, Some("abc")).unwrap().token.as_deref(), Some("ghp_two"));
        assert!(replica.repos_request(&id, Some("abc")).unwrap().body.unwrap().contains(r#""after":"abc""#));

        replica.delete_repo_account(&id, 4).unwrap();
        assert!(replica.repo_accounts().is_empty());
    }

    #[test]
    fn what_is_typed_for_an_account_is_checked() {
        let mut replica = replica();
        assert!(replica.save_repo_account(None, &typed("bitbucket", "", "", "t"), 1).is_err());
        assert!(replica.save_repo_account(None, &typed("gitlab", "", "", ""), 1).is_err());
        assert!(replica.save_repo_account(None, &typed("gitlab", "not an address", "", "t"), 1).is_err());
        assert!(replica.save_repo_account(None, &typed("gitlab", "ftp://git.example.org", "", "t"), 1).is_err());
        assert!(replica.save_repo_account(None, &typed("gitlab", "http://git.example.org", "", "t"), 1).is_err());
        assert!(replica.save_repo_account(None, &typed("gitlab", "http://192.168.1.5", "", "t"), 1).is_err());
        assert!(checked_host("http://git.example.org").is_err());
        assert_eq!(checked_host("https://git.example.org").unwrap(), "https://git.example.org");

        let own =
            replica.save_repo_account(None, &typed("gitlab", "https://Git.Example.org/ada/", "", "t"), 1).unwrap();
        assert_eq!(replica.repos_request(&own, None).unwrap().url, "https://git.example.org/api/graphql");
        // Two accounts are told apart by their names.
        assert!(replica.save_repo_account(None, &typed("gitlab", "", "", "t"), 1).is_err());
        let second = replica.save_repo_account(None, &typed("gitlab", "", "Backup", "t"), 1).unwrap();
        assert_eq!(replica.repos_request(&second, None).unwrap().url, "https://gitlab.com/api/graphql");
        #[cfg(debug_assertions)]
        {
            let work =
                replica.save_repo_account(None, &typed("github", "http://127.0.0.1:8080", "Work", "t"), 1).unwrap();
            assert_eq!(replica.repos_request(&work, None).unwrap().url, "http://127.0.0.1:8080/api/graphql");
        }
        #[cfg(not(debug_assertions))]
        {
            assert!(checked_host("http://127.0.0.1:8080").is_err());
            assert!(
                replica.save_repo_account(None, &typed("github", "http://127.0.0.1:8080", "Local", "t"), 1).is_err()
            );
        }
        let secure = replica
            .save_repo_account(None, &typed("github", "https://127.0.0.1:8443", "Secure", "t"), 1)
            .unwrap();
        assert_eq!(replica.repos_request(&secure, None).unwrap().url, "https://127.0.0.1:8443/api/graphql");
        let site = replica.save_repo_account(None, &typed("github", "api.github.com", "Site", "t"), 1).unwrap();
        assert_eq!(replica.repos_request(&site, None).unwrap().url, "https://api.github.com/graphql");
        let names: Vec<String> = replica.repo_accounts().into_iter().map(|account| account.name).collect();
        #[cfg(debug_assertions)]
        assert_eq!(names, ["Backup", "GitLab", "Secure", "Site", "Work"]);
        #[cfg(not(debug_assertions))]
        assert_eq!(names, ["Backup", "GitLab", "Secure", "Site"]);
    }

    #[test]
    fn moments_are_read_with_their_zone() {
        assert_eq!(moment("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(moment("2026-12-07T16:58:32Z"), moment("2026-12-07T17:58:32+01:00"));
        assert_eq!(moment("2026-12-07T16:58:32.250Z"), moment("2026-12-07T11:28:32-05:30"));
        assert_eq!(moment("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
        assert_eq!(moment(""), None);
        assert_eq!(moment("yesterday at about noon"), None);
    }

    #[test]
    fn the_answer_of_github_is_read() {
        let mut replica = replica();
        let id = replica.save_repo_account(None, &typed("github", "", "", "t"), 1).unwrap();
        let page = replica
            .repos_page(
                &id,
                &answer(json!({ "data": { "viewer": { "login": "ada", "repositories": {
                    "pageInfo": { "hasNextPage": true, "endCursor": "Y3Vyc29y" },
                    "nodes": [
                        { "name": "engine", "nameWithOwner": "ada/engine", "url": "https://github.com/ada/engine",
                          "isPrivate": true, "isFork": false, "isArchived": false, "pushedAt": "2026-12-07T16:58:40Z",
                          "defaultBranchRef": { "name": "main", "target": { "oid": "abc123", "committedDate": "2026-12-07T16:58:32Z",
                              "messageHeadline": "Carry the one", "statusCheckRollup": { "state": "FAILURE" } } },
                          "pullRequests": { "totalCount": 3 } },
                        { "name": "empty", "nameWithOwner": "ada/empty", "url": "https://github.com/ada/empty",
                          "isPrivate": false, "isFork": true, "isArchived": true, "pushedAt": null,
                          "defaultBranchRef": null, "pullRequests": { "totalCount": 0 } },
                    ] } } },
                    // Some tokens may not read the checks: the rest is still taken.
                    "errors": [{ "message": "Resource not accessible by personal access token" }] })),
            )
            .unwrap();
        assert_eq!((page.login.as_str(), page.next.as_deref()), ("ada", Some("Y3Vyc29y")));
        let engine = &page.repos[0];
        assert_eq!(
            (engine.name.as_str(), engine.path.as_str(), engine.branch.as_str()),
            ("engine", "ada/engine", "main")
        );
        assert_eq!(
            (engine.commit.as_str(), engine.title.as_str(), engine.ci.as_str()),
            ("abc123", "Carry the one", "failed")
        );
        assert_eq!((engine.private, engine.requests), (true, 3));
        assert_eq!(engine.committed_at, moment("2026-12-07T16:58:32Z"));
        let empty = &page.repos[1];
        assert_eq!((empty.branch.as_str(), empty.commit.as_str(), empty.ci.as_str()), ("", "", ""));
        assert!(empty.fork && empty.archived && empty.committed_at.is_none());
    }

    #[test]
    fn the_answer_of_gitlab_is_read() {
        let mut replica = replica();
        let id = replica.save_repo_account(None, &typed("gitlab", "", "", "t"), 1).unwrap();
        let page = replica
            .repos_page(
                &id,
                &answer(json!({ "data": { "currentUser": { "username": "ada" }, "projects": {
                    "pageInfo": { "hasNextPage": false, "endCursor": "eyJpZCI6IjEifQ" },
                    "nodes": [
                        { "path": "engine", "fullPath": "backup/engine", "webUrl": "https://gitlab.com/backup/engine",
                          "visibility": "private", "archived": false, "lastActivityAt": "2026-12-07T16:58:33Z",
                          "mergeRequests": { "count": 1 },
                          "repository": { "rootRef": "main", "tree": { "lastCommit": { "sha": "abc123",
                              "committedDate": "2026-12-07T17:58:32+01:00", "title": "Carry the one",
                              "pipelines": { "nodes": [{ "status": "RUNNING" }] } } } } },
                        { "path": "bare", "fullPath": "backup/bare", "webUrl": "https://gitlab.com/backup/bare",
                          "visibility": "public", "archived": false, "lastActivityAt": "2026-12-01T00:00:00Z",
                          "mergeRequests": { "count": 0 }, "repository": { "rootRef": null, "tree": null } },
                    ] } } })),
            )
            .unwrap();
        assert_eq!((page.login.as_str(), page.next), ("ada", None));
        let engine = &page.repos[0];
        assert_eq!(
            (engine.name.as_str(), engine.path.as_str(), engine.branch.as_str()),
            ("engine", "backup/engine", "main")
        );
        assert_eq!((engine.commit.as_str(), engine.ci.as_str(), engine.requests), ("abc123", "running", 1));
        assert_eq!(engine.committed_at, moment("2026-12-07T16:58:32Z"));
        assert!(engine.private && !engine.fork);
        assert_eq!((page.repos[1].commit.as_str(), page.repos[1].private), ("", false));
    }

    #[test]
    fn what_went_wrong_is_said_in_words() {
        let mut replica = replica();
        let id = replica.save_repo_account(None, &typed("github", "", "Main", "t"), 1).unwrap();
        let refused = replica
            .repos_page(&id, &Response { status: 401, body: r#"{"message":"Bad credentials"}"#.into() })
            .unwrap_err();
        assert_eq!(refused.message, "Main did not accept the token; it may have expired. It says: Bad credentials.");
        let away = replica.repos_page(&id, &Response { status: 0, body: String::new() }).unwrap_err();
        assert!(away.unreachable);
        assert_eq!(away.message, "Main cannot be reached.");
        let other = replica.repos_page(&id, &Response { status: 200, body: "<html>".into() }).unwrap_err();
        assert_eq!(other.message, "Main did not list the repositories. The answer is not one a git provider gives.");
        let wrong = replica
            .repos_page(&id, &answer(json!({ "data": null, "errors": [{ "message": "Field 'x' doesn't exist" }] })))
            .unwrap_err();
        assert_eq!(wrong.message, "Main did not list the repositories. It says: Field 'x' doesn't exist.");
    }

    #[test]
    fn copies_are_matched_by_name_and_compared() {
        let mut replica = replica();
        let hub = replica.save_repo_account(None, &typed("github", "", "", "t"), 1).unwrap();
        let lab = replica.save_repo_account(None, &typed("gitlab", "", "", "t"), 1).unwrap();
        let loaded = [
            Loaded {
                account: hub.clone(),
                repos: vec![
                    repo("engine", "new", 20),
                    repo("Notes", "same", 5),
                    repo("solo", "x", 1),
                    repo("fresh", "x", 1),
                ],
                partial: false,
            },
            Loaded {
                account: lab.clone(),
                repos: vec![
                    repo("engine", "old", 10),
                    repo("notes", "same", 5),
                    repo("fresh", "", 0),
                    repo("only-lab", "y", 1),
                ],
                partial: false,
            },
        ];
        let rows = replica.repo_overview(&loaded);
        let row = |name: &str| rows.iter().find(|row| row.name == name).unwrap();
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["engine", "fresh", "Notes", "only-lab", "solo"]);

        let engine = row("engine");
        assert_eq!((engine.state, engine.behind, engine.text.as_str()), ("behind", true, "GitLab is behind"));
        assert_eq!((engine.copies[0].state, engine.copies[1].state), ("newest", "behind"));
        let notes = row("Notes");
        assert_eq!((notes.state, notes.text.as_str(), notes.copies.len()), ("same", "Same on both", 2));
        assert_eq!(notes.copies[1].state, "same");
        let solo = row("solo");
        assert_eq!((solo.state, solo.text.as_str()), ("missing", "Not on GitLab"));
        assert_eq!((solo.missing.clone(), solo.copies[0].state), (vec![lab.clone()], ""));
        assert_eq!(row("only-lab").text, "Not on GitHub");
        let fresh = row("fresh");
        assert_eq!((fresh.state, fresh.text.as_str(), fresh.copies[1].state), ("behind", "GitLab is behind", "empty"));

        // Two different commits of the same moment cannot be told apart.
        let tied = [
            Loaded { account: hub.clone(), repos: vec![repo("engine", "a", 10)], partial: false },
            Loaded { account: lab.clone(), repos: vec![repo("engine", "b", 10)], partial: false },
        ];
        let rows = replica.repo_overview(&tied);
        assert_eq!(
            (rows[0].state, rows[0].text.as_str(), rows[0].copies[0].state),
            ("behind", "The copies differ", "differs")
        );

        // With one account there is nothing to compare.
        let rows = replica.repo_overview(&loaded[..1]);
        assert!(rows.iter().all(|row| row.state == "only" && row.text.is_empty() && row.missing.is_empty()));

        // A third account: behind in one, absent from another.
        let third = replica.save_repo_account(None, &typed("gitlab", "git.example.org", "Home", "t"), 1).unwrap();
        let three = [
            loaded[0].clone(),
            loaded[1].clone(),
            Loaded { account: third, repos: vec![repo("notes", "same", 5)], partial: false },
        ];
        let rows = replica.repo_overview(&three);
        let row = |name: &str| rows.iter().find(|row| row.name == name).unwrap();
        assert_eq!(row("engine").text, "GitLab is behind; not on Home");
        assert_eq!(row("Notes").text, "Same everywhere");
        assert_eq!(row("solo").text, "Not on GitLab and Home");
    }

    #[test]
    fn an_account_still_being_read_is_not_missing_anything() {
        let mut replica = replica();
        let hub = replica.save_repo_account(None, &typed("github", "", "", "t"), 1).unwrap();
        let lab = replica.save_repo_account(None, &typed("gitlab", "", "", "t"), 1).unwrap();
        let loaded = [
            Loaded { account: hub, repos: vec![repo("engine", "a", 1), repo("notes", "b", 1)], partial: false },
            Loaded { account: lab.clone(), repos: vec![repo("engine", "a", 1)], partial: true },
        ];
        let rows = replica.repo_overview(&loaded);
        assert_eq!((rows[0].state, rows[0].text.as_str()), ("same", "Same on both"));
        assert_eq!((rows[1].state, rows[1].text.as_str(), rows[1].missing.len()), ("only", "", 0));
        // Once all of it is read, what is not there is missing.
        let done = [loaded[0].clone(), Loaded { partial: false, ..loaded[1].clone() }];
        let rows = replica.repo_overview(&done);
        assert_eq!(
            (rows[1].state, rows[1].text.as_str(), rows[1].missing.clone()),
            ("missing", "Not on GitLab", vec![lab])
        );
    }

    #[test]
    fn the_cache_is_sealed_and_only_this_account_opens_it() {
        let mut replica = replica();
        let hub = replica.save_repo_account(None, &typed("github", "", "", "t"), 1).unwrap();
        let gone = replica.save_repo_account(None, &typed("gitlab", "", "", "t"), 1).unwrap();
        let cached = |account: &str| Cached {
            account: account.into(),
            login: "ada".into(),
            at: 5,
            cut: false,
            repos: vec![repo("secret-engine", "a", 1)],
        };
        let sealed = replica.seal_repo_cache(&[cached(&hub), cached(&gone)]).unwrap();
        assert!(!sealed.contains("secret-engine"));
        assert_eq!(replica.open_repo_cache(&sealed).len(), 2);
        // What an account that is gone had is not brought back.
        replica.delete_repo_account(&gone, 2).unwrap();
        assert_eq!(replica.open_repo_cache(&sealed), [cached(&hub)]);
        // Another key, or anything else, opens nothing.
        assert!(super::tests::replica().open_repo_cache(&sealed).is_empty());
        assert!(replica.open_repo_cache("not a cache").is_empty());
    }

    #[test]
    fn the_notes_say_nothing_of_an_account() {
        assert!(is_theirs("repo-account"));
        assert!(!is_theirs("note"));
    }
}
