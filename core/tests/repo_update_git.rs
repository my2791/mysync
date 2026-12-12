//! Brings one repository up to date with another through the requests the
//! core writes, with git itself on both ends: `git upload-pack` and `git
//! receive-pack` are what a provider runs behind its HTTPS address, and
//! here they are handed the requests directly.

use mysync_core::repo_update::{GitRequest, Place, Plan};
use mysync_core::repos::Typed;
use mysync_core::{crypto, Replica};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_PROTOCOL")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@example.org")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.org")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("git is installed");
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

fn said(dir: &Path, args: &[&str]) -> String {
    String::from_utf8(git(dir, args, b"")).unwrap().trim().to_string()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "."], b"");
    git(dir, &["commit", "-q", "-m", &format!("Write {file}")], b"");
    said(dir, &["rev-parse", "HEAD"])
}

/// A folder of its own for a test, empty.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mysync-repo-update-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What a provider answers to the question of what a repository has.
fn refs(dir: &Path, request: &GitRequest) -> Vec<u8> {
    let service = request.url.rsplit_once("service=git-").unwrap().1;
    let announce = format!("# service=git-{service}\n");
    let mut answer = format!("{:04x}{announce}0000", announce.len() + 4).into_bytes();
    answer.extend(git(dir, &[service, "--stateless-rpc", "--advertise-refs", "."], b""));
    answer
}

struct Fixture {
    replica: Replica,
    from: Place,
    to: Place,
    source: PathBuf,
    target: PathBuf,
}

impl Fixture {
    /// A repository with two commits and a tag on the first, and a bare
    /// copy of it as it was at the first commit, without the tag.
    fn new(name: &str) -> (Fixture, String, String) {
        let dir = folder(name);
        let (source, target) = (dir.join("source"), dir.join("target.git"));
        std::fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main"], b"");
        let first = commit(&source, "one.txt", "one\n");
        git(&dir, &["clone", "-q", "--bare", "--no-tags", "source", "target.git"], b"");
        git(&source, &["tag", "-a", "v1", "-m", "The first", &first], b"");
        let second = commit(&source, "two.txt", &"two\n".repeat(2000));

        let mut replica = Replica::new(crypto::generate_key().unwrap());
        let account = |name: &str, provider: &str| Typed {
            provider: provider.into(),
            name: name.into(),
            token: format!("token-of-{name}"),
            ..Typed::default()
        };
        let github = replica.save_repo_account(None, &account("GitHub", "github"), 1).unwrap();
        let gitlab = replica.save_repo_account(None, &account("GitLab", "gitlab"), 1).unwrap();
        let fixture = Fixture {
            replica,
            from: Place { account: github, path: "ada/engine".into() },
            to: Place { account: gitlab, path: "backup/engine".into() },
            source,
            target,
        };
        (fixture, first, second)
    }

    fn plan(&self, to_branch: &str) -> Plan {
        let asked = self.replica.repo_refs_request(&self.from, false).unwrap();
        assert_eq!(asked.url, "https://github.com/ada/engine.git/info/refs?service=git-upload-pack");
        let has = refs(&self.source, &asked);
        let asked = self.replica.repo_refs_request(&self.to, true).unwrap();
        assert_eq!(asked.url, "https://gitlab.com/backup/engine.git/info/refs?service=git-receive-pack");
        let had = refs(&self.target, &asked);
        self.replica.repo_update_plan(&self.from, &self.to, "main", to_branch, (200, &has), (200, &had)).unwrap()
    }

    /// Fetches what the plan needs from the one and hands it to the other,
    /// the way an app does: the pack is passed on as it came.
    fn carry(&self, plan: &Plan) -> String {
        let fetch = self.replica.repo_fetch_request(&self.from, plan).unwrap();
        assert!(fetch.url.ends_with("/ada/engine.git/git-upload-pack"));
        let fetched = git(&self.source, &["upload-pack", "--stateless-rpc", "."], &fetch.body.unwrap());
        let start = self.replica.repo_pack_start(&self.from, 200, &fetched[..fetched.len().min(512)]).unwrap();
        let push = self.replica.repo_push_request(&self.to, plan).unwrap();
        assert!(push.url.ends_with("/backup/engine.git/git-receive-pack"));
        let mut body = push.body.unwrap();
        body.extend_from_slice(&fetched[start as usize..]);
        let answer = git(&self.target, &["receive-pack", "--stateless-rpc", "."], &body);
        self.replica.repo_push_result(&self.to, plan, 200, &answer).unwrap()
    }
}

