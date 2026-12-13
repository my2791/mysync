//! The password vault: logins kept beside the notes.
//!
//! A login is an encrypted item like a note, of its own kind, so the notes
//! apps never see one and the vault never sees a note. What a login is, how a
//! password is made up, what an authenticator would show and how another
//! password manager's file is read are decided here, once.
//!
//! The vault also keeps payment cards, identities and notes. Each is stored
//! as a login that says what it is (`type`), so the bin, the history and the
//! sync treat it like any other; what it holds beside a name and notes is a
//! list of [`Detail`]s that is written down here, for every app to show.
//!
//! A passkey is kept the same way (`crate::passkeys`): an entry of its own,
//! made by a site and not by hand, of which only the name and the notes are
//! a person's to change.
//! An SSH key is one more of these: the server it opens and the pair of keys.

use crate::crypto;
use crate::import::Summary;
use crate::merge::Fields;
use crate::notes::TRASHED;
use crate::passkeys::{self, Material};
use crate::replica::{Content, ItemView};
use crate::{Error, Replica, Result};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KIND: &str = "login";
/// The field that says what an entry is, when it is not a login.
const TYPE: &str = "type";
pub const LOGIN: &str = "login";
pub const CARD: &str = "card";
pub const IDENTITY: &str = "identity";
pub const NOTE: &str = "note";
pub const PASSKEY: &str = "passkey";
pub const SSH: &str = "ssh";

/// What a card holds: the field it is kept in, what to call it, and whether
/// it is hidden until asked for.
const CARD_LINES: &[(&str, &str, bool)] = &[
    ("cardholder", "Cardholder", false),
    ("brand", "Brand", false),
    ("number", "Number", true),
    ("expMonth", "Expiry month", false),
    ("expYear", "Expiry year", false),
    ("code", "Security code", true),
];

/// What an identity holds.
const IDENTITY_LINES: &[(&str, &str, bool)] = &[
    (FULL_NAME, "Full name", false),
    ("ssn", "Social security number", true),
    ("passportNumber", "Passport number", true),
    ("passportIssued", "Passport issue date", false),
    ("passportExpires", "Passport expiry date", false),
    ("taxRegistryNumber", "Tax registry number", true),
    ("taxId", "Tax ID", true),
];
const FULL_NAME: &str = "fullName";

/// The name of an identity was once kept in parts; one that still is reads as one name.
const IDENTITY_NAME_PARTS: &[&str] = &["firstName", "middleName", "lastName"];

/// What an identity once held and no longer asks for. What is still written
/// in one of these is read as part of the notes, and is kept there the next
/// time the identity is saved, so nothing that was filled in is lost.
const IDENTITY_PAST_LINES: &[(&str, &str)] = &[
    ("title", "Title"),
    ("identityUsername", "Username"),
    ("company", "Company"),
    ("email", "Email"),
    ("phone", "Phone"),
    ("address1", "Address"),
    ("address2", "Address, line 2"),
    ("address3", "Address, line 3"),
    ("city", "City"),
    ("state", "State or province"),
    ("postalCode", "Postal code"),
    ("country", "Country"),
    ("licenseNumber", "Licence number"),
];

/// The parts of a name as one name.
fn full_name_of(value: impl Fn(&str) -> String) -> String {
    let parts: Vec<String> = IDENTITY_NAME_PARTS.iter().map(|key| value(key).trim().to_string()).collect();
    parts.iter().filter(|part| !part.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ")
}

/// The notes of an identity with what it no longer has a line for written under them.
fn with_past_lines(notes: &str, value: impl Fn(&str) -> String) -> String {
    let mut all = notes.trim_end().to_string();
    for (key, label) in IDENTITY_PAST_LINES {
        let value = value(key);
        if !value.trim().is_empty() {
            if !all.is_empty() {
                all.push('\n');
            }
            all.push_str(&format!("{label}: {}", value.trim()));
        }
    }
    all
}

/// What an SSH key holds: the server it is for, the pair, and the server's
/// own key (as in a `known_hosts` file, without the name), which an app with
/// an SSH client built in remembers from the first time it connects.
const SSH_LINES: &[(&str, &str, bool)] = &[
    ("host", "Host", false),
    ("port", "Port", false),
    ("sshUsername", "Username", false),
    ("publicKey", "Public key", false),
    (PRIVATE_KEY, "Private key", true),
    ("hostKey", "Server key", false),
];
const PRIVATE_KEY: &str = "privateKey";

/// What an entry is, from what a file or an app calls it; anything unknown is a login.
fn kind_of(text: &str) -> &'static str {
    match text.trim().to_lowercase().as_str() {
        "card" => CARD,
        "identity" => IDENTITY,
        "note" | "securenote" => NOTE,
        "passkey" => PASSKEY,
        "ssh" | "sshkey" | "ssh key" => SSH,
        _ => LOGIN,
    }
}

fn lines_of(kind: &str) -> &'static [(&'static str, &'static str, bool)] {
    match kind_of(kind) {
        CARD => CARD_LINES,
        IDENTITY => IDENTITY_LINES,
        SSH => SSH_LINES,
        _ => &[],
    }
}

/// One line of a card, an identity or an SSH key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
    /// Which line it is: `number`, `fullName`.
    pub key: String,
    /// What to call it.
    pub label: String,
    pub value: String,
    /// Hidden until asked for, and never searched.
    pub secret: bool,
    /// Runs over many lines, as a private key does: it wants a box, not a line.
    pub long: bool,
}

/// The lines an entry of this kind has, all empty: what a form for a new one asks.
/// A login and a note have none.
pub fn details_of(kind: &str) -> Vec<Detail> {
    lines_of(kind)
        .iter()
        .map(|(key, label, secret)| Detail {
            key: (*key).into(),
            label: (*label).into(),
            value: String::new(),
            secret: *secret,
            long: *key == PRIVATE_KEY,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    pub id: String,
    /// What it is: `login`, `card`, `identity`, `note`, `ssh` or `passkey`.
    pub kind: String,
    /// What the user called it; may be empty.
    pub name: String,
    /// What to show as its name.
    pub title: String,
    /// What to show under its name in a list: whose login it is, which card.
    pub subtitle: String,
    /// The lines of a card or an identity, the empty ones too; none for a login or a note.
    pub details: Vec<Detail>,
    /// A passkey's is the account as its site wrote it, and its `url` the
    /// site: neither is typed, and neither can be changed.
    pub username: String,
    /// The email address and the phone number the account goes by, beside or
    /// instead of a username; a login's only.
    pub email: String,
    pub phone: String,
    /// What to sign in with: the username, without one the email, without that the phone.
    pub account: String,
    pub password: String,
    /// The address as typed.
    pub url: String,
    /// The site's name, taken from the address: `example.org`.
    pub host: String,
    /// The address to open: a login's site in a browser, or an SSH key's
    /// server (`ssh://ann@example.org`) in an SSH app; when there is one that can be.
    pub link: Option<String>,
    /// What a terminal takes to reach an SSH key's server: `ssh -p 2222 ann@example.org`.
    /// Empty when it is not an SSH key or names no server.
    pub command: String,
    /// The key for one-time codes, or the `otpauth://` address that carries it.
    pub totp: String,
    pub notes: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the login it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the login is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
    /// What its site calls a passkey; empty for anything else. Not shown.
    #[serde(skip)]
    pub credential_id: Vec<u8>,
}

/// The site's name in an address: no scheme, no path, no `www.`.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    host.strip_prefix("www.").unwrap_or(host).to_lowercase()
}

/// Only web addresses are opened; one typed without a scheme is taken as https.
fn link_of(url: &str) -> Option<String> {
    let lower = url.to_lowercase();
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        None
    } else if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(url.into())
    } else if url.contains(':')
        && !url.split(':').nth(1).is_some_and(|port| port.starts_with(|c: char| c.is_ascii_digit()))
    {
        None
    } else {
        Some(format!("https://{url}"))
    }
}

