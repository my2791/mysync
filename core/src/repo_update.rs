//! Bringing one copy of a repository up to date with another: the default
//! branch and the tags, from the account that has them to the one that is
//! behind.
//!
//! This speaks git's own protocol over HTTPS, the one `git fetch` and
//! `git push` speak, and like the rest of the core it does none of the
//! talking: it writes each request and reads each answer, and the app
//! carries them. The copy that is ahead is asked for exactly the commits the
//! other one lacks, as one pack, and that pack is handed to the other as it
//! is. The device never holds the repository, only what is missing, and the
//! core never sees the pack: the app keeps it in a file, and is told where
//! in the answer it starts and what to send in front of it.
//!
//! Nothing is ever overwritten. A branch is only moved forward, which the
//! provider that is ahead is asked to confirm first; a tag is only added.
//!
//! The steps, in order: [`Replica::repo_refs_request`] for both copies,
//! [`Replica::repo_update_plan`], when the plan asks for it
//! [`Replica::repo_ancestry_request`] and [`Replica::repo_ancestry`], then
//! [`Replica::repo_fetch_request`] with [`Replica::repo_pack_start`], and
//! [`Replica::repo_push_request`] with [`Replica::repo_push_result`].
//!
//! A browser may not talk to GitHub or GitLab this way, so the web app
//! shows [`Replica::repo_update_command`] instead: the same thing as a line
//! for a terminal, with no token in it.

use crate::client::{self, Failure, Request, Response};
use crate::repos::{checked_host, failure, own_site, provider_name, text, RepoAccount, GITHUB, GITLAB};
use crate::{Error, Replica, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const AGENT: &str = concat!("agent=mysync/", env!("CARGO_PKG_VERSION"));
const HEADS: &str = "refs/heads/";
const TAGS: &str = "refs/tags/";
/// How many of the commits the copy behind has are named to the one ahead,
/// so that it leaves out what is there already. The branch is always among
/// them; the rest only makes the pack smaller.
const HAVES: usize = 256;

/// A request in git's protocol. Unlike a [`Request`] its body is not text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRequest {
    pub method: &'static str,
    pub url: String,
    /// The whole `Authorization` header.
    pub authorization: String,
    pub content_type: Option<&'static str>,
    pub accept: &'static str,
    /// What to send. Of [`Replica::repo_push_request`] it is only the
    /// beginning: the pack follows it.
    pub body: Option<Vec<u8>>,
}

/// One copy of a repository: the account it is in and its path there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Place {
    /// The account's id.
    pub account: String,
    /// With its owner: `ada/engine`.
    pub path: String,
}

/// What bringing a copy up to date would do, worked out from what both
/// copies say they have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Plan {
    /// There is nothing to do: the copy has it all.
    pub nothing: bool,
    /// What it would do, or why there is nothing to do, in a sentence.
    pub text: String,
    /// What is left alone, in a sentence; empty when nothing is.
    pub note: String,
    /// The branch.
    pub branch: String,
    /// The commit the branch is at in the copy behind; empty when it is not
    /// there.
    pub old: String,
    /// The commit it is brought to; empty when the branch stays as it is.
    pub new: String,
    /// Whether `old` is an ancestor of `new` has to be asked before anything
    /// is sent: [`Replica::repo_ancestry_request`].
    pub check: bool,
    /// The tags to add, each `[name, commit or tag object]`.
    pub tags: Vec<(String, String)>,
    /// What the copy behind has, to name to the one ahead.
    pub haves: Vec<String>,
    /// Both sides read packs whose deltas point backwards, which are smaller.
    pub ofs_delta: bool,
}

/// What a provider says it has: its refs, and what it can do.
#[derive(Debug, Default, PartialEq, Eq)]
struct Advert {
    /// `(name, object)`, as listed.
    refs: Vec<(String, String)>,
    caps: Vec<String>,
}

impl Advert {
    fn at(&self, name: &str) -> Option<&str> {
        self.refs.iter().find(|(known, _)| known == name).map(|(_, id)| id.as_str())
    }
}

/// One line of git's protocol, with its length in front.
fn pkt(out: &mut Vec<u8>, line: &str) {
    out.extend_from_slice(format!("{:04x}", line.len() + 4).as_bytes());
    out.extend_from_slice(line.as_bytes());
}

/// The next line of `data` and what follows it; `None` for the line when it
/// is a flush (`0000`). Nothing when `data` does not begin with a line.
fn next_pkt(data: &[u8]) -> Option<(Option<&[u8]>, &[u8])> {
    let length = usize::from_str_radix(std::str::from_utf8(data.get(..4)?).ok()?, 16).ok()?;
    match length {
        0 => Some((None, &data[4..])),
        // 1 and 2 separate parts in the newer protocol, which is not asked for.
        1..=3 => None,
        _ => Some((Some(data.get(4..length)?), &data[length..])),
    }
}

