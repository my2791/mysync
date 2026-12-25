//! Reports on the password vault: what looking through every login finds.
//!
//! A report is worked out here, on the device, from logins that are already
//! decrypted; nothing of it is stored or sent. The apps show whatever
//! [`Replica::login_reports`] gives them, so a new report is one more function
//! in this file and one more line in that list.

use crate::vault::Login;
use crate::Replica;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use zxcvbn::matching::patterns::MatchPattern;
use zxcvbn::zxcvbn;

/// One report, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Stays the same from one version of the apps to the next: `duplicates`, `weak`.
    pub id: String,
    pub title: String,
    /// What the report looks for, in a sentence.
    pub about: String,
    /// What it found, in a few words.
    pub summary: String,
    /// Each thing it found; empty when all is well.
    pub groups: Vec<Group>,
}

/// One thing a report found, and the logins it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub title: String,
    pub detail: String,
    pub logins: Vec<Login>,
}

impl Replica {
    /// Every report on the logins that are not in the bin.
    pub fn login_reports(&self) -> Vec<Report> {
        // A card or a note has no account and no password to share.
        let logins: Vec<Login> = self.logins().into_iter().filter(|login| login.kind == crate::vault::LOGIN).collect();
        vec![duplicates(&logins), weak(&logins)]
    }
}

/// The logins that share a key, when more than one does; in the order of the
/// first login of each.
fn sharing<K: Ord + Clone>(logins: &[Login], key: impl Fn(&Login) -> Option<K>) -> Vec<(K, Vec<&Login>)> {
    let mut places: BTreeMap<K, usize> = BTreeMap::new();
    let mut groups: Vec<(K, Vec<&Login>)> = Vec::new();
    for login in logins {
        let Some(key) = key(login) else { continue };
        let place = *places.entry(key.clone()).or_insert(groups.len());
        if place == groups.len() {
            groups.push((key, Vec::new()));
        }
        groups[place].1.push(login);
    }
    groups.retain(|(_, logins)| logins.len() > 1);
    groups
}

/// Where a login is for and whose it is: the site (or, without one, the
/// name) and what it signs in with (the username, or without one the email
/// or the phone), whatever the capitals. Nothing for a login that
/// has neither site nor name.
fn account(login: &Login) -> Option<(String, String)> {
    let place = if login.host.is_empty() { login.name.trim().to_lowercase() } else { login.host.clone() };
    (!place.is_empty()).then(|| (place, login.account.to_lowercase()))
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Logins saved more than once, and passwords more than one login uses.
/// No password is in what it says, only in the logins themselves.
fn duplicates(logins: &[Login]) -> Report {
    let twice = sharing(logins, account);
    let reused: Vec<_> = sharing(logins, |login| (!login.password.is_empty()).then(|| login.password.clone()))
        .into_iter()
        // One login saved twice with one password is said once, above.
        .filter(|(_, logins)| account(logins[0]).is_none() || logins.iter().any(|l| account(l) != account(logins[0])))
        .collect();

    let mut found = Vec::new();
    if !twice.is_empty() {
        found.push(format!("{} saved more than once", count(twice.len(), "login", "logins")));
    }
    if !reused.is_empty() {
        found.push(format!("{} used by more than one login", count(reused.len(), "password", "passwords")));
    }
    let mut groups = Vec::new();
    for ((place, username), logins) in twice {
        let same = logins.iter().all(|login| login.password == logins[0].password);
        groups.push(Group {
            title: if username.is_empty() { place } else { format!("{place} · {username}") },
            detail: format!(
                "Saved {} times, with {}. Keep one and delete the rest.",
                logins.len(),
                if same { "the same password" } else { "different passwords" }
            ),
            logins: logins.into_iter().cloned().collect(),
        });
    }
    for (_, logins) in reused {
        groups.push(Group {
            title: format!("One password, {} logins", logins.len()),
            detail: "These logins share a password: whoever learns it at one of them can try it at the others. Give each its own.".into(),
            logins: logins.into_iter().cloned().collect(),
        });
    }
    Report {
        id: "duplicates".into(),
        title: "Duplicates".into(),
        about: "Logins that are saved more than once, and passwords that more than one login uses.".into(),
        summary: if found.is_empty() { "No duplicates found.".into() } else { format!("{}.", found.join(", ")) },
        groups,
    }
}

/// How hard a password is to guess, as zxcvbn judges it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Strength {
    /// 0 (guessed at once) to 4 (strong).
    score: u8,
    /// How many tries a guesser needs, roughly.
    guesses: u64,
    /// What makes it easy to guess, in a few words that hold nothing of it.
    reason: String,
}