impl Login {
    pub fn read(id: &str, content: &Content, unsent: bool) -> Login {
        let string = |name: &str| content.fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        let name = string("name");
        // What has a passkey's key is a passkey, whatever else it says: a
        // device that knows none may have saved it as a login.
        let kind = if passkeys::is_one(&content.fields) { PASSKEY } else { kind_of(&string(TYPE)) };
        let kind = if kind == PASSKEY && !passkeys::is_one(&content.fields) { LOGIN } else { kind };
        let (url, username) = if kind == PASSKEY {
            (string(passkeys::RP_ID), string(passkeys::USER_NAME))
        } else {
            (string("url"), string("username"))
        };
        let host = host_of(&url);
        // An identity has an email and a phone of its own, among its lines.
        let own = |name: &str| if kind == LOGIN { string(name) } else { String::new() };
        let (email, phone) = (own("email"), own("phone"));
        let account = first_of(&[&username, &email, &phone]).to_string();
        let mut details = details_of(kind);
        for detail in &mut details {
            detail.value = string(&detail.key);
        }
        // An identity from before it had one name and fewer lines: its name
        // is put together, and what has no line any more reads as notes.
        let mut notes = string("notes");
        if kind == IDENTITY {
            if let Some(name) = details.iter_mut().find(|d| d.key == FULL_NAME && d.value.trim().is_empty()) {
                name.value = full_name_of(string);
            }
            notes = with_past_lines(&notes, string);
        }
        let detail = |key: &str| details.iter().find(|d| d.key == key).map_or("", |d| d.value.as_str());
        let joined = |parts: &[&str], with: &str| {
            parts.iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(with)
        };
        // Enough of a card's number to tell it from another, and no more.
        let digits: Vec<char> = detail("number").chars().filter(char::is_ascii_digit).collect();
        let ending = if digits.len() > 4 {
            format!("•••• {}", digits[digits.len() - 4..].iter().collect::<String>())
        } else {
            String::new()
        };
        let (named, subtitle) = match kind {
            CARD => ([detail("brand"), detail("cardholder")], joined(&[detail("brand"), &ending], " ")),
            IDENTITY => ([detail(FULL_NAME), ""], detail(FULL_NAME).trim().into()),
            NOTE => (["", ""], String::new()),
            // Told from a login of the same site at a glance.
            PASSKEY => ([host.as_str(), account.as_str()], joined(&["Passkey", &account], " · ")),
            SSH => ([detail("host"), detail("sshUsername")], joined(&[detail("sshUsername"), detail("host")], "@")),
            _ => ([host.as_str(), account.as_str()], if account.is_empty() { host.clone() } else { account.clone() }),
        };
        let title =
            std::iter::once(name.trim()).chain(named).find(|text| !text.is_empty()).unwrap_or("Untitled").to_string();
        let reach = if kind == SSH {
            crate::ssh::connection(detail("host"), detail("port"), detail("sshUsername"))
        } else {
            None
        };
        let (link, command) = match reach {
            Some(reach) => (Some(reach.link), reach.command),
            None => (link_of(&url), String::new()),
        };
        Login {
            id: id.into(),
            kind: kind.into(),
            title,
            subtitle,
            details,
            link,
            command,
            host,
            name,
            username,
            email,
            phone,
            account,
            password: string("password"),
            url,
            totp: string("totp"),
            notes,
            created_at: content.created_at,
            updated_at: content.updated_at,
            conflict_of: content.conflict_of.clone(),
            unsent,
            trashed_at: content.fields.get(TRASHED).and_then(Value::as_i64),
            credential_id: passkeys::credential_id(&content.fields),
        }
    }

    fn of(item: &ItemView) -> Login {
        Login::read(&item.id, &item.content, item.dirty)
    }

    fn is_blank(&self) -> bool {
        [&self.name, &self.username, &self.email, &self.phone, &self.password, &self.url, &self.totp, &self.notes]
            .into_iter()
            .chain(self.details.iter().map(|detail| &detail.value))
            .all(|text| text.trim().is_empty())
    }

    /// Whether every word of a search is somewhere in the login. The password
    /// is not searched: typing part of one must not show which login has it.
    fn has(&self, words: &[String]) -> bool {
        let mut all =
            format!("{}\n{}\n{}\n{}\n{}\n{}", self.name, self.username, self.email, self.phone, self.url, self.notes);
        // Nor is what a card or an identity hides.
        for detail in self.details.iter().filter(|detail| !detail.secret) {
            all.push('\n');
            all.push_str(&detail.value);
        }
        let all = all.to_lowercase();
        words.iter().all(|word| all.contains(word))
    }
}

/// What a person fills in for a login, or for a card, an identity or a note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Typed {
    /// What it is: `login`, `card`, `identity`, `note` or `ssh`. Left empty, a new
    /// entry is a login and one that is changed stays what it was.
    pub kind: String,
    /// The lines of a card or an identity; one that is left out stays as it was.
    pub details: Vec<Detail>,
    pub name: String,
    pub username: String,
    pub email: String,
    pub phone: String,
    pub password: String,
    pub url: String,
    pub totp: String,
    pub notes: String,
    /// What makes a passkey. Never typed: a site's request or a file brings it.
    #[serde(skip)]
    pub passkey: Option<Material>,
}

/// The first of them that says something.
fn first_of<'a>(texts: &[&'a str]) -> &'a str {
    texts.iter().map(|text| text.trim()).find(|text| !text.is_empty()).unwrap_or_default()
}

impl Typed {
    /// Tidied, as an entry of `kind` is stored. The password stays exactly as typed.
    fn fields(&self, kind: &str) -> Result<Vec<(&'static str, String)>> {
        let mut fields = vec![("name", self.name.trim().into()), ("notes", self.notes.trim_end().into())];
        if kind != LOGIN {
            // What makes a login is not asked of a card: it stays as it is.
            for (key, ..) in lines_of(kind) {
                if let Some(detail) = self.details.iter().find(|detail| detail.key == *key) {
                    let value = if *key == PRIVATE_KEY {
                        crate::ssh::tidy_private_key(&detail.value)
                    } else {
                        detail.value.trim().into()
                    };
                    fields.push((key, value));
                }
            }
            // A private key that says what its public key is fills that in,
            // when it was left empty: pasting the one is enough.
            let typed = |key: &str| fields.iter().find(|(name, _)| *name == key).map(|(_, value)| value.clone());
            if let (Some(public), Some(private)) = (typed("publicKey"), typed(PRIVATE_KEY)) {
                if public.is_empty() {
                    if let Some(found) = crate::ssh::public_key_of(&private) {
                        fields.retain(|(name, _)| *name != "publicKey");
                        fields.push(("publicKey", found));
                    }
                }
            }
            if let Some(passkey) = self.passkey.as_ref().filter(|_| kind == PASSKEY) {
                fields.extend(passkey.fields());
            }
            return Ok(fields);
        }
        let totp = self.totp.trim();
        if !totp.is_empty() && Totp::parse(totp).is_none() {
            return Err(Error::Refused(
                "the key for one-time codes cannot be read: it is letters and the digits 2 to 7, or an address that starts with otpauth://".into(),
            ));
        }
        fields.extend([
            ("username", self.username.trim().into()),
            ("email", self.email.trim().into()),
            ("phone", self.phone.trim().into()),
            ("password", self.password.clone()),
            ("url", self.url.trim().into()),
            ("totp", totp.into()),
        ]);
        Ok(fields)
    }

    fn detail(&self, key: &str) -> &str {
        self.details.iter().find(|detail| detail.key == key).map_or("", |detail| detail.value.trim())
    }

    /// What tells one entry from another when a file is imported twice.
    fn same_as(&self, login: &Login) -> bool {
        // A passkey is the one its site knows by this name, whatever it is called here.
        if let Some(passkey) = &self.passkey {
            return login.kind == PASSKEY && login.credential_id == passkey.credential_id;
        }
        kind_of(&self.kind) == login.kind
            && self.name.trim() == login.name
            // A file has one column for all three, so an email that went out as the
            // username is the same login when it comes back.
            && first_of(&[&self.username, &self.email, &self.phone]) == login.account
            && self.password == login.password
            && self.url.trim() == login.url
            // A card, an identity or a note is what is written in it.
            && (login.kind == LOGIN
                || (self.notes.trim_end() == login.notes
                    && login.details.iter().all(|detail| self.detail(&detail.key) == detail.value.trim())))
    }
}

impl Replica {
    fn every_login(&self) -> impl Iterator<Item = Login> {
        self.list().into_iter().filter(|item| item.content.kind == KIND).map(|item| Login::of(&item))
    }

    /// Every login that is not in the bin, by name.
    pub fn logins(&self) -> Vec<Login> {
        let mut logins: Vec<Login> = self.every_login().filter(|login| login.trashed_at.is_none()).collect();
        logins.sort_by(|a, b| {
            (a.title.to_lowercase(), &a.account, &a.id).cmp(&(b.title.to_lowercase(), &b.account, &b.id))
        });
        logins
    }

    /// The logins in the bin, the most recently binned first.
    pub fn login_bin(&self) -> Vec<Login> {
        let mut logins: Vec<Login> = self.every_login().filter(|login| login.trashed_at.is_some()).collect();
        logins.sort_by_key(|login| std::cmp::Reverse(login.trashed_at));
        logins
    }

    pub fn login(&self, id: &str) -> Option<Login> {
        self.get(id).filter(|item| item.content.kind == KIND).map(|item| Login::of(&item))
    }