fn is_id(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Reads the answer to [`Replica::repo_refs_request`].
fn advert(body: &[u8]) -> Option<Advert> {
    let (first, mut rest) = next_pkt(body)?;
    if !first?.starts_with(b"# service=git-") {
        return None;
    }
    let mut found = Advert::default();
    let mut flushes = 0;
    while let Some((line, after)) = next_pkt(rest) {
        rest = after;
        let Some(line) = line else {
            // One flush ends the announcement of the service, the next the list.
            flushes += 1;
            if flushes == 2 {
                break;
            }
            continue;
        };
        let line = std::str::from_utf8(line).ok()?.trim_end_matches('\n');
        let (line, caps) = line.split_once('\0').unwrap_or((line, ""));
        if !caps.is_empty() {
            found.caps = caps.split(' ').filter(|cap| !cap.is_empty()).map(String::from).collect();
        }
        let Some((id, name)) = line.split_once(' ') else { continue };
        // An empty repository lists nothing but what it can do; `^{}` is
        // what an annotated tag points to, which is not a ref of its own.
        if !is_id(id) || name.ends_with("^{}") {
            continue;
        }
        found.refs.push((name.to_string(), id.to_lowercase()));
    }
    (flushes >= 1).then_some(found)
}

fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}

fn tags(count: usize) -> String {
    format!("{count} {}", if count == 1 { "tag" } else { "tags" })
}

/// A path as a provider gives it, `ada/engine` or `group/sub/engine`, and
/// nothing that could lead a request elsewhere.
fn checked_path(path: &str) -> Result<&str> {
    let plain = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte))
    };
    if path.contains('/') && path.split('/').all(plain) {
        Ok(path)
    } else {
        Err(Error::Refused(format!("“{path}” is not the path of a repository")))
    }
}

fn checked_branch(branch: &str) -> Result<&str> {
    let plain = !branch.is_empty()
        && !branch.starts_with('-')
        && !branch.bytes().any(|byte| byte.is_ascii_control() || b" ~^:?*[\\".contains(&byte));
    if plain {
        Ok(branch)
    } else {
        Err(Error::Refused("the repository has no branch to bring up to date".into()))
    }
}

/// For a shell: in single quotes, where nothing means anything.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// A copy as the requests need it: where it is and how to sign in there.
struct Copy {
    account: RepoAccount,
    token: String,
    path: String,
}

impl Copy {
    /// What the user calls the account.
    fn who(&self) -> &str {
        if self.account.name.is_empty() {
            provider_name(&self.account.provider)
        } else {
            &self.account.name
        }
    }

    /// Where git talks to it.
    fn url(&self) -> String {
        format!("{}/{}.git", self.account.host, self.path)
    }

    /// Git over HTTPS takes a token as a password; the name beside it is
    /// the one each provider documents.
    fn authorization(&self) -> String {
        let user = if self.account.provider == GITLAB { "oauth2" } else { "x-access-token" };
        format!("Basic {}", STANDARD.encode(format!("{user}:{}", self.token)))
    }

    /// Where its questions other than git's are sent.
    fn api(&self) -> String {
        match self.account.provider.as_str() {
            GITLAB => format!("{}/api/v4", self.account.host),
            _ if self.account.host == own_site(GITHUB) => "https://api.github.com".into(),
            _ => format!("{}/api/v3", self.account.host),
        }
    }

    /// Why an answer in git's protocol is no good, in words; `writing` when
    /// it was asked to take something.
    fn refusal(&self, status: u16, writing: bool) -> Option<Failure> {
        let who = self.who();
        let message = match status {
            200 => return None,
            0 => format!("{who} cannot be reached."),
            401 => format!("{who} did not accept the token; it may have expired."),
            403 if writing => format!(
                "The token of {who} may only read. To bring this copy up to date it needs one that may also \
                 write: change it in the account."
            ),
            403 => format!("The token of {who} may not read the contents of {}.", self.path),
            404 => format!("{who} has no repository {}, or its token may not see it.", self.path),
            status => format!("{who} answered with an error ({status})."),
        };
        Some(failure(status, message))
    }
}

/// What a provider said in place of what was asked, when it said it in
/// git's protocol: `ERR no such repository`.
fn complaint(body: &[u8]) -> Option<String> {
    let (line, _) = next_pkt(body)?;
    let line = std::str::from_utf8(line?).ok()?;
    Some(line.strip_prefix("ERR ")?.trim().trim_end_matches('.').to_string())
}