#[test]
fn a_copy_that_is_behind_is_brought_up_to_date() {
    let (fixture, first, second) = Fixture::new("behind");
    let plan = fixture.plan("main");
    assert!(!plan.nothing && plan.check);
    assert_eq!((plan.old.as_str(), plan.new.as_str()), (first.as_str(), second.as_str()));
    assert_eq!(plan.text, format!("Brings main at GitLab from {} to {} and adds 1 tag.", &first[..7], &second[..7]));
    assert_eq!(plan.haves, std::slice::from_ref(&first));

    let done = fixture.carry(&plan);
    assert_eq!(done, format!("GitLab is up to date: main is at {}, and 1 tag was added.", &second[..7]));
    assert_eq!(said(&fixture.target, &["rev-parse", "main"]), second);
    assert_eq!(said(&fixture.target, &["rev-parse", "v1^{commit}"]), first);
    assert_eq!(said(&fixture.target, &["cat-file", "-t", "v1"]), "tag");
    git(&fixture.target, &["fsck", "--strict"], b"");

    // Asked again, there is nothing left to do.
    let plan = fixture.plan("main");
    assert!(plan.nothing);
    assert_eq!(plan.text, "GitLab has everything GitHub has: the branch main and its tags.");
    assert!(fixture.replica.repo_fetch_request(&fixture.from, &plan).is_err());
}

#[test]
fn an_empty_copy_is_filled() {
    let (fixture, _, second) = Fixture::new("empty");
    std::fs::remove_dir_all(&fixture.target).unwrap();
    std::fs::create_dir_all(&fixture.target).unwrap();
    git(&fixture.target, &["init", "-q", "--bare", "-b", "main"], b"");
    let plan = fixture.plan("");
    assert!(!plan.check && plan.old.is_empty() && plan.haves.is_empty());
    assert_eq!(plan.text, format!("Puts the branch main into GitLab, at {} and adds 1 tag.", &second[..7]));
    fixture.carry(&plan);
    assert_eq!(said(&fixture.target, &["rev-parse", "main"]), second);
    assert_eq!(said(&fixture.target, &["rev-list", "--count", "main"]), "2");
    git(&fixture.target, &["fsck", "--strict"], b"");
}

#[test]
fn tags_alone_are_added_and_a_tag_that_differs_is_left() {
    let (fixture, first, second) = Fixture::new("tags");
    git(&fixture.target, &["fetch", "-q", "--no-tags", "../source", "main:main"], b"");
    // The copy has a tag of the same name on another commit, and the
    // source a second tag the copy lacks.
    git(&fixture.target, &["tag", "v1", &second], b"");
    git(&fixture.source, &["tag", "v2"], b"");
    let plan = fixture.plan("main");
    assert!(!plan.nothing && !plan.check && plan.new.is_empty());
    assert_eq!(plan.tags, [("v2".to_string(), second.clone())]);
    assert_eq!(plan.text, "Adds 1 tag to GitLab; the branch main is up to date already.");
    assert_eq!(plan.note, "One tag is not the same at GitLab as at GitHub; it is left as it is.");
    assert_eq!(fixture.carry(&plan), "1 tag added to GitLab.");
    assert_eq!(said(&fixture.target, &["rev-parse", "v2"]), second);
    assert_eq!(said(&fixture.target, &["rev-parse", "v1"]), second);
    assert_ne!(first, second);
}

#[test]
fn what_git_refuses_is_said_in_words() {
    let (fixture, _, _) = Fixture::new("refused");
    let plan = fixture.plan("main");
    // The copy moved on meanwhile: the branch is no longer where the plan saw it.
    let work = fixture.target.parent().unwrap().join("work");
    git(fixture.target.parent().unwrap(), &["clone", "-q", "target.git", "work"], b"");
    commit(&work, "other.txt", "other\n");
    git(&work, &["push", "-q", "origin", "main"], b"");
    let theirs = said(&fixture.target, &["rev-parse", "main"]);

    let fetch = fixture.replica.repo_fetch_request(&fixture.from, &plan).unwrap();
    let fetched = git(&fixture.source, &["upload-pack", "--stateless-rpc", "."], &fetch.body.unwrap());
    let start = fixture.replica.repo_pack_start(&fixture.from, 200, &fetched).unwrap() as usize;
    let mut body = fixture.replica.repo_push_request(&fixture.to, &plan).unwrap().body.unwrap();
    body.extend_from_slice(&fetched[start..]);
    let answer = git(&fixture.target, &["receive-pack", "--stateless-rpc", "."], &body);
    let refused = fixture.replica.repo_push_result(&fixture.to, &plan, 200, &answer).unwrap_err();
    assert!(refused.message.starts_with("GitLab did not take the branch main. It says: "), "{}", refused.message);
    assert_eq!(said(&fixture.target, &["rev-parse", "main"]), theirs);
}