    /// The logins a search finds: those with every word of it in their name,
    /// username, email, phone, address or notes. An empty search finds them all.
    pub fn find_logins(&self, text: &str) -> Vec<Login> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        self.logins().into_iter().filter(|login| login.has(&words)).collect()
    }

    /// Writes a login: a new one without `id`, else that one changed. Fields
    /// a later version of an app may have added are kept. Says which login it is.
    pub fn save_login(&mut self, id: Option<&str>, typed: &Typed, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => {
                self.get(id).filter(|item| item.content.kind == KIND).ok_or(Error::NotFound(id.into()))?.content.fields
            }
            None => Fields::new(),
        };
        let kind = if passkeys::is_one(&fields) {
            // A passkey stays one, whatever the form says it is.
            PASSKEY
        } else if typed.kind.trim().is_empty() {
            kind_of(fields.get(TYPE).and_then(Value::as_str).unwrap_or_default())
        } else {
            kind_of(&typed.kind)
        };
        if kind == PASSKEY && !passkeys::is_one(&fields) && (id.is_some() || typed.passkey.is_none()) {
            return Err(Error::Refused(
                "a passkey cannot be typed in: the site makes it, when you choose myvault to save it on an iPhone or iPad".into(),
            ));
        }
        // A login is one that does not say what it is, as every login was before there were cards.
        if kind == LOGIN {
            fields.remove(TYPE);
        } else {
            fields.insert(TYPE.into(), kind.into());
        }
        if kind == IDENTITY {
            // What an identity no longer has a line for is in its notes by now,
            // as they were read, and its name is one name: the old places are
            // emptied, so that nothing is written twice.
            let stored = |key: &str| fields.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
            if stored(FULL_NAME).trim().is_empty() {
                let name = full_name_of(stored);
                if !name.is_empty() {
                    fields.insert(FULL_NAME.into(), name.into());
                }
            }
            let past = IDENTITY_NAME_PARTS.iter().chain(IDENTITY_PAST_LINES.iter().map(|(key, _)| key));
            for key in past {
                if let Some(value) = fields.get_mut(*key) {
                    *value = "".into();
                }
            }
        }
        for (name, value) in typed.fields(kind)? {
            fields.insert(name.into(), value.into());
        }
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(KIND, fields, now),
        }
    }

    /// Deleting a login puts it in the bin, on every device; it stays there
    /// until it is restored or the bin is emptied. One with nothing in it goes at once.
    /// Makes a login what it was in an earlier version, given as what was
    /// filled in then. That is one more change: the versions in between
    /// stay in the history.
    pub fn revert_login(&mut self, id: &str, version: &Typed, now: i64) -> Result<()> {
        self.login(id).ok_or_else(|| Error::NotFound(id.into()))?;
        self.save_login(Some(id), version, now).map(|_| ())
    }

    /// What to tell the user of the vault about a sync; empty when nothing.
    /// Only what touched a login is the vault's to say.
    pub fn login_sync_notice(&self, outcome: &crate::SyncOutcome) -> String {
        let login = |id: &String| self.login(id).is_some();
        if outcome.conflicts.iter().any(|c| login(&c.id) || login(&c.copy_id)) {
            "A login was changed on two devices at once. Both versions were kept; look for “Conflict copy”.".into()
        } else if outcome.refused.iter().any(login) {
            "The server offered a deletion or an older version of a login that did not come from your devices. Your version was kept.".into()
        } else {
            crate::notes::rolled_back_notice(outcome)
        }
    }

    pub fn trash_login(&mut self, id: &str, now: i64) -> Result<()> {
        let item = self.get(id).filter(|item| item.content.kind == KIND).ok_or(Error::NotFound(id.into()))?;
        if Login::of(&item).is_blank() {
            return self.delete(id, now);
        }
        let mut fields = item.content.fields;
        fields.insert(TRASHED.into(), now.into());
        self.update(id, fields, now).map(|_| ())
    }

    /// Takes a login back out of the bin.
    pub fn restore_login(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields =
            self.get(id).filter(|item| item.content.kind == KIND).ok_or(Error::NotFound(id.into()))?.content.fields;
        fields.remove(TRASHED);
        self.update(id, fields, now).map(|_| ())
    }

    /// Deletes the logins in the bin for good; the only way a login with
    /// something in it is ever deleted. Notes in the bin are not touched.
    pub fn empty_login_bin(&mut self, now: i64) -> Result<usize> {
        let bin = self.login_bin();
        for login in &bin {
            self.delete(&login.id, now)?;
        }
        Ok(bin.len())
    }

    fn fresh<'a>(&self, file: &'a LoginFile) -> Vec<&'a Typed> {
        let here: Vec<Login> = self.every_login().collect();
        let mut fresh: Vec<&Typed> = Vec::new();
        for login in &file.logins {
            if !here.iter().any(|known| login.same_as(known)) && !fresh.contains(&login) {
                fresh.push(login);
            }
        }
        fresh
    }

    /// What importing the file would do, in words.
    pub fn login_import_summary(&self, file: &LoginFile) -> Summary {
        let fresh = self.fresh(file);
        let only_logins = |entries: &[&Typed]| entries.iter().all(|entry| kind_of(&entry.kind) == LOGIN);
        let bad_passkeys = file.bad_passkeys;
        let action = if fresh.is_empty() {
            "Nothing new to import".into()
        } else if only_logins(&fresh) {
            format!("Import {}", count(fresh.len(), "login", "logins"))
        } else {
            format!("Import {}", count(fresh.len(), "item", "items"))
        };
        let fresh = fresh.len();
        let of = |kind: &str| file.logins.iter().filter(|entry| kind_of(&entry.kind) == kind).count();
        let mut kinds: Vec<String> = [
            (of(LOGIN), "login", "logins"),
            (of(CARD), "card", "cards"),
            (of(IDENTITY), "identity", "identities"),
            (of(NOTE), "note", "notes"),
            (of(PASSKEY), "passkey", "passkeys"),
            (of(SSH), "SSH key", "SSH keys"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| count(n, one, many))
        .collect();
        if kinds.is_empty() {
            kinds.push(count(0, "login", "logins"));
        }
        let known = file.logins.len() - fresh;
        let facts = [
            (known, format!("{} already here and will be left alone.", count(known, "is", "are"))),
            (
                file.skipped,
                format!(
                    "{} of a kind the vault does not keep and will be skipped.",
                    count(file.skipped, "entry is", "entries are")
                ),
            ),
            (
                file.bad_keys,
                format!(
                    "{} a key for one-time codes that cannot be read; the key is kept in the login's notes.",
                    count(file.bad_keys, "login has", "logins have")
                ),
            ),
            (
                bad_passkeys,
                format!(
                    "{} a key that cannot be read and will be skipped.",
                    count(bad_passkeys, "passkey has", "passkeys have")
                ),
            ),
        ];
        Summary {
            headline: format!("{} in this file.", kinds.join(", ")),
            facts: facts.into_iter().filter(|(n, _)| *n > 0).map(|(_, fact)| fact).collect(),
            fresh,
            action,
        }
    }

    /// Brings in the logins of the file that are not here yet; says how many.
    /// A login that is here already, in the bin or not, is left alone, so the
    /// same file can be imported twice.
    pub fn import_logins(&mut self, file: &LoginFile, now: i64) -> Result<usize> {
        let fresh: Vec<Typed> = self.fresh(file).into_iter().cloned().collect();
        for login in &fresh {
            self.save_login(None, login, now)?;
        }
        Ok(fresh.len())
    }

    /// Every login that is not in the bin as a CSV file, in the columns
    /// Bitwarden uses, which most password managers read. Nothing in it is encrypted.
    /// Such a file has logins and notes only, so a card, an identity or an SSH key is
    /// written as a note with its lines on top. It has one column for who
    /// signs in: the username, or without one the email or the phone. What
    /// does not fit there is written on top of the notes, so nothing is lost.
    /// A passkey is not written: its key stays in the vault, and no other
    /// password manager reads one from such a file. A final namespaced column
    /// marks leading apostrophes added to keep spreadsheet programs from
    /// interpreting a cell as a formula; importing this file removes them again.
    pub fn export_logins_csv(&self) -> String {
        let mut file = String::from(
            "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp,",
        );
        file.push_str(CSV_ESCAPE_COLUMN);
        file.push('\n');
        for login in self.logins().into_iter().filter(|login| login.kind != PASSKEY) {
            let mut notes = String::new();
            for detail in login.details.iter().filter(|detail| !detail.value.is_empty()) {
                notes.push_str(&format!("{}: {}\n", detail.label, detail.value));
            }
            for (label, value) in [("Email", &login.email), ("Phone", &login.phone)] {
                if !value.is_empty() && *value != login.account {
                    notes.push_str(&format!("{label}: {value}\n"));
                }
            }
            notes.push_str(&login.notes);
            let row = [
                "",
                "",
                if login.kind == LOGIN { "login" } else { "note" },
                &login.name,
                notes.trim_end(),
                "",
                "",
                &login.url,
                &login.account,
                &login.password,
                &login.totp,
                CSV_ESCAPE_VERSION,
            ];
            file.push_str(&row.map(csv_cell).join(","));
            file.push('\n');
        }
        file
    }
}