impl Replica {
    fn repo_copy(&self, place: &Place) -> Result<Copy> {
        let item = self.repo_account_item(&place.account)?;
        let account = RepoAccount::of(&item);
        checked_host(&account.host)?;
        Ok(Copy {
            account,
            token: text(&item, "token"),
            path: checked_path(&place.path)?.to_string(),
        })
    }

    /// The question of what a copy has: its branches and tags. `writing`
    /// for the copy that is to be brought up to date, which is asked as one
    /// who means to push, so that a token that may only read is found out
    /// before anything is fetched.
    pub fn repo_refs_request(&self, place: &Place, writing: bool) -> Result<GitRequest> {
        let copy = self.repo_copy(place)?;
        let service = if writing { "git-receive-pack" } else { "git-upload-pack" };
        Ok(GitRequest {
            method: "GET",
            url: format!("{}/info/refs?service={service}", copy.url()),
            authorization: copy.authorization(),
            content_type: None,
            accept: "*/*",
            body: None,
        })
    }

    /// Works out what bringing `to` up to date with `from` would do, from
    /// their answers to [`Replica::repo_refs_request`]. `branch` is the
    /// default branch of `from`, and `to_branch` that of `to`, empty when it
    /// has nothing in it.
    #[allow(clippy::too_many_arguments)]
    pub fn repo_update_plan(
        &self,
        from: &Place,
        to: &Place,
        branch: &str,
        to_branch: &str,
        from_refs: (u16, &[u8]),
        to_refs: (u16, &[u8]),
    ) -> client::Result<Plan> {
        let (source, target) = (self.repo_copy(from)?, self.repo_copy(to)?);
        if source.account.id == target.account.id && source.path == target.path {
            return Err(Error::Refused("a copy cannot be brought up to date with itself".into()).into());
        }
        let branch = checked_branch(branch)?;
        let read = |copy: &Copy, (status, body): (u16, &[u8]), writing: bool| {
            if let Some(refusal) = copy.refusal(status, writing) {
                return Err(refusal);
            }
            advert(body).ok_or_else(|| {
                let said = complaint(body).map(|said| format!(" It says: {said}.")).unwrap_or_default();
                failure(status, format!("{} did not say what {} has.{said}", copy.who(), copy.path))
            })
        };
        let has = read(&source, from_refs, false)?;
        let had = read(&target, to_refs, true)?;
        let (from_name, to_name) = (source.who(), target.who());
        if !to_branch.is_empty() && to_branch != branch {
            return Err(failure(
                0,
                format!(
                    "The main branch is called {branch} at {from_name} and {to_branch} at {to_name}. Give them \
                     the same name first; nothing was changed."
                ),
            ));
        }
        let head = format!("{HEADS}{branch}");
        let Some(new) = has.at(&head) else {
            return Err(failure(0, format!("{from_name} has no branch {branch} in {}.", source.path)));
        };
        if !had.caps.iter().any(|cap| cap == "report-status") {
            return Err(failure(0, format!("{to_name} does not say whether it took what it is sent.")));
        }
        let old = had.at(&head).unwrap_or_default();
        let moves = old != new;

        let mut add: Vec<(String, String)> = Vec::new();
        let mut differ = 0;
        for (name, id) in has.refs.iter().filter(|(name, _)| name.starts_with(TAGS)) {
            match had.at(name) {
                None => add.push((name[TAGS.len()..].to_string(), id.clone())),
                Some(theirs) if theirs != id => differ += 1,
                Some(_) => {}
            }
        }
        let note = match differ {
            0 => String::new(),
            1 => format!("One tag is not the same at {to_name} as at {from_name}; it is left as it is."),
            count => {
                format!("{count} tags are not the same at {to_name} as at {from_name}; they are left as they are.")
            }
        };
        if !moves && add.is_empty() {
            return Ok(Plan {
                nothing: true,
                text: format!("{to_name} has everything {from_name} has: the branch {branch} and its tags."),
                note,
                branch: branch.into(),
                old: old.into(),
                ..Plan::default()
            });
        }

        // The branch first: it is the one that matters when the list is cut.
        let mut haves: Vec<String> = Vec::new();
        let known = had.refs.iter().filter(|(name, _)| name.starts_with(HEADS) || name.starts_with(TAGS));
        let first = if old.is_empty() { None } else { Some(old) };
        for id in first.into_iter().chain(known.map(|(_, id)| id.as_str())) {
            if haves.len() < HAVES && !haves.iter().any(|have| have == id) {
                haves.push(id.to_string());
            }
        }
        let and_tags = if add.is_empty() { String::new() } else { format!(" and adds {}", tags(add.len())) };
        let text = match () {
            () if !moves => {
                format!("Adds {} to {to_name}; the branch {branch} is up to date already.", tags(add.len()))
            }
            () if old.is_empty() => {
                format!("Puts the branch {branch} into {to_name}, at {}{and_tags}.", short(new))
            }
            () => format!("Brings {branch} at {to_name} from {} to {}{and_tags}.", short(old), short(new)),
        };
        let both = |cap: &str| has.caps.iter().any(|known| known == cap) && had.caps.iter().any(|known| known == cap);
        Ok(Plan {
            nothing: false,
            text,
            note,
            branch: branch.into(),
            old: old.into(),
            new: if moves { new.into() } else { String::new() },
            check: moves && !old.is_empty(),
            tags: add,
            haves,
            ofs_delta: both("ofs-delta"),
        })
    }