/// Passwords must meet both thresholds to stay off the report.
const STRONG_ENOUGH: u8 = 3;
const MIN_LENGTH: usize = 12;

/// What a guesser who knows the login would try first: its username, email,
/// phone, site and name, whole and in their parts.
fn known(login: &Login) -> Vec<String> {
    let mut known: Vec<String> = Vec::new();
    for whole in [&login.username, &login.email, &login.phone, &login.host, &login.name] {
        let whole = whole.trim().to_lowercase();
        let parts: Vec<&str> =
            whole.split(|c: char| !c.is_alphanumeric()).filter(|part| part.chars().count() > 2).collect();
        for word in std::iter::once(whole.as_str()).chain(parts) {
            if !word.is_empty() && !known.iter().any(|k| k == word) {
                known.push(word.into());
            }
        }
    }
    known
}

/// Passwords already judged, by a hash of the password and of what is known
/// of its login: judging one takes about a millisecond, and the apps ask for
/// the reports at every change. No password is kept here.
static JUDGED: LazyLock<Mutex<HashMap<[u8; 32], Strength>>> = LazyLock::new(Mutex::default);

fn strength(login: &Login) -> Strength {
    let known = known(login);
    let mut hash = Sha256::new();
    for part in std::iter::once(&login.password).chain(&known) {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    let key: [u8; 32] = hash.finalize().into();
    if let Some(judged) = JUDGED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(&key) {
        return judged.clone();
    }
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    let judged = zxcvbn(&login.password, &known);
    // What the easiest guess is made of, each kind said once, in the password's order.
    let mut made_of: Vec<&str> = Vec::new();
    for piece in judged.sequence() {
        let kind = match &piece.pattern {
            // The crate does not let its list of dictionaries out, only their names.
            MatchPattern::Dictionary(word) => match format!("{:?}", word.dictionary_name).as_str() {
                "UserInputs" => "the login's own username, site or name",
                "Passwords" => "a common password",
                "FemaleNames" | "MaleNames" | "Surnames" => "a name",
                _ => "a common word",
            },
            MatchPattern::Spatial(_) => "a keyboard pattern",
            MatchPattern::Repeat(_) => "repeated characters",
            MatchPattern::Sequence(_) => "a run like abc or 123",
            MatchPattern::Regex(_) => "a year",
            MatchPattern::Date(_) => "a date",
            // Whatever is left has no pattern; alone, it is only too short.
            _ => "a few more characters",
        };
        if !made_of.contains(&kind) {
            made_of.push(kind);
        }
    }
    let reason = if made_of == ["a few more characters"] || made_of.is_empty() {
        "Too short to be hard to guess".to_string()
    } else {
        let said = made_of.join(" plus ");
        said[..1].to_uppercase() + &said[1..]
    };
    let strength = Strength { score: u8::from(judged.score()), guesses: judged.guesses(), reason };
    JUDGED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(key, strength.clone());
    strength
}

/// Logins whose password is too short or easy to guess, the weakest first. A login
/// without a password has none to judge. No password is in what it says,
/// only in the logins themselves.
fn weak(logins: &[Login]) -> Report {
    let mut found: Vec<(Strength, &Login)> = logins
        .iter()
        .filter(|login| !login.password.is_empty())
        .map(|login| (strength(login), login))
        .filter(|(strength, login)| strength.score < STRONG_ENOUGH || login.password.chars().count() < MIN_LENGTH)
        .collect();
    found.sort_by_key(|(strength, _)| (strength.score, strength.guesses));
    let groups: Vec<Group> = found
        .into_iter()
        .map(|(strength, login)| Group {
            title: format!(
                "{} · score {} of 4",
                match strength.score {
                    0 => "Very weak",
                    1 => "Weak",
                    2 => "Fair",
                    _ => "Too short",
                },
                strength.score
            ),
            detail: if strength.score < STRONG_ENOUGH {
                format!("{}. Change it for a longer, random one.", strength.reason)
            } else {
                format!("Use a random password with at least {MIN_LENGTH} characters.")
            },
            logins: vec![login.clone()],
        })
        .collect();
    Report {
        id: "weak".into(),
        title: "Weak passwords".into(),
        about: format!(
            "Passwords shorter than {MIN_LENGTH} characters or with a zxcvbn score below {STRONG_ENOUGH} out of 4 are listed, weakest first. The score estimates how easy a password is to guess using common words, names, dates, keyboard patterns, and the login's username and site."
        ),
        summary: if groups.is_empty() {
            "No weak passwords found.".into()
        } else {
            format!("{}.", count(groups.len(), "weak password", "weak passwords"))
        },
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use crate::vault::Typed;

    fn typed(name: &str, username: &str, password: &str, url: &str) -> Typed {
        Typed {
            name: name.into(),
            username: username.into(),
            password: password.into(),
            url: url.into(),
            ..Typed::default()
        }
    }

    #[test]
    fn duplicates_are_found() {
        let mut replica = Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap();
        let report = |replica: &Replica| replica.login_reports().into_iter().find(|r| r.id == "duplicates").unwrap();
        assert_eq!(report(&replica).summary, "No duplicates found.");

        // The same login twice, once as another password manager wrote it.
        replica.save_login(None, &typed("Bank", "Ann", "one", "https://www.bank.example/login"), 1).unwrap();
        replica.save_login(None, &typed("", "ann", "one", "bank.example"), 1).unwrap();
        // A password three logins share; two of them are one login saved twice.
        replica.save_login(None, &typed("Shop", "ann", "shared", "shop.example"), 1).unwrap();
        replica.save_login(None, &typed("Shop (old)", "ann", "shared", "shop.example"), 1).unwrap();
        replica.save_login(None, &typed("Mail", "ann", "shared", "mail.example"), 1).unwrap();
        // One account by its email alone, saved twice; another by its phone is not the same.
        let by = |email: &str, phone: &str| Typed {
            email: email.into(),
            phone: phone.into(),
            ..typed("", "", "", "news.example")
        };
        replica.save_login(None, &by("Ann@example.org", ""), 1).unwrap();
        replica.save_login(None, &by("ann@example.org", "+41 79 000"), 1).unwrap();
        replica.save_login(None, &by("", "+41 79 000"), 1).unwrap();
        // Nothing to say about these: logins without a password, one of its own, one in the bin.
        replica.save_login(None, &typed("", "", "", "a.example"), 1).unwrap();
        replica.save_login(None, &typed("", "x", "", "b.example"), 1).unwrap();
        replica.save_login(None, &typed("Wifi", "", "own", ""), 1).unwrap();
        let binned = replica.save_login(None, &typed("Gone", "x", "own", "gone.example"), 1).unwrap();
        replica.trash_login(&binned, 2).unwrap();

        let found = report(&replica);
        assert_eq!(found.summary, "3 logins saved more than once, 1 password used by more than one login.");
        let said: Vec<_> = found.groups.iter().map(|g| (g.title.as_str(), g.logins.len())).collect();
        assert_eq!(
            said,
            [
                ("bank.example · ann", 2),
                ("news.example · ann@example.org", 2),
                ("shop.example · ann", 2),
                ("One password, 3 logins", 3)
            ]
        );
        assert!(found.groups[0].detail.contains("the same password"));
        let all =
            serde_json::to_string(&found.groups.iter().map(|g| (&g.title, &g.detail)).collect::<Vec<_>>()).unwrap();
        assert!(!all.contains("shared") && !found.summary.contains("one."), "no password is in the words");

        // A changed password is no longer shared; the login saved twice still is.
        let mail = replica.find_logins("mail")[0].id.clone();
        replica.save_login(Some(&mail), &typed("Mail", "ann", "its own", "mail.example"), 3).unwrap();
        let shop = replica.find_logins("old")[0].id.clone();
        replica.save_login(Some(&shop), &typed("Shop (old)", "ann", "older", "shop.example"), 3).unwrap();
        let found = report(&replica);
        assert_eq!(found.summary, "3 logins saved more than once.");
        assert!(found.groups[2].detail.contains("different passwords"));
    }

    #[test]
    fn short_passwords_are_listed_even_with_high_scores() {
        let mut replica = Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap();
        for (name, password) in [("Eleven", "vR7#kq2Lw9é"), ("Twelve", "vR7#kq2Lw9éx")] {
            replica.save_login(None, &typed(name, "ann", password, "example.org"), 1).unwrap();
        }
        let report = replica.login_reports().into_iter().find(|r| r.id == "weak").unwrap();
        assert_eq!(report.groups.len(), 1);
        let group = &report.groups[0];
        assert_eq!(group.logins[0].name, "Eleven");
        assert!(strength(&group.logins[0]).score >= STRONG_ENOUGH);
        assert!(group.title.starts_with("Too short"));
        assert!(group.detail.contains("12 characters"));
    }

    #[test]
    fn weak_passwords_are_found() {
        let mut replica = Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap();
        let report = |replica: &Replica| replica.login_reports().into_iter().find(|r| r.id == "weak").unwrap();
        assert_eq!(report(&replica).summary, "No weak passwords found.");

        replica.save_login(None, &typed("Fair", "ann", "Summer2024!", "fair.example"), 1).unwrap();
        replica.save_login(None, &typed("Worst", "ann", "password", "worst.example"), 1).unwrap();
        replica.save_login(None, &typed("Keys", "ann", "zxcvfr4321", "keys.example"), 1).unwrap();
        replica.save_login(None, &typed("Own", "annabella", "mybankannabella", "https://mybank.example"), 1).unwrap();
        replica.save_login(None, &typed("Name", "ann", "jennifer1987", "name.example"), 1).unwrap();
        replica.save_login(None, &typed("Short", "ann", "k9$Zq", "short.example"), 1).unwrap();
        // A login with a key for one-time codes is judged like any other.
        let with_code = Typed { totp: "JBSWY3DPEHPK3PXP".into(), ..typed("Code", "ann", "abc123", "code.example") };
        replica.save_login(None, &with_code, 1).unwrap();
        // Nothing to say about these: a strong one, one without a password, a card, one in the bin.
        replica.save_login(None, &typed("Strong", "ann", "vR7#kq2Lw9!xTz4m", "strong.example"), 1).unwrap();
        replica.save_login(None, &typed("Words", "ann", "correct horse battery staple", "words.example"), 1).unwrap();
        replica.save_login(None, &typed("None", "ann", "", "none.example"), 1).unwrap();
        let binned = replica.save_login(None, &typed("Gone", "x", "password", "gone.example"), 1).unwrap();
        replica.trash_login(&binned, 2).unwrap();

        let found = report(&replica);
        assert_eq!(found.summary, "7 weak passwords.");
        let said: Vec<_> =
            found.groups.iter().map(|g| (g.logins[0].name.as_str(), g.title.as_str(), g.detail.as_str())).collect();
        // The weakest first.
        let scores: Vec<_> = found.groups.iter().map(|g| g.title.clone()).collect();
        let mut sorted = scores.clone();
        sorted.sort_by_key(|title| title.chars().find(char::is_ascii_digit));
        assert_eq!(scores, sorted, "{said:?}");
        let of = |name: &str| *said.iter().find(|(n, _, _)| *n == name).unwrap_or_else(|| panic!("{name} in {said:?}"));
        assert_eq!(of("Worst").1, "Very weak · score 0 of 4");
        assert_eq!(of("Worst").2, "A common password. Change it for a longer, random one.");
        assert!(of("Fair").2.starts_with("A common password plus a few more characters."), "{said:?}");
        assert!(of("Name").2.starts_with("A name plus a year."), "{said:?}");
        assert!(of("Short").2.starts_with("Too short to be hard to guess."), "{said:?}");
        assert!(of("Keys").2.starts_with("A keyboard pattern"), "{said:?}");
        assert!(of("Own").2.contains("he login's own username, site or name"), "{said:?}");
        assert!(found.groups.iter().all(|g| g.logins.len() == 1));
        let all =
            serde_json::to_string(&found.groups.iter().map(|g| (&g.title, &g.detail)).collect::<Vec<_>>()).unwrap();
        for password in ["Summer", "2024", "zxcv", "abc123", "annabella", "jennifer", "1987"] {
            assert!(!all.contains(password), "no password is in the words");
        }

        // A password changed for a good one leaves the report.
        let worst = replica.find_logins("worst")[0].id.clone();
        replica.save_login(Some(&worst), &typed("Worst", "ann", "hK8$pW3nQz!7Lm2c", "worst.example"), 3).unwrap();
        assert_eq!(report(&replica).summary, "6 weak passwords.");
    }
}