/// "1 login", "3 logins".
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

const CSV_ESCAPE_COLUMN: &str = "mysync_csv_escape";
const CSV_ESCAPE_VERSION: &str = "1";

fn csv_cell(text: &str) -> String {
    // Spreadsheet programs may ignore leading whitespace, control characters
    // or a byte-order mark before deciding that a cell is a formula.
    let first = text.chars().next();
    let visible = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let formula = matches!(visible.chars().next(), Some('=' | '+' | '-' | '@'));
    // Apostrophes are escaped too, reserving one as a reversible prefix.
    let prefixed;
    let text = if formula || first.is_some_and(char::is_control) || first == Some('\'') {
        prefixed = format!("'{text}");
        &prefixed
    } else {
        text
    };
    if text.contains([',', '"', '\n', '\r']) || text.trim() != text {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into()
    }
}

fn unescape_csv_cell(mut text: String, escaped: bool) -> String {
    if escaped && text.starts_with('\'') {
        text.remove(0);
    }
    text
}

/// What changed between two versions of a login, in words.
pub fn what_changed(deleted: bool, login: Option<&Login>, older: Option<Option<&Login>>) -> String {
    let Some(login) = login else {
        return if deleted { "Deleted" } else { "Cannot be read" }.into();
    };
    let older = match older {
        None => return "Created".into(),
        Some(None) => return "Restored".into(),
        Some(Some(older)) => older,
    };
    let pairs = [
        ("name", &login.name, &older.name),
        ("username", &login.username, &older.username),
        ("email", &login.email, &older.email),
        ("phone", &login.phone, &older.phone),
        ("password", &login.password, &older.password),
        ("website", &login.url, &older.url),
        ("one-time code key", &login.totp, &older.totp),
    ];
    let mut parts: Vec<String> =
        pairs.iter().filter(|(_, new, old)| new != old).map(|(name, ..)| (*name).to_string()).collect();
    // The lines of a card or an identity, by what they are called; never what is in them.
    for detail in &login.details {
        let before = older.details.iter().find(|old| old.key == detail.key).map_or("", |old| old.value.as_str());
        if detail.value != before {
            parts.push(detail.label.to_lowercase());
        }
    }
    if login.notes != older.notes {
        parts.push("notes".into());
    }
    if login.trashed_at.is_some() != older.trashed_at.is_some() {
        parts.push(if login.trashed_at.is_some() { "put in the bin" } else { "taken out of the bin" }.into());
    }
    if parts.is_empty() {
        "No visible change".into()
    } else {
        format!("Changed: {}", parts.join(", "))
    }
}

// ---- Making up passwords ----

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &str = "0123456789";
const SYMBOLS: &str = "!@#$%^&*-_=+?";

/// How a password is made up. Small letters are always in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct PasswordOptions {
    pub length: usize,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        PasswordOptions { length: 20, upper: true, digits: true, symbols: true }
    }
}

/// A number below `below`, every one as likely as any other.
fn random_below(below: usize) -> Result<usize> {
    let below = below as u32;
    // Numbers from the uneven top of the range are thrown away.
    let limit = u32::MAX - u32::MAX % below;
    loop {
        let n = u32::from_be_bytes(crypto::random_bytes::<4>()?);
        if n < limit {
            return Ok((n % below) as usize);
        }
    }
}

/// A random password of 8 to 128 characters, with at least one character of
/// every kind that was asked for.
pub fn generate_password(options: &PasswordOptions) -> Result<String> {
    let mut kinds = vec![LOWER];
    for (wanted, kind) in [(options.upper, UPPER), (options.digits, DIGITS), (options.symbols, SYMBOLS)] {
        if wanted {
            kinds.push(kind);
        }
    }
    let all: Vec<char> = kinds.concat().chars().collect();
    let length = options.length.clamp(8, 128);
    loop {
        let mut password = String::with_capacity(length);
        for _ in 0..length {
            password.push(all[random_below(all.len())?]);
        }
        // Trying again until every kind is there keeps every such password as likely as any other.
        if kinds.iter().all(|kind| password.chars().any(|c| kind.contains(c))) {
            return Ok(password);
        }
    }
}

// ---- One-time codes ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hash {
    Sha1,
    Sha256,
    Sha512,
}

/// What an authenticator app keeps for one account (RFC 6238).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Totp {
    secret: Vec<u8>,
    digits: u32,
    period: u64,
    hash: Hash,
}

/// The code to type now, and for how long it is good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Code {
    pub code: String,
    pub seconds_left: u64,
    pub period: u64,
}