    /// The question, to the provider of `from`, of whether the commit `to`
    /// is at is one its own branch went through: only then can the branch
    /// be moved forward without losing anything. To send when the plan says
    /// `check`, and to read with [`Replica::repo_ancestry`].
    pub fn repo_ancestry_request(&self, from: &Place, plan: &Plan) -> Result<Request> {
        let copy = self.repo_copy(from)?;
        if !is_id(&plan.old) || !is_id(&plan.new) {
            return Err(Error::Invalid("the plan has no two commits to compare".into()));
        }
        let url = if copy.account.provider == GITLAB {
            format!(
                "{}/projects/{}/repository/merge_base?refs%5B%5D={}&refs%5B%5D={}",
                copy.api(),
                copy.path.replace('/', "%2F"),
                plan.old,
                plan.new
            )
        } else {
            format!("{}/repos/{}/compare/{}...{}?per_page=1", copy.api(), copy.path, plan.old, plan.new)
        };
        Ok(Request { method: "GET", url, token: Some(copy.token), body: None })
    }

    /// Reads the answer to [`Replica::repo_ancestry_request`]: fine when
    /// `to` is only behind, and the reason in words when it has commits
    /// that `from` does not have.
    pub fn repo_ancestry(&self, from: &Place, to: &Place, plan: &Plan, response: &Response) -> client::Result<()> {
        let (source, target) = (self.repo_copy(from)?, self.repo_copy(to)?);
        let (from_name, to_name) = (source.who(), target.who());
        let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
        let said = |name: &str| body.get(name).and_then(Value::as_str).unwrap_or_default();
        let forward = match response.status {
            200 if source.account.provider == GITLAB => said("id").eq_ignore_ascii_case(&plan.old),
            200 => matches!(said("status"), "ahead" | "identical"),
            // It does not know the commit at all.
            400 | 404 => false,
            0 => return Err(failure(0, format!("{from_name} cannot be reached."))),
            401 => return Err(failure(401, format!("{from_name} did not accept the token; it may have expired."))),
            status => {
                return Err(failure(
                    status,
                    format!(
                        "{from_name} did not say whether {to_name} is only behind ({status}), so nothing was changed."
                    ),
                ))
            }
        };
        if forward {
            return Ok(());
        }
        Err(failure(
            0,
            format!(
                "{to_name} has commits on {} that {from_name} does not have, and bringing it up to date would lose \
                 them. Nothing was changed.",
                plan.branch
            ),
        ))
    }

    /// Asks `from` for what the plan needs and `to` lacks, as one pack. The
    /// answer can be large: it is for the app to keep in a file, and for
    /// [`Replica::repo_pack_start`] to look at the beginning of.
    pub fn repo_fetch_request(&self, from: &Place, plan: &Plan) -> Result<GitRequest> {
        let copy = self.repo_copy(from)?;
        let mut wants: Vec<&str> = Vec::new();
        for id in
            (!plan.new.is_empty()).then_some(plan.new.as_str()).into_iter().chain(plan.tags.iter().map(|tag| &*tag.1))
        {
            if !is_id(id) {
                return Err(Error::Invalid("the plan names something that is not a commit".into()));
            }
            if !wants.contains(&id) {
                wants.push(id);
            }
        }
        if wants.is_empty() || !plan.haves.iter().all(|have| is_id(have)) {
            return Err(Error::Invalid("the plan has nothing to fetch".into()));
        }
        // No `side-band`: the pack then comes as it is, after a line or two,
        // and can be passed on without being read. No `thin-pack`: it is
        // whole, and the other side can take it without what this one has.
        let caps = if plan.ofs_delta { format!("ofs-delta {AGENT}") } else { AGENT.to_string() };
        let mut body = Vec::new();
        for (index, want) in wants.iter().enumerate() {
            pkt(&mut body, &if index == 0 { format!("want {want} {caps}\n") } else { format!("want {want}\n") });
        }
        body.extend_from_slice(b"0000");
        for have in &plan.haves {
            pkt(&mut body, &format!("have {have}\n"));
        }
        pkt(&mut body, "done\n");
        Ok(GitRequest {
            method: "POST",
            url: format!("{}/git-upload-pack", copy.url()),
            authorization: copy.authorization(),
            content_type: Some("application/x-git-upload-pack-request"),
            accept: "application/x-git-upload-pack-result",
            body: Some(body),
        })
    }

    /// Where the pack starts in the answer to [`Replica::repo_fetch_request`],
    /// of which `head` is the beginning: a few hundred bytes are plenty.
    /// Everything from there to the end is the pack.
    pub fn repo_pack_start(&self, from: &Place, status: u16, head: &[u8]) -> client::Result<u64> {
        let copy = self.repo_copy(from)?;
        if let Some(refusal) = copy.refusal(status, false) {
            return Err(refusal);
        }
        let mut rest = head;
        loop {
            if rest.starts_with(b"PACK") {
                return Ok((head.len() - rest.len()) as u64);
            }
            // Before the pack come only lines saying which of the commits
            // named it knows: `NAK`, or `ACK` and a commit.
            match next_pkt(rest) {
                Some((Some(line), after)) if line.starts_with(b"NAK") || line.starts_with(b"ACK ") => rest = after,
                _ => break,
            }
        }
        let said = complaint(rest).map(|said| format!(" It says: {said}.")).unwrap_or_default();
        Err(failure(status, format!("{} did not send the commits.{said}", copy.who())))
    }

    /// Hands `to` what was fetched. The `body` is only what comes first:
    /// the app sends it with the pack right behind it, from where
    /// [`Replica::repo_pack_start`] said to the end of what was fetched.
    pub fn repo_push_request(&self, to: &Place, plan: &Plan) -> Result<GitRequest> {
        let copy = self.repo_copy(to)?;
        let branch = checked_branch(&plan.branch)?;
        const NONE: &str = "0000000000000000000000000000000000000000";
        let mut changes: Vec<(&str, &str, String)> = Vec::new();
        if !plan.new.is_empty() {
            let old = if plan.old.is_empty() { NONE } else { &plan.old };
            changes.push((old, &plan.new, format!("{HEADS}{branch}")));
        }
        for (name, id) in &plan.tags {
            changes.push((NONE, id, format!("{TAGS}{}", checked_branch(name)?)));
        }
        if changes.is_empty() || !changes.iter().all(|(old, new, _)| is_id(old) && is_id(new)) {
            return Err(Error::Invalid("the plan has nothing to send".into()));
        }
        let mut body = Vec::new();
        for (index, (old, new, name)) in changes.iter().enumerate() {
            let caps = if index == 0 { format!("\0 report-status {AGENT}") } else { String::new() };
            pkt(&mut body, &format!("{old} {new} {name}{caps}"));
        }
        body.extend_from_slice(b"0000");
        Ok(GitRequest {
            method: "POST",
            url: format!("{}/git-receive-pack", copy.url()),
            authorization: copy.authorization(),
            content_type: Some("application/x-git-receive-pack-request"),
            accept: "application/x-git-receive-pack-result",
            body: Some(body),
        })
    }

    /// Reads what `to` answered to [`Replica::repo_push_request`]: what was
    /// done, in a sentence, or why the branch was not taken.
    pub fn repo_push_result(&self, to: &Place, plan: &Plan, status: u16, body: &[u8]) -> client::Result<String> {
        let copy = self.repo_copy(to)?;
        let who = copy.who();
        if let Some(refusal) = copy.refusal(status, true) {
            return Err(refusal);
        }
        let mut unpacked = None;
        let mut taken: Vec<&str> = Vec::new();
        let mut refused: Vec<(&str, &str)> = Vec::new();
        let mut rest = body;
        while let Some((Some(line), after)) = next_pkt(rest) {
            rest = after;
            let line = std::str::from_utf8(line).unwrap_or_default().trim_end();
            if let Some(how) = line.strip_prefix("unpack ") {
                unpacked = Some(how);
            } else if let Some(name) = line.strip_prefix("ok ") {
                taken.push(name);
            } else if let Some(said) = line.strip_prefix("ng ") {
                refused.push(said.split_once(' ').unwrap_or((said, "no reason given")));
            }
        }
        let said = |reason: &str| reason.trim().trim_end_matches('.').to_string();
        match unpacked {
            Some("ok") => {}
            Some(why) => {
                return Err(failure(status, format!("{who} could not read the commits. It says: {}.", said(why))))
            }
            None => {
                let why = complaint(body).map(|why| format!(" It says: {why}.")).unwrap_or_default();
                return Err(failure(status, format!("{who} did not say whether it took the commits.{why}")));
            }
        }
        let head = format!("{HEADS}{}", plan.branch);
        if let Some((_, why)) = refused.iter().find(|(name, _)| *name == head) {
            return Err(failure(
                status,
                format!(
                    "{who} did not take the branch {}. It says: {}. Nothing was changed there.",
                    plan.branch,
                    said(why)
                ),
            ));
        }
        let moved = !plan.new.is_empty() && taken.contains(&head.as_str());
        if !plan.new.is_empty() && !moved {
            return Err(failure(status, format!("{who} did not say that it took the branch {}.", plan.branch)));
        }
        let added = taken.iter().filter(|name| name.starts_with(TAGS)).count();
        let mut parts: Vec<String> = Vec::new();
        if moved {
            parts.push(format!("{who} is up to date: {} is at {}", plan.branch, short(&plan.new)));
        }
        if added > 0 {
            parts.push(
                if moved { format!("{} were added", tags(added)) } else { format!("{} added to {who}", tags(added)) }
                    .replace("1 tag were", "1 tag was"),
            );
        }
        let mut text = format!("{}.", parts.join(", and "));
        let left = refused.iter().filter(|(name, _)| name.starts_with(TAGS)).count();
        if left > 0 {
            let why =
                refused.iter().find(|(name, _)| name.starts_with(TAGS)).map(|(_, why)| said(why)).unwrap_or_default();
            text.push_str(&format!(" {who} did not take {}. It says: {why}.", tags(left)));
        }
        if parts.is_empty() {
            return Err(failure(status, text.trim_start_matches('.').trim().to_string()));
        }
        Ok(text)
    }