/// Base32 as authenticator keys are written: any case, with or without
/// spaces, dashes and padding.
fn base32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0u32, 0u32);
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '=') {
        let value = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        held = (held << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten();
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Totp {
    /// Reads a key as typed, or the `otpauth://totp/…` address a QR code holds.
    pub fn parse(text: &str) -> Option<Totp> {
        let text = text.trim();
        let mut totp = Totp { secret: Vec::new(), digits: 6, period: 30, hash: Hash::Sha1 };
        let Some(rest) = text.strip_prefix("otpauth://") else {
            totp.secret = base32(text)?;
            return Some(totp);
        };
        let (path, query) = rest.split_once('?')?;
        if !path.to_lowercase().starts_with("totp") {
            return None;
        }
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = percent_decode(value);
            match name.to_lowercase().as_str() {
                "secret" => totp.secret = base32(&value)?,
                "digits" => totp.digits = value.parse().ok().filter(|digits| (6..=8).contains(digits))?,
                "period" => totp.period = value.parse().ok().filter(|period| (1..=3600).contains(period))?,
                "algorithm" => {
                    totp.hash = match value.to_uppercase().as_str() {
                        "SHA1" => Hash::Sha1,
                        "SHA256" => Hash::Sha256,
                        "SHA512" => Hash::Sha512,
                        _ => return None,
                    }
                }
                _ => {}
            }
        }
        (!totp.secret.is_empty()).then_some(totp)
    }

    /// `now` is milliseconds since 1970.
    pub fn code(&self, now: i64) -> Code {
        let seconds = (now.max(0) / 1000) as u64;
        let counter = (seconds / self.period).to_be_bytes();
        fn mac<M: Mac + hmac::digest::KeyInit>(secret: &[u8], counter: &[u8]) -> Vec<u8> {
            let mut mac = <M as Mac>::new_from_slice(secret).expect("any length of key");
            mac.update(counter);
            mac.finalize().into_bytes().to_vec()
        }
        let hash = match self.hash {
            Hash::Sha1 => mac::<Hmac<sha1::Sha1>>(&self.secret, &counter),
            Hash::Sha256 => mac::<Hmac<sha2::Sha256>>(&self.secret, &counter),
            Hash::Sha512 => mac::<Hmac<sha2::Sha512>>(&self.secret, &counter),
        };
        let at = (hash[hash.len() - 1] & 0x0f) as usize;
        let number = u32::from_be_bytes([hash[at] & 0x7f, hash[at + 1], hash[at + 2], hash[at + 3]]);
        Code {
            code: format!("{:0width$}", number % 10u32.pow(self.digits), width = self.digits as usize),
            seconds_left: self.period - seconds % self.period,
            period: self.period,
        }
    }
}

/// The one-time code for a login's key right now; nothing when it has no key
/// or the key cannot be read.
pub fn totp_code(key: &str, now: i64) -> Option<Code> {
    Totp::parse(key).map(|totp| totp.code(now))
}

// ---- Reading another password manager's file ----

/// The logins of a file, and its cards, identities and notes, read but not yet imported.
#[derive(Debug, Default)]
pub struct LoginFile {
    logins: Vec<Typed>,
    /// Entries of a kind the vault does not keep.
    skipped: usize,
    /// Logins whose key for one-time codes could not be read.
    bad_keys: usize,
    /// Passkeys whose key is not one the vault can sign with.
    bad_passkeys: usize,
}

fn not_logins() -> Error {
    Error::Import(
        "this is not a file of logins: choose the unencrypted .json or .csv export of Bitwarden, or the .csv export of 1Password, Chrome, Firefox or Safari".into(),
    )
}

/// Reads the file the user chose: Bitwarden's JSON, or a CSV with a line of
/// column names as Bitwarden, 1Password and the browsers write it. Bitwarden's
/// JSON has cards, identities, notes and SSH keys beside the logins; its CSV has notes.
pub fn read_logins(file: &[u8]) -> Result<LoginFile> {
    let text = std::str::from_utf8(file).map_err(|_| not_logins())?;
    let text = text.trim_start_matches('\u{feff}');
    let mut read = if text.trim_start().starts_with('{') { read_bitwarden(text)? } else { read_csv(text)? };
    for login in &mut read.logins {
        // A key that cannot be read must not be lost, and must not stop the import.
        if !login.totp.trim().is_empty() && Totp::parse(&login.totp).is_none() {
            let key = std::mem::take(&mut login.totp);
            login.notes = format!("{}\n\nKey for one-time codes, as it was in the file: {}", login.notes, key.trim());
            login.notes = login.notes.trim().into();
            read.bad_keys += 1;
        }
    }
    Ok(read)
}

fn read_bitwarden(text: &str) -> Result<LoginFile> {
    let root: Value = serde_json::from_str(text).map_err(|_| not_logins())?;
    if root.get("encrypted").and_then(Value::as_bool) == Some(true) {
        return Err(Error::Import(
            "this export is encrypted; in Bitwarden, export again with the file format “.json” and not “.json (Encrypted)”".into(),
        ));
    }
    let items = root.get("items").and_then(Value::as_array).ok_or_else(not_logins)?;
    let mut file = LoginFile::default();
    for item in items {
        let string = |value: Option<&Value>| value.and_then(Value::as_str).unwrap_or_default().to_string();
        let part = |name: &str| item.get(name).filter(|part| part.is_object());
        let mut notes = string(item.get("notes"));
        let mut entry = Typed { name: string(item.get("name")), ..Typed::default() };
        let mut past = String::new();
        // The passkeys of a login: each becomes an entry of its own, beside the login.
        let mut keys = Vec::new();
        if let Some(login) = part("login") {
            for passkey in login.get("fido2Credentials").and_then(Value::as_array).into_iter().flatten() {
                match Material::from_bitwarden(passkey) {
                    Some(passkey) => keys.push(Typed {
                        kind: PASSKEY.into(),
                        name: entry.name.clone(),
                        passkey: Some(passkey),
                        ..Typed::default()
                    }),
                    None => file.bad_passkeys += 1,
                }
            }
            let mut addresses =
                login.get("uris").and_then(Value::as_array).into_iter().flatten().map(|uri| string(uri.get("uri")));
            entry.url = addresses.next().unwrap_or_default();
            // A login has one address here; the others are kept in its notes.
            for other in addresses.filter(|other| !other.is_empty()) {
                notes = format!("{notes}\n{other}");
            }
            entry.username = string(login.get("username"));
            entry.password = string(login.get("password"));
            entry.totp = string(login.get("totp"));
        } else if let Some((kind, part)) =
            part("card").map(|card| (CARD, card)).or_else(|| part("identity").map(|identity| (IDENTITY, identity)))
        {
            entry.kind = kind.into();
            entry.details = details_of(kind);
            // Bitwarden's names, where they are not the ones used here.
            let theirs = |key: &str| {
                string(part.get(match key {
                    "cardholder" => "cardholderName",
                    "identityUsername" => "username",
                    key => key,
                }))
            };
            for detail in &mut entry.details {
                detail.value = if detail.key == FULL_NAME { full_name_of(theirs) } else { theirs(&detail.key) };
                detail.value = detail.value.trim().into();
            }
            // What an identity has no line for here goes under its notes.
            if kind == IDENTITY {
                past = with_past_lines("", theirs);
            }
        } else if let Some(key) = part("sshKey") {
            // Bitwarden keeps the pair and not the server it is for.
            entry.kind = SSH.into();
            entry.details = details_of(SSH);
            for detail in &mut entry.details {
                detail.value = string(key.get(&detail.key)).trim().into();
            }
        } else if item.get("type").and_then(Value::as_i64) == Some(2) || part("secureNote").is_some() {
            entry.kind = NOTE.into();
        } else {
            // Whatever Bitwarden keeps next.
            file.skipped += 1;
            continue;
        }
        // The fields a person added by hand are kept in the notes too.
        for field in item.get("fields").and_then(Value::as_array).into_iter().flatten() {
            notes = format!("{notes}\n{}: {}", string(field.get("name")), string(field.get("value")));
        }
        entry.notes = format!("{}\n{past}", notes.trim()).trim().into();
        file.logins.push(entry);
        file.logins.extend(keys);
    }
    Ok(file)
}

/// The rows of a CSV file; a cell in quotes may hold commas, quotes and line ends.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut letters = text.chars().peekable();
    while let Some(c) = letters.next() {
        match c {
            '"' if quoted && letters.peek() == Some(&'"') => {
                letters.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    rows
}

fn read_csv(text: &str) -> Result<LoginFile> {
    let mut rows = csv_rows(text).into_iter();
    let names: Vec<String> =
        rows.next().ok_or_else(not_logins)?.iter().map(|name| name.trim().to_lowercase()).collect();
    let column = |wanted: &[&str]| names.iter().position(|name| wanted.contains(&name.as_str()));
    let password = column(&["password", "login_password"]).ok_or_else(not_logins)?;
    let name = column(&["name", "title"]);
    let username = column(&["username", "login_username", "login name"]);
    let url = column(&["url", "login_uri", "website", "urls"]);
    let totp = column(&["totp", "login_totp", "otpauth", "otp"]);
    let notes = column(&["notes", "note", "extra"]);
    let kind = column(&["type"]);
    let escape = column(&[CSV_ESCAPE_COLUMN]);
    let mut file = LoginFile::default();
    for row in rows {
        let escaped = escape.and_then(|at| row.get(at)).map(String::as_str) == Some(CSV_ESCAPE_VERSION);
        // An unmarked third-party file keeps a leading apostrophe as data.
        let cell = |at: Option<usize>| {
            unescape_csv_cell(at.and_then(|at| row.get(at)).cloned().unwrap_or_default(), escaped)
        };
        // Bitwarden's file also lists secure notes; other files have no such column.
        let kind = cell(kind).trim().to_lowercase();
        if matches!(kind.as_str(), "note" | "securenote") {
            file.logins.push(Typed {
                kind: NOTE.into(),
                name: cell(name),
                notes: cell(notes).trim().into(),
                ..Typed::default()
            });
            continue;
        }
        if !matches!(kind.as_str(), "login" | "") {
            file.skipped += 1;
            continue;
        }
        file.logins.push(Typed {
            kind: String::new(),
            details: Vec::new(),
            name: cell(name),
            username: cell(username),
            email: String::new(),
            phone: String::new(),
            password: cell(Some(password)),
            url: cell(url),
            totp: cell(totp),
            notes: cell(notes),
            passkey: None,
        });
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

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
    fn each_app_says_only_what_is_its_own_about_a_sync() {
        use crate::replica::Conflict;
        use crate::SyncOutcome;
        let mut replica = replica();
        let note = replica.create_note("A note", "x", &[], 1).unwrap();
        let login = replica.save_login(None, &typed("Bank", "me", "pw", ""), 1).unwrap();
        let said = |outcome: SyncOutcome| (replica.note_sync_notice(&outcome), replica.login_sync_notice(&outcome));
        let conflict = |id: &String| SyncOutcome {
            conflicts: vec![Conflict { id: id.clone(), copy_id: id.clone() }],
            ..SyncOutcome::default()
        };

        assert_eq!(said(SyncOutcome::default()), (String::new(), String::new()));
        let (notes, logins) = said(conflict(&note));
        assert!(notes.starts_with("A note was changed on two devices") && logins.is_empty());
        let (notes, logins) = said(conflict(&login));
        assert!(notes.is_empty() && logins.starts_with("A login was changed on two devices"));
        let (notes, logins) = said(SyncOutcome { refused: vec![note.clone(), login.clone()], ..Default::default() });
        assert!(notes.contains("of a note that") && logins.contains("of a login that"));
        let (notes, logins) = said(SyncOutcome { server_rolled_back: true, ..Default::default() });
        assert!(notes == logins && notes.starts_with("The server had lost recent changes"));

        // A login goes back to an earlier version; nothing else can be "reverted".
        replica.revert_login(&login, &typed("Bank", "me", "older", ""), 2).unwrap();
        assert_eq!(replica.login(&login).unwrap().password, "older");
        assert!(replica.revert_login(&note, &typed("Bank", "me", "older", ""), 3).is_err());
    }

    #[test]
    fn logins_and_notes_do_not_see_each_other() {
        let mut replica = replica();
        let note =
            replica.create("note", json!({ "title": "A note", "text": "x" }).as_object().unwrap().clone(), 1).unwrap();
        let login =
            replica.save_login(None, &typed("Bank", "me", " s3cret ", "https://www.bank.example/login"), 2).unwrap();
        assert_eq!(replica.notes().iter().map(|note| note.id.as_str()).collect::<Vec<_>>(), [note.as_str()]);
        assert_eq!(replica.logins().iter().map(|login| login.id.as_str()).collect::<Vec<_>>(), [login.as_str()]);
        assert!(replica.login(&note).is_none());
        assert!(replica.trash_login(&note, 3).is_err());
        let read = replica.login(&login).unwrap();
        assert_eq!(
            (read.password.as_str(), read.host.as_str()),
            (" s3cret ", "bank.example"),
            "the password is kept as typed"
        );
        // Each bin is emptied on its own.
        replica.trash(&note, 4).unwrap();
        replica.trash_login(&login, 4).unwrap();
        assert!(replica.logins().is_empty());
        assert_eq!(replica.empty_bin(5).unwrap(), 1);
        assert_eq!(replica.login_bin().len(), 1);
        replica.restore_login(&login, 6).unwrap();
        assert_eq!(replica.logins().len(), 1);
        replica.trash_login(&login, 7).unwrap();
        assert_eq!(replica.empty_login_bin(8).unwrap(), 1);
        assert!(replica.login(&login).is_none());
    }

    #[test]
    fn a_login_is_named_and_found() {
        let mut replica = replica();
        replica.save_login(None, &typed("", "ann@example.org", "a", "shop.example/account"), 1).unwrap();
        replica.save_login(None, &typed("Bank", "ann", "b", "https://bank.example"), 1).unwrap();
        replica.save_login(None, &typed("", "", "wifi-password", ""), 1).unwrap();
        let logins = replica.logins();
        assert_eq!(
            logins.iter().map(|login| login.title.as_str()).collect::<Vec<_>>(),
            ["Bank", "shop.example", "Untitled"]
        );
        assert_eq!(logins[1].link.as_deref(), Some("https://shop.example/account"));
        assert_eq!(logins[2].link, None);
        assert_eq!(link_of("javascript:alert(1)"), None);
        assert_eq!(link_of("localhost:8080/x").as_deref(), Some("https://localhost:8080/x"));
        assert_eq!(replica.find_logins("ANN shop").len(), 1);
        assert_eq!(replica.find_logins("ann").len(), 2);
        assert_eq!(replica.find_logins("wifi").len(), 0, "passwords are not searched");
        assert_eq!(replica.find_logins("  ").len(), 3);
    }

    #[test]
    fn saving_keeps_what_it_does_not_know_and_refuses_a_bad_key() {
        let mut replica = replica();
        let id =
            replica.create(KIND, json!({ "name": "Old", "later": "kept" }).as_object().unwrap().clone(), 1).unwrap();
        replica.save_login(Some(&id), &typed("New", "u", "p", ""), 2).unwrap();
        assert_eq!(replica.get(&id).unwrap().content.fields["later"], json!("kept"));
        assert_eq!(replica.login(&id).unwrap().name, "New");
        let bad = Typed { totp: "not a key!".into(), ..typed("New", "u", "p", "") };
        assert!(replica.save_login(Some(&id), &bad, 3).is_err());
        // A login with nothing in it is not kept in the bin.
        let blank = replica.save_login(None, &Typed::default(), 4).unwrap();
        replica.trash_login(&blank, 5).unwrap();
        assert!(replica.login_bin().is_empty());
    }

    #[test]
    fn passwords_are_made_as_asked() {
        let all = generate_password(&PasswordOptions::default()).unwrap();
        assert_eq!(all.chars().count(), 20);
        for kind in [LOWER, UPPER, DIGITS, SYMBOLS] {
            assert!(all.chars().any(|c| kind.contains(c)), "{all} has one of {kind}");
        }
        let plain =
            generate_password(&PasswordOptions { length: 3, upper: false, digits: false, symbols: false }).unwrap();
        assert_eq!(plain.chars().count(), 8, "never shorter than 8");
        assert!(plain.chars().all(|c| LOWER.contains(c)));
        assert_ne!(all, generate_password(&PasswordOptions::default()).unwrap());
    }

    #[test]
    fn one_time_codes_are_the_standard_ones() {
        // The test values of RFC 6238; the key is "12345678901234567890".
        let key = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(totp_code(key, 59_000).unwrap(), Code { code: "287082".into(), seconds_left: 1, period: 30 });
        assert_eq!(totp_code("gezd gnbv gy3t qojq gezd gnbv gy3t qojq", 1_111_111_109_000).unwrap().code, "081804");
        let address =
            format!("otpauth://totp/Example:ann%40example.org?secret={key}&issuer=Example&digits=8&period=30");
        assert_eq!(totp_code(&address, 1_234_567_890_000).unwrap().code, "89005924");
        let sha256 =
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA&algorithm=SHA256&digits=8";
        assert_eq!(totp_code(sha256, 59_000).unwrap().code, "46119246");
        assert_eq!(totp_code("", 0), None);
        assert_eq!(totp_code("otpauth://hotp/x?secret=GEZDGNBV", 0), None);
        assert_eq!(totp_code("18 not base32", 0), None);
    }

    #[test]
    fn bitwarden_json_is_read() {
        let file = json!({ "encrypted": false, "items": [
            { "type": 1, "name": "Bank", "notes": "ask for Ann", "fields": [{ "name": "PIN", "value": "1234" }],
              "login": { "username": "ann", "password": "p,\"w", "totp": "GEZDGNBV", "uris": [{ "uri": "https://bank.example" }, { "uri": "https://old.bank.example" }] } },
            { "type": 6, "name": "Something newer", "passkey": { "key": "x" } },
            { "type": 1, "name": "Odd key", "login": { "username": "u", "password": "p", "totp": "steam://x" } },
        ] });
        let file = read_logins(file.to_string().as_bytes()).unwrap();
        assert_eq!((file.logins.len(), file.skipped, file.bad_keys), (2, 1, 1));
        assert_eq!(file.logins[0].notes, "ask for Ann\nhttps://old.bank.example\nPIN: 1234");
        assert!(file.logins[1].totp.is_empty() && file.logins[1].notes.ends_with("steam://x"));
        let encrypted = json!({ "encrypted": true, "items": [] }).to_string();
        assert!(read_logins(encrypted.as_bytes()).unwrap_err().to_string().contains("encrypted"));
    }

    #[test]
    fn csv_files_are_read_and_an_export_comes_back_the_same() {
        let chrome = "\u{feff}name,url,username,password,note\r\nShop,https://shop.example,ann,\"a \"\"quoted\"\", one\",\"two\nlines\"\r\n";
        let file = read_logins(chrome.as_bytes()).unwrap();
        assert_eq!(
            file.logins,
            [Typed { notes: "two\nlines".into(), ..typed("Shop", "ann", "a \"quoted\", one", "https://shop.example") }]
        );
        let one_password = "Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\nMail,mail.example,ann,pw,otpauth://totp/x?secret=GEZDGNBV,false,false,,hello\n";
        let file = read_logins(one_password.as_bytes()).unwrap();
        assert_eq!((file.logins[0].name.as_str(), file.logins[0].notes.as_str()), ("Mail", "hello"));
        assert!(read_logins(b"title,text\nA note,hello\n").is_err(), "no password column");
        assert!(read_logins(&[0xff, 0xfe, 0x00]).is_err());

        let mut replica = replica();
        assert_eq!(replica.login_import_summary(&file).action, "Import 1 login");
        assert_eq!(replica.import_logins(&file, 5).unwrap(), 1);
        assert_eq!(replica.import_logins(&file, 6).unwrap(), 0, "the same file twice adds nothing");
        replica
            .save_login(
                None,
                &Typed { notes: " kept, \"as is\"\nline two".into(), ..typed("Bank", "me", " p ", "") },
                7,
            )
            .unwrap();
        replica
            .save_login(
                None,
                &Typed { notes: "=formula-like note".into(), ..typed("@Work", "+ann", "-secret", "=site.example") },
                7,
            )
            .unwrap();
        let exported = replica.export_logins_csv();
        assert!(exported.lines().next().unwrap().ends_with(",mysync_csv_escape"));
        for prefixed in ["'@Work", "'=formula-like note", "'=site.example", "'+ann", "'-secret"] {
            assert!(exported.contains(prefixed));
        }
        let mut other = self::replica();
        let back = read_logins(exported.as_bytes()).unwrap();
        assert_eq!(other.import_logins(&back, 8).unwrap(), 3);
        let plain = |replica: &Replica| -> Vec<_> {
            replica.logins().into_iter().map(|l| (l.name, l.username, l.password, l.url, l.totp, l.notes)).collect()
        };
        assert_eq!(plain(&other), plain(&replica));
        assert_eq!(replica.login_import_summary(&back).facts, ["3 are already here and will be left alone."]);
    }

    #[test]
    fn csv_formula_prefixes_are_inert_and_reversible() {
        for value in [
            "=formula",
            "+formula",
            "-formula",
            "@formula",
            " =formula",
            "\tformula",
            "\rformula",
            "\nformula",
            "\u{feff}=formula",
            "'=literal",
        ] {
            let rows = csv_rows(&format!("value\n{}\n", csv_cell(value)));
            assert_eq!(rows[1][0], format!("'{value}"));
            assert_eq!(unescape_csv_cell(rows[1][0].clone(), true), value);
        }
        assert_eq!(unescape_csv_cell("'=literal".into(), false), "'=literal");
    }

    #[test]
    fn bitwarden_cards_identities_and_notes_are_imported() {
        let file = json!({ "encrypted": false, "items": [
            { "type": 1, "name": "Bank", "login": { "username": "ann", "password": "pw", "uris": [] }, "card": null },
            { "type": 2, "name": "Alarm", "notes": "The code is 4711", "secureNote": { "type": 0 },
              "fields": [{ "name": "Panel", "value": "hall" }] },
            { "type": 3, "name": "", "notes": "daily limit 500", "card": { "cardholderName": "Ann Lee", "brand": "Visa",
              "number": "4111 1111 1111 1111", "expMonth": "4", "expYear": "2030", "code": "123" } },
            { "type": 4, "name": "Me", "notes": null, "identity": { "title": "Dr", "firstName": "Ann", "middleName": null,
              "lastName": "Lee", "address1": "1 Main St", "city": "Bern", "postalCode": "3000", "country": "CH",
              "email": "ann@example.org", "phone": "+41 31 000", "ssn": "756.1234", "username": "annlee",
              "passportNumber": "X123", "licenseNumber": null } },
            { "type": 6, "name": "Something newer", "passkey": {} },
        ] })
        .to_string();
        let file = read_logins(file.as_bytes()).unwrap();
        let mut replica = replica();
        let summary = replica.login_import_summary(&file);
        assert_eq!(summary.headline, "1 login, 1 card, 1 identity, 1 note in this file.");
        assert_eq!(summary.facts, ["1 entry is of a kind the vault does not keep and will be skipped."]);
        assert_eq!(summary.action, "Import 4 items");
        assert_eq!(replica.import_logins(&file, 1).unwrap(), 4);
        // The same file again brings nothing.
        assert_eq!(replica.login_import_summary(&file).action, "Nothing new to import");
        assert_eq!(replica.import_logins(&file, 2).unwrap(), 0);

        let all = replica.logins();
        let said: Vec<_> = all.iter().map(|l| (l.kind.as_str(), l.title.as_str(), l.subtitle.as_str())).collect();
        assert_eq!(
            said,
            [
                ("note", "Alarm", ""),
                ("login", "Bank", "ann"),
                ("identity", "Me", "Ann Lee"),
                ("card", "Visa", "Visa •••• 1111")
            ]
        );
        let value = |login: &Login, key: &str| login.details.iter().find(|d| d.key == key).unwrap().value.clone();
        let (note, identity, card) = (&all[0], &all[2], &all[3]);
        assert_eq!(note.notes, "The code is 4711\nPanel: hall");
        assert!(note.details.is_empty() && all[1].details.is_empty());
        assert_eq!(
            (value(card, "cardholder"), value(card, "number")),
            ("Ann Lee".into(), "4111 1111 1111 1111".into())
        );
        assert_eq!(
            (value(card, "expMonth"), value(card, "expYear"), value(card, "code")),
            ("4".into(), "2030".into(), "123".into())
        );
        assert_eq!(card.notes, "daily limit 500");
        assert_eq!((value(identity, "fullName"), value(identity, "ssn")), ("Ann Lee".into(), "756.1234".into()));
        assert_eq!((value(identity, "passportNumber"), value(identity, "taxId")), ("X123".into(), String::new()));
        assert!(identity.details.iter().map(|d| d.label.as_str()).eq([
            "Full name",
            "Social security number",
            "Passport number",
            "Passport issue date",
            "Passport expiry date",
            "Tax registry number",
            "Tax ID"
        ]));
        // What an identity has no line for is kept in its notes.
        assert_eq!(
            identity.notes,
            "Title: Dr\nUsername: annlee\nEmail: ann@example.org\nPhone: +41 31 000\nAddress: 1 Main St\nCity: Bern\nPostal code: 3000\nCountry: CH"
        );
        assert!(card.details.iter().filter(|d| d.secret).map(|d| d.key.as_str()).eq(["number", "code"]));

        // What is shown is searched; what is hidden is not.
        assert_eq!(replica.find_logins("bern").len(), 1);
        assert_eq!(replica.find_logins("visa ann").len(), 1);
        assert_eq!(replica.find_logins("4111").len() + replica.find_logins("756").len(), 0);
        // Only logins are looked through for the reports.
        assert!(replica.login_reports()[0].groups.is_empty());

        // A card is changed line by line: what is left out stays, and it stays a card.
        let change = Typed {
            name: "Everyday card".into(),
            notes: card.notes.clone(),
            details: vec![Detail { key: "code".into(), value: " 456 ".into(), ..Detail::default() }],
            ..Typed::default()
        };
        replica.save_login(Some(&card.id), &change, 3).unwrap();
        let changed = replica.login(&card.id).unwrap();
        assert_eq!(
            (changed.kind.as_str(), value(&changed, "code"), value(&changed, "brand")),
            ("card", "456".into(), "Visa".into())
        );
        assert_eq!(what_changed(false, Some(&changed), Some(Some(card))), "Changed: name, security code");
        // Going back to a version takes what the card was then, as the apps hand it over.
        let version: Typed = serde_json::from_value(serde_json::to_value(card).unwrap()).unwrap();
        replica.revert_login(&card.id, &version, 4).unwrap();
        let back = replica.login(&card.id).unwrap();
        assert_eq!((back.title.as_str(), value(&back, "code")), ("Visa", "123".into()));

        // A CSV has logins and notes only: the rest goes out as notes that lose nothing.
        let csv = replica.export_logins_csv();
        assert!(csv.contains(
            ",note,Me,\"Full name: Ann Lee\nSocial security number: 756.1234\nPassport number: X123\nTitle: Dr\n"
        ));
        assert!(csv.contains("Number: 4111 1111 1111 1111\n") && csv.contains("\ndaily limit 500\","));
        let read = read_logins(csv.as_bytes()).unwrap();
        assert_eq!(replica.login_import_summary(&read).headline, "1 login, 3 notes in this file.");
        // The note that was a note is here already; a card as a note is not.
        assert_eq!(replica.login_import_summary(&read).fresh, 2);

        // An entry with nothing in it does not go to the bin.
        let empty = replica.save_login(None, &Typed { kind: "identity".into(), ..Typed::default() }, 5).unwrap();
        assert_eq!(replica.login(&empty).unwrap().title, "Untitled");
        replica.trash_login(&empty, 6).unwrap();
        assert!(replica.login(&empty).is_none());
        replica.trash_login(&card.id, 6).unwrap();
        assert_eq!(replica.login_bin().len(), 1);
    }

    #[test]
    fn a_login_goes_by_username_email_or_phone() {
        let mut replica = replica();
        let with = |username: &str, email: &str, phone: &str| Typed {
            email: email.into(),
            phone: phone.into(),
            ..typed("", username, "pw", "shop.example")
        };
        let all = replica.save_login(None, &with("ann", " ann@example.org ", "+41 79 000"), 1).unwrap();
        let mail = replica.save_login(None, &with("", "bea@example.org", "+41 78 111"), 1).unwrap();
        let phone = replica.save_login(None, &with("", "", "+41 77 222"), 1).unwrap();
        let read = |replica: &Replica, id: &str| replica.login(id).unwrap();
        assert_eq!(
            (read(&replica, &all).email.as_str(), read(&replica, &all).account.as_str()),
            ("ann@example.org", "ann")
        );
        assert_eq!(
            [read(&replica, &all).subtitle, read(&replica, &mail).subtitle, read(&replica, &phone).subtitle],
            ["ann", "bea@example.org", "+41 77 222"]
        );
        // All three are searched.
        assert_eq!(replica.find_logins("bea@").len(), 1);
        assert_eq!(replica.find_logins("+41").len(), 3);
        assert_eq!(replica.find_logins("78 111").len(), 1);

        // An app from before there were such fields writes what it knows over what is
        // there (see `save_login`), so they stay.
        let mut fields = replica.get(&all).unwrap().content.fields;
        fields.insert("name".into(), "Shop".into());
        replica.update(&all, fields, 2).unwrap();
        assert_eq!((read(&replica, &all).name.as_str(), read(&replica, &all).phone.as_str()), ("Shop", "+41 79 000"));
        let before = read(&replica, &all);
        replica
            .save_login(Some(&all), &Typed { phone: String::new(), ..with("ann", "ann@example.org", "") }, 3)
            .unwrap();
        assert_eq!(what_changed(false, Some(&read(&replica, &all)), Some(Some(&before))), "Changed: name, phone");

        // An identity is not signed in with: it has no email of a login's kind.
        let me = Typed {
            kind: "identity".into(),
            email: "me@example.org".into(),
            details: vec![Detail { key: "fullName".into(), value: "Ann Lee".into(), ..Detail::default() }],
            ..Typed::default()
        };
        let me = replica.save_login(None, &me, 4).unwrap();
        assert_eq!((read(&replica, &me).email.as_str(), read(&replica, &me).account.as_str()), ("", ""));

        // A file has one column: the email or the phone goes there when there is no
        // username, the rest in the notes, and the file read again brings nothing new.
        let csv = replica.export_logins_csv();
        assert!(csv.contains(",login,,Email: ann@example.org,,,shop.example,ann,"));
        assert!(csv.contains(",login,,Phone: +41 78 111,,,shop.example,bea@example.org,"));
        assert!(csv.contains(",login,,,,,shop.example,+41 77 222,"));
        let back = read_logins(csv.as_bytes()).unwrap();
        assert_eq!(replica.login_import_summary(&back).fresh, 1, "only the identity, which went out as a note");
    }

    #[test]
    fn an_identity_from_before_keeps_what_it_no_longer_has_a_line_for() {
        let mut replica = replica();
        // As an identity was stored when it had a line for each of these.
        let mut fields = Fields::new();
        for (key, value) in [
            ("type", "identity"),
            ("name", "Me"),
            ("notes", "born in Bern"),
            ("title", "Dr"),
            ("firstName", "Ann"),
            ("middleName", ""),
            ("lastName", "Lee"),
            ("email", "ann@example.org"),
            ("city", "Bern"),
            ("ssn", "756.1234"),
            ("licenseNumber", "L-9"),
        ] {
            fields.insert(key.into(), value.into());
        }
        let id = replica.create(KIND, fields, 1).unwrap();
        let value = |login: &Login, key: &str| login.details.iter().find(|d| d.key == key).unwrap().value.clone();

        // It reads as it is now: one name, and the rest under its notes.
        let before = replica.login(&id).unwrap();
        assert_eq!(before.details.len(), IDENTITY_LINES.len());
        assert_eq!((value(&before, "fullName"), before.subtitle.as_str()), ("Ann Lee".into(), "Ann Lee"));
        assert_eq!(before.notes, "born in Bern\nTitle: Dr\nEmail: ann@example.org\nCity: Bern\nLicence number: L-9");
        assert_eq!(replica.find_logins("ann@example.org").len(), 1);

        // The file it came from brings nothing new.
        let file = json!({ "encrypted": false, "items": [{ "type": 4, "name": "Me", "notes": "born in Bern",
            "identity": { "title": "Dr", "firstName": "Ann", "lastName": "Lee", "email": "ann@example.org",
            "city": "Bern", "ssn": "756.1234", "licenseNumber": "L-9" } }] })
        .to_string();
        assert_eq!(replica.login_import_summary(&read_logins(file.as_bytes()).unwrap()).fresh, 0);

        // Saved as the form shows it, it is written the new way, once.
        let mut details = before.details.clone();
        details.iter_mut().find(|d| d.key == "taxId").unwrap().value = "T-1".into();
        let typed = Typed {
            kind: "identity".into(),
            name: "Me".into(),
            notes: before.notes.clone(),
            details,
            ..Typed::default()
        };
        replica.save_login(Some(&id), &typed, 2).unwrap();
        let after = replica.login(&id).unwrap();
        assert_eq!(
            (after.notes.as_str(), value(&after, "fullName"), value(&after, "taxId")),
            (before.notes.as_str(), "Ann Lee".into(), "T-1".into())
        );
        let stored = replica.get(&id).unwrap().content.fields;
        assert_eq!(stored["notes"], before.notes.as_str());
        assert_eq!(
            (stored["fullName"].as_str(), stored["firstName"].as_str(), stored["city"].as_str()),
            (Some("Ann Lee"), Some(""), Some(""))
        );

        // A name that is emptied stays empty: the parts do not come back.
        let mut typed = typed;
        typed.details.iter_mut().find(|d| d.key == "fullName").unwrap().value = String::new();
        replica.save_login(Some(&id), &typed, 3).unwrap();
        assert_eq!(value(&replica.login(&id).unwrap(), "fullName"), "");

        // One saved without its lines, as an app that leaves them out would, keeps its name.
        let mut fields = Fields::new();
        for (key, value) in [("type", "identity"), ("firstName", "Bea"), ("lastName", "Roy"), ("country", "CH")] {
            fields.insert(key.into(), value.into());
        }
        let other = replica.create(KIND, fields, 4).unwrap();
        let notes = replica.login(&other).unwrap().notes;
        replica.save_login(Some(&other), &Typed { notes, ..Typed::default() }, 5).unwrap();
        let other = replica.login(&other).unwrap();
        assert_eq!((value(&other, "fullName"), other.notes.as_str()), ("Bea Roy".into(), "Country: CH"));
    }

    #[test]
    fn versions_say_what_changed() {
        let mut replica = replica();
        let id = replica.save_login(None, &typed("Bank", "ann", "one", ""), 1).unwrap();
        let first = replica.login(&id).unwrap();
        replica.save_login(Some(&id), &typed("Bank", "ann", "two", "bank.example"), 2).unwrap();
        let second = replica.login(&id).unwrap();
        assert_eq!(what_changed(false, Some(&second), Some(Some(&first))), "Changed: password, website");
        assert_eq!(what_changed(false, Some(&first), None), "Created");
        assert_eq!(what_changed(true, None, Some(Some(&first))), "Deleted");
    }
    #[test]
    fn an_ssh_key_is_kept_with_its_server() {
        let mut replica = replica();
        let pair = crate::ssh::generate_key("ann@laptop").unwrap();
        let line = |key: &str, value: &str| Detail { key: key.into(), value: value.into(), ..Detail::default() };
        // Only the private key is pasted, as a text box hands it over; the public one is read out of it.
        let typed = Typed {
            kind: "ssh".into(),
            details: vec![
                line("host", " example.org "),
                line("port", "2222"),
                line("sshUsername", "ann"),
                line("publicKey", ""),
                line("privateKey", &pair.private_key.trim().replace('\n', "\r\n")),
            ],
            ..Typed::default()
        };
        let id = replica.save_login(None, &typed, 1).unwrap();
        let key = replica.login(&id).unwrap();
        let value = |login: &Login, key: &str| login.details.iter().find(|d| d.key == key).unwrap().value.clone();
        assert_eq!(
            (key.kind.as_str(), key.title.as_str(), key.subtitle.as_str()),
            ("ssh", "example.org", "ann@example.org")
        );
        assert_eq!(value(&key, "publicKey"), pair.public_key);
        assert_eq!(value(&key, "privateKey"), pair.private_key);
        assert_eq!(key.link.as_deref(), Some("ssh://ann@example.org:2222"));
        assert_eq!(key.command, "ssh -p 2222 ann@example.org");
        let lines: Vec<_> = key.details.iter().map(|d| (d.label.as_str(), d.secret, d.long)).collect();
        assert_eq!(
            lines,
            [
                ("Host", false, false),
                ("Port", false, false),
                ("Username", false, false),
                ("Public key", false, false),
                ("Private key", true, true),
                ("Server key", false, false)
            ]
        );
        // Found by its server, never by what is in the private key.
        assert_eq!(replica.find_logins("example ann").len(), 1);
        assert!(replica.find_logins("OPENSSH").is_empty());
        // A public key that was typed is left alone, and a port that is none gives nothing to open.
        let change =
            Typed { details: vec![line("publicKey", "ssh-ed25519 AAAA other"), line("port", "x")], ..Typed::default() };
        replica.save_login(Some(&id), &change, 2).unwrap();
        let changed = replica.login(&id).unwrap();
        assert_eq!(value(&changed, "publicKey"), "ssh-ed25519 AAAA other");
        assert_eq!((changed.link.clone(), changed.command.as_str()), (None, ""));
        assert_eq!(what_changed(false, Some(&changed), Some(Some(&key))), "Changed: port, public key");
        // A login's address is still only ever a web address.
        let login = replica.save_login(None, &super::tests::typed("", "", "", "ssh://example.org"), 3).unwrap();
        assert_eq!(replica.login(&login).unwrap().link, None);

        // Bitwarden's file has the pair; importing it twice adds it once.
        let file = json!({ "encrypted": false, "items": [
            { "type": 5, "name": "Deploy key", "notes": "for the build server",
              "sshKey": { "privateKey": pair.private_key, "publicKey": pair.public_key, "keyFingerprint": "SHA256:x" } },
        ] })
        .to_string();
        let file = read_logins(file.as_bytes()).unwrap();
        assert_eq!(replica.login_import_summary(&file).headline, "1 SSH key in this file.");
        assert_eq!(replica.import_logins(&file, 4).unwrap(), 1);
        assert_eq!(replica.import_logins(&file, 5).unwrap(), 0);
        let imported = replica.logins().into_iter().find(|login| login.name == "Deploy key").unwrap();
        assert_eq!((imported.kind.as_str(), imported.subtitle.as_str(), imported.command.as_str()), ("ssh", "", ""));
        assert_eq!(
            (value(&imported, "privateKey"), imported.notes.as_str()),
            (pair.private_key, "for the build server")
        );
    }
}