    /// The same as a line for a terminal, for where the app cannot do it
    /// itself: it fetches the branch and the tags of `from` into a folder
    /// that is thrown away, and pushes them to `to`, which `git` refuses
    /// when `to` has commits of its own. No token is in it: `git` signs in
    /// the way it does on that computer.
    pub fn repo_update_command(&self, from: &Place, to: &Place, branch: &str) -> Result<String> {
        let (source, target) = (self.repo_copy(from)?, self.repo_copy(to)?);
        if source.account.id == target.account.id && source.path == target.path {
            return Err(Error::Refused("a copy cannot be brought up to date with itself".into()));
        }
        let branch = checked_branch(branch)?;
        Ok(format!(
            "dir=$(mktemp -d) && git clone --bare --single-branch --branch {} {} \"$dir\" && git -C \"$dir\" push {} {} {}; \
             rm -rf \"$dir\"",
            quoted(branch),
            quoted(&source.url()),
            quoted(&target.url()),
            quoted(&format!("{HEADS}{branch}:{HEADS}{branch}")),
            quoted(&format!("{TAGS}*:{TAGS}*")),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use crate::repos::Typed;

    const OLD: &str = "1111111111111111111111111111111111111111";
    const NEW: &str = "2222222222222222222222222222222222222222";

    /// A replica with an account at GitHub and one at a GitLab of one's
    /// own, and a copy of `engine` in each.
    fn copies() -> (Replica, Place, Place) {
        let mut replica = Replica::new(crypto::generate_key().unwrap());
        let typed = |provider: &str, host: &str, name: &str| Typed {
            provider: provider.into(),
            host: host.into(),
            name: name.into(),
            token: format!("secret-{provider}"),
        };
        let github = replica.save_repo_account(None, &typed("github", "", "Main"), 1).unwrap();
        let gitlab = replica.save_repo_account(None, &typed("gitlab", "git.example.org", "Backup"), 1).unwrap();
        let place = |account: String, path: &str| Place { account, path: path.into() };
        (replica, place(github, "ada/engine"), place(gitlab, "copies/ada/engine"))
    }

    fn plan() -> Plan {
        Plan { branch: "main".into(), old: OLD.into(), new: NEW.into(), check: true, ..Plan::default() }
    }

    /// A line with its length in front.
    fn l(line: &str) -> String {
        format!("{:04x}{line}", line.len() + 4)
    }

    fn answer(status: u16, body: &str) -> Response {
        Response { status, body: body.into() }
    }

    #[test]
    fn a_request_goes_to_the_account_with_its_token_as_a_password() {
        let (replica, github, gitlab) = copies();
        let request = replica.repo_refs_request(&github, false).unwrap();
        assert_eq!(request.authorization, format!("Basic {}", STANDARD.encode("x-access-token:secret-github")));
        let request = replica.repo_refs_request(&gitlab, true).unwrap();
        assert_eq!(request.url, "https://git.example.org/copies/ada/engine.git/info/refs?service=git-receive-pack");
        assert_eq!(request.authorization, format!("Basic {}", STANDARD.encode("oauth2:secret-gitlab")));

        // A path that would lead elsewhere is not one.
        for path in
            ["engine", "ada/../engine", "ada/engine?x=1", "ada//engine", "ada/engine.git/x y", "@evil.example/a"]
        {
            let place = Place { account: github.account.clone(), path: path.into() };
            assert!(replica.repo_refs_request(&place, false).is_err(), "{path}");
        }
        let nowhere = Place { account: "none".into(), path: "ada/engine".into() };
        assert!(replica.repo_refs_request(&nowhere, false).is_err());
    }

    #[test]
    fn what_a_provider_has_is_read() {
        let body = [
            l("# service=git-upload-pack\n"),
            "0000".into(),
            l(&format!("{NEW} HEAD\0multi_ack ofs-delta symref=HEAD:refs/heads/main\n")),
            l(&format!("{NEW} refs/heads/main\n")),
            l(&format!("{OLD} refs/tags/v1\n")),
            l(&format!("{NEW} refs/tags/v1^{{}}\n")),
            "0000".into(),
        ]
        .concat();
        let read = advert(body.as_bytes()).unwrap();
        assert_eq!(read.at("refs/heads/main"), Some(NEW));
        assert_eq!(read.at("refs/tags/v1"), Some(OLD));
        assert_eq!(read.refs.len(), 3);
        assert!(read.caps.iter().any(|cap| cap == "ofs-delta"));

        // An empty repository lists only what it can do.
        let empty = [
            l("# service=git-receive-pack\n"),
            "0000".into(),
            l(&format!("{} capabilities^{{}}\0report-status\n", "0".repeat(40))),
            "0000".into(),
        ]
        .concat();
        let read = advert(empty.as_bytes()).unwrap();
        assert!(read.refs.is_empty());
        assert_eq!(read.caps, ["report-status"]);

        assert_eq!(advert(b"<html>Sign in</html>"), None);
        assert_eq!(advert(b""), None);
    }

    #[test]
    fn a_plan_is_refused_in_words() {
        let (replica, github, gitlab) = copies();
        let refs = |service: &str, branch: &str| {
            let announce = format!("# service=git-{service}\n");
            let line = format!("{NEW} refs/heads/{branch}\0report-status ofs-delta\n");
            format!("{:04x}{announce}0000{:04x}{line}0000", announce.len() + 4, line.len() + 4).into_bytes()
        };
        let (has, had) = (refs("upload-pack", "main"), refs("receive-pack", "main"));
        let plan = |branch: &str, to_branch: &str, from: (u16, &[u8]), to: (u16, &[u8])| {
            replica.repo_update_plan(&github, &gitlab, branch, to_branch, from, to).map_err(|failure| failure.message)
        };
        assert!(plan("main", "main", (200, &has), (200, &had)).unwrap().nothing);
        assert_eq!(
            plan("main", "main", (200, &has), (403, b"")).unwrap_err(),
            "The token of Backup may only read. To bring this copy up to date it needs one that may also write: \
             change it in the account."
        );
        assert_eq!(
            plan("main", "main", (401, b""), (200, &had)).unwrap_err(),
            "Main did not accept the token; it may have expired."
        );
        assert_eq!(
            plan("main", "main", (404, b""), (200, &had)).unwrap_err(),
            "Main has no repository ada/engine, or its token may not see it."
        );
        assert_eq!(
            plan("main", "master", (200, &has), (200, &had)).unwrap_err(),
            "The main branch is called main at Main and master at Backup. Give them the same name first; nothing \
             was changed."
        );
        assert_eq!(plan("trunk", "", (200, &has), (200, &had)).unwrap_err(), "Main has no branch trunk in ada/engine.");
        assert_eq!(
            plan("main", "", (200, l("ERR access denied\n").as_bytes()), (200, &had)).unwrap_err(),
            "Main did not say what ada/engine has. It says: access denied."
        );
        assert!(replica.repo_update_plan(&github, &github, "main", "main", (200, &has), (200, &had)).is_err());
    }

    #[test]
    fn a_branch_is_only_moved_forward() {
        let (replica, github, gitlab) = copies();
        let request = replica.repo_ancestry_request(&github, &plan()).unwrap();
        assert_eq!(request.url, format!("https://api.github.com/repos/ada/engine/compare/{OLD}...{NEW}?per_page=1"));
        assert_eq!(request.token.as_deref(), Some("secret-github"));
        let read = |status, body: &str| {
            replica.repo_ancestry(&github, &gitlab, &plan(), &answer(status, body)).map_err(|failure| failure.message)
        };
        assert_eq!(read(200, r#"{"status":"ahead","ahead_by":3}"#), Ok(()));
        let lost = "Backup has commits on main that Main does not have, and bringing it up to date would lose them. \
                    Nothing was changed.";
        assert_eq!(read(200, r#"{"status":"diverged"}"#).unwrap_err(), lost);
        assert_eq!(read(200, r#"{"status":"behind"}"#).unwrap_err(), lost);
        assert_eq!(read(404, r#"{"message":"Not Found"}"#).unwrap_err(), lost);
        assert_eq!(read(200, "").unwrap_err(), lost);
        assert_eq!(read(0, "").unwrap_err(), "Main cannot be reached.");
        assert!(read(500, "").unwrap_err().contains("nothing was changed"));

        // The other way round, GitLab is the one that is asked.
        let request = replica.repo_ancestry_request(&gitlab, &plan()).unwrap();
        assert_eq!(
            request.url,
            format!(
                "https://git.example.org/api/v4/projects/copies%2Fada%2Fengine/repository/merge_base?refs%5B%5D={OLD}&refs%5B%5D={NEW}"
            )
        );
        let read = |status, body: &str| replica.repo_ancestry(&gitlab, &github, &plan(), &answer(status, body)).is_ok();
        assert!(read(200, &format!(r#"{{"id":"{OLD}"}}"#)));
        assert!(!read(200, r#"{"id":"3333333333333333333333333333333333333333"}"#));
        assert!(!read(400, r#"{"message":"Could not find ref"}"#));

        let mut unchecked = plan();
        unchecked.old.clear();
        assert!(replica.repo_ancestry_request(&github, &unchecked).is_err());
    }

    #[test]
    fn the_pack_is_found_behind_what_comes_before_it() {
        let (replica, github, _) = copies();
        let start =
            |status, head: &[u8]| replica.repo_pack_start(&github, status, head).map_err(|failure| failure.message);
        assert_eq!(start(200, b"0008NAK\nPACK\0\0\0\x02"), Ok(8));
        let acked = [l(&format!("ACK {OLD}\n")), l(&format!("ACK {OLD}\n")), "PACK".into()].concat();
        assert_eq!(start(200, acked.as_bytes()), Ok(acked.len() as u64 - 4));
        assert_eq!(
            start(200, l("ERR upload-pack: not our ref.\n").as_bytes()).unwrap_err(),
            "Main did not send the commits. It says: upload-pack: not our ref."
        );
        assert_eq!(start(200, b"").unwrap_err(), "Main did not send the commits.");
        assert_eq!(start(403, b"").unwrap_err(), "The token of Main may not read the contents of ada/engine.");
    }

    #[test]
    fn what_is_sent_is_written_the_way_git_writes_it() {
        let (replica, github, gitlab) = copies();
        let mut plan = plan();
        plan.tags = vec![("v1".into(), NEW.into()), ("v2".into(), OLD.into())];
        plan.haves = vec![OLD.into()];
        plan.ofs_delta = true;
        let fetch = replica.repo_fetch_request(&github, &plan).unwrap();
        assert_eq!(fetch.url, "https://github.com/ada/engine.git/git-upload-pack");
        let agent = AGENT;
        assert_eq!(
            String::from_utf8(fetch.body.unwrap()).unwrap(),
            [
                l(&format!("want {NEW} ofs-delta {agent}\n")),
                l(&format!("want {OLD}\n")),
                "0000".into(),
                l(&format!("have {OLD}\n")),
                l("done\n"),
            ]
            .concat()
        );
        let push = replica.repo_push_request(&gitlab, &plan).unwrap();
        assert_eq!(push.content_type, Some("application/x-git-receive-pack-request"));
        assert_eq!(
            String::from_utf8(push.body.unwrap()).unwrap(),
            [
                l(&format!("{OLD} {NEW} refs/heads/main\0 report-status {agent}")),
                l(&format!("{} {NEW} refs/tags/v1", "0".repeat(40))),
                l(&format!("{} {OLD} refs/tags/v2", "0".repeat(40))),
                "0000".into(),
            ]
            .concat()
        );
        plan.tags[0].0 = "v1 x".into();
        assert!(replica.repo_push_request(&gitlab, &plan).is_err());
    }

    #[test]
    fn the_command_for_a_terminal_has_no_token() {
        let (replica, github, gitlab) = copies();
        let command = replica.repo_update_command(&github, &gitlab, "main").unwrap();
        assert_eq!(
            command,
            "dir=$(mktemp -d) && git clone --bare --single-branch --branch 'main' 'https://github.com/ada/engine.git' \
             \"$dir\" && git -C \"$dir\" push 'https://git.example.org/copies/ada/engine.git' \
             'refs/heads/main:refs/heads/main' 'refs/tags/*:refs/tags/*'; rm -rf \"$dir\""
        );
        assert!(!command.contains("secret"));
        assert!(replica.repo_update_command(&github, &gitlab, "it's").unwrap().contains(r"'it'\''s'"));
        assert!(replica.repo_update_command(&github, &github, "main").is_err());
        assert!(replica.repo_update_command(&github, &gitlab, "").is_err());
    }
}
