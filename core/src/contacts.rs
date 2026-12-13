//! Contacts: people and companies, with their numbers and addresses.
//!
//! A contact is an encrypted item like a note, of its own kind, so the other
//! apps never see one. What a contact is, what it is called, how a vCard
//! file is read and written are decided here, once.
//!
//! Numbers, addresses and the like are lists, and lists merge entry by
//! entry: a number added on one device and another on a second are both
//! there after a sync.

use crate::import::Summary;
use crate::merge::Fields;
use crate::notes::TRASHED;
use crate::replica::{Content, ItemView};
use crate::{Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KIND: &str = "contact";
/// The field that says a contact is the user's own card: when that was said.
const ME: &str = "me";

/// Whether an item of this kind is the contacts app's.
pub(crate) fn is_theirs(kind: &str) -> bool {
    kind == KIND
}

/// A number, an email address or a website, and what it is ("mobile", "work").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Labelled {
    pub label: String,
    pub value: String,
}

/// Where somebody lives or works.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Address {
    pub label: String,
    /// May be several lines.
    pub street: String,
    pub city: String,
    pub region: String,
    pub postcode: String,
    pub country: String,
}

impl Address {
    fn parts(&self) -> [&String; 5] {
        [&self.street, &self.city, &self.region, &self.postcode, &self.country]
    }

    fn tidy(&self) -> Option<Address> {
        let street = self.street.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n");
        let address = Address {
            label: tidy_label(&self.label),
            street,
            city: one_line(&self.city),
            region: one_line(&self.region),
            postcode: one_line(&self.postcode),
            country: one_line(&self.country),
        };
        address.parts().iter().any(|part| !part.is_empty()).then_some(address)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub id: String,
    pub given: String,
    pub family: String,
    /// Other given names, written between the two.
    pub middle: String,
    pub nickname: String,
    pub company: String,
    pub job: String,
    /// What to show as its name: the person's, else the company's, else
    /// whatever there is.
    pub title: String,
    pub phones: Vec<Labelled>,
    pub emails: Vec<Labelled>,
    pub websites: Vec<Labelled>,
    pub addresses: Vec<Address>,
    /// `1990-05-17`, or `--05-17` when the year is not known; empty for none.
    pub birthday: String,
    pub notes: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the contact it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the contact is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
    /// Whether this is the user's own card. One contact at most is, and it
    /// leads the list.
    pub me: bool,
    /// When it was said to be the user's own, if it was: two devices can say
    /// so of two contacts at once, and then the later one is.
    #[serde(skip)]
    me_since: Option<i64>,
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The labels every app knows are written small; any other stays as typed.
fn tidy_label(label: &str) -> String {
    let label = one_line(label);
    let lower = label.to_lowercase();
    if ["mobile", "home", "work", "main", "fax", "home fax", "work fax", "other"].contains(&lower.as_str()) {
        lower
    } else {
        label
    }
}

fn days_in(month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 => 29,
        _ => 31,
    }
}

/// Reads `1990-05-17` or `--05-17`, and nothing else.
fn birthday(text: &str) -> Option<String> {
    let (year, rest) = match text.strip_prefix("--") {
        Some(rest) => (None, rest),
        None => {
            let (year, rest) = text.split_at_checked(4)?;
            (Some(year), rest.strip_prefix('-')?)
        }
    };
    let digits = |text: &str, length: usize| {
        (text.len() == length && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse::<u32>().ok()).flatten()
    };
    let (month, day) = rest.split_once('-')?;
    let (month, day) = (digits(month, 2)?, digits(day, 2)?);
    if !(1..=12).contains(&month) || day < 1 || day > days_in(month) {
        return None;
    }
    if let Some(year) = year {
        let year = digits(year, 4)?;
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        if year < 1 || (month == 2 && day == 29 && !leap) {
            return None;
        }
    }
    Some(text.into())
}

impl Contact {
    pub fn read(id: &str, content: &Content, unsent: bool) -> Contact {
        let string = |name: &str| content.fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        fn list<T: serde::de::DeserializeOwned>(content: &Content, name: &str) -> Vec<T> {
            let entries = content.fields.get(name).and_then(Value::as_array).cloned().unwrap_or_default();
            entries.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect()
        }
        let mut contact = Contact {
            id: id.into(),
            given: string("given"),
            family: string("family"),
            middle: string("middle"),
            nickname: string("nickname"),
            company: string("company"),
            job: string("job"),
            title: String::new(),
            phones: list(content, "phones"),
            emails: list(content, "emails"),
            websites: list(content, "websites"),
            addresses: list(content, "addresses"),
            birthday: string("birthday"),
            notes: string("notes"),
            created_at: content.created_at,
            updated_at: content.updated_at,
            conflict_of: content.conflict_of.clone(),
            unsent,
            trashed_at: content.fields.get(TRASHED).and_then(Value::as_i64),
            me: false,
            me_since: content.fields.get(ME).and_then(Value::as_i64),
        };
        contact.title = title_of(&contact.typed());
        contact
    }

    fn of(item: &ItemView) -> Contact {
        Contact::read(&item.id, &item.content, item.dirty)
    }

    /// What was filled in for it.
    pub fn typed(&self) -> Typed {
        Typed {
            given: self.given.clone(),
            family: self.family.clone(),
            middle: self.middle.clone(),
            nickname: self.nickname.clone(),
            company: self.company.clone(),
            job: self.job.clone(),
            phones: self.phones.clone(),
            emails: self.emails.clone(),
            websites: self.websites.clone(),
            addresses: self.addresses.clone(),
            birthday: self.birthday.clone(),
            notes: self.notes.clone(),
        }
    }

    /// Whether every word of a search is somewhere in the contact. A number
    /// is found however it is spaced.
    fn has(&self, words: &[String]) -> bool {
        let mut all =
            vec![&self.given, &self.middle, &self.family, &self.nickname, &self.company, &self.job, &self.notes];
        for entry in self.phones.iter().chain(&self.emails).chain(&self.websites) {
            all.push(&entry.value);
        }
        for address in &self.addresses {
            all.extend(address.parts());
        }
        let all = all.into_iter().map(|text| text.to_lowercase()).collect::<Vec<_>>().join("\n");
        let numbers: Vec<String> = self.phones.iter().map(|phone| digits_of(&phone.value)).collect();
        words.iter().all(|word| {
            let digits = digits_of(word);
            let number = digits.len() >= 3 && word.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c));
            all.contains(word) || (number && numbers.iter().any(|n| n.contains(&digits)))
        })
    }
}

fn digits_of(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// What a contact is called.
fn title_of(typed: &Typed) -> String {
    let name = one_line(&format!("{} {} {}", typed.given, typed.middle, typed.family));
    let first = |entries: &[Labelled]| entries.first().map(|entry| entry.value.clone()).unwrap_or_default();
    [name, typed.company.clone(), typed.nickname.clone(), first(&typed.emails), first(&typed.phones)]
        .into_iter()
        .find(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "No name".into())
}

/// What a person fills in for a contact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typed {
    pub given: String,
    pub family: String,
    /// Other given names, written between the two.
    pub middle: String,
    pub nickname: String,
    pub company: String,
    pub job: String,
    pub phones: Vec<Labelled>,
    pub emails: Vec<Labelled>,
    pub websites: Vec<Labelled>,
    pub addresses: Vec<Address>,
    pub birthday: String,
    pub notes: String,
}

impl Typed {
    /// Tidied, as it is stored: no spaces around, no empty entries, nothing twice.
    fn tidy(&self) -> Result<Typed> {
        let entries = |entries: &[Labelled]| {
            let mut tidy: Vec<Labelled> = Vec::new();
            for entry in entries {
                let entry = Labelled { label: tidy_label(&entry.label), value: one_line(&entry.value) };
                if !entry.value.is_empty() && !tidy.contains(&entry) {
                    tidy.push(entry);
                }
            }
            tidy
        };
        let mut addresses: Vec<Address> = Vec::new();
        for address in self.addresses.iter().filter_map(Address::tidy) {
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        let day = self.birthday.trim();
        let tidy = Typed {
            given: one_line(&self.given),
            family: one_line(&self.family),
            middle: one_line(&self.middle),
            nickname: one_line(&self.nickname),
            company: one_line(&self.company),
            job: one_line(&self.job),
            phones: entries(&self.phones),
            emails: entries(&self.emails),
            websites: entries(&self.websites),
            addresses,
            birthday: if day.is_empty() {
                String::new()
            } else {
                birthday(day).ok_or_else(|| {
                    Error::Refused("a birthday is written 1990-05-17, or --05-17 without the year".into())
                })?
            },
            notes: self.notes.trim_end().into(),
        };
        if tidy == Typed::default() {
            return Err(Error::Refused("a contact needs a name, a number or something else in it".into()));
        }
        Ok(tidy)
    }

    fn write(&self, fields: &mut Fields) {
        let strings = [
            ("given", &self.given),
            ("family", &self.family),
            ("middle", &self.middle),
            ("nickname", &self.nickname),
            ("company", &self.company),
            ("job", &self.job),
            ("birthday", &self.birthday),
            ("notes", &self.notes),
        ];
        for (name, value) in strings {
            fields.insert(name.into(), value.clone().into());
        }
        fields.insert("phones".into(), list(&self.phones));
        fields.insert("emails".into(), list(&self.emails));
        fields.insert("websites".into(), list(&self.websites));
        fields.insert("addresses".into(), list(&self.addresses));
    }
}

/// A list as it is stored. Plain structs of strings: there is nothing in
/// them JSON cannot say.
fn list<T: Serialize>(entries: &[T]) -> Value {
    serde_json::to_value(entries).unwrap_or_else(|_| Value::Array(Vec::new()))
}

impl Replica {
    /// All of them, the bin's too. The one marked as the user's own is
    /// found here: the one marked last, of those not in the bin.
    fn every_contact(&self) -> impl Iterator<Item = Contact> {
        let mut contacts: Vec<Contact> =
            self.list().into_iter().filter(|item| item.content.kind == KIND).map(|item| Contact::of(&item)).collect();
        let me = contacts
            .iter()
            .filter(|contact| contact.trashed_at.is_none() && contact.me_since.is_some())
            .max_by_key(|contact| (contact.me_since, contact.id.clone()))
            .map(|contact| contact.id.clone());
        for contact in &mut contacts {
            contact.me = me.as_ref() == Some(&contact.id);
        }
        contacts.into_iter()
    }

    fn contact_fields(&self, id: &str) -> Result<Fields> {
        let item = self.get(id).filter(|item| item.content.kind == KIND).ok_or(Error::NotFound(id.into()))?;
        Ok(item.content.fields)
    }

    /// Every contact that is not in the bin, by name, after the user's own.
    pub fn contacts(&self) -> Vec<Contact> {
        let mut contacts: Vec<Contact> = self.every_contact().filter(|contact| contact.trashed_at.is_none()).collect();
        contacts.sort_by_cached_key(|contact| (!contact.me, contact.title.to_lowercase(), contact.id.clone()));
        contacts
    }

    /// The contacts in the bin, the most recently binned first.
    pub fn contact_bin(&self) -> Vec<Contact> {
        let mut contacts: Vec<Contact> = self.every_contact().filter(|contact| contact.trashed_at.is_some()).collect();
        contacts.sort_by_key(|contact| std::cmp::Reverse(contact.trashed_at));
        contacts
    }

    pub fn contact(&self, id: &str) -> Option<Contact> {
        self.every_contact().find(|contact| contact.id == id)
    }

    /// Says that a contact is the user's own card, or that it is not after
    /// all. There is one at most: saying it of one takes it from the other.
    pub fn set_my_contact(&mut self, id: &str, mine: bool, now: i64) -> Result<()> {
        let mut fields = self.contact_fields(id)?;
        if mine {
            let others: Vec<String> = self
                .every_contact()
                .filter(|contact| contact.me_since.is_some() && contact.id != id)
                .map(|contact| contact.id)
                .collect();
            for other in others {
                let mut fields = self.contact_fields(&other)?;
                fields.remove(ME);
                self.update(&other, fields, now)?;
            }
            fields.insert(ME.into(), now.into());
        } else if fields.remove(ME).is_none() {
            return Ok(());
        }
        self.update(id, fields, now).map(|_| ())
    }

    /// The contacts a search finds: those with every word of it somewhere in
    /// them. An empty search finds them all.
    pub fn find_contacts(&self, text: &str) -> Vec<Contact> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        self.contacts().into_iter().filter(|contact| contact.has(&words)).collect()
    }

    /// Writes a contact: a new one without `id`, else that one changed.
    /// Fields a later version of an app may have added are kept. Says which
    /// contact it is.
    pub fn save_contact(&mut self, id: Option<&str>, typed: &Typed, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => self.contact_fields(id)?,
            None => Fields::new(),
        };
        typed.tidy()?.write(&mut fields);
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(KIND, fields, now),
        }
    }

    /// Makes a contact what it was in an earlier version, given as what was
    /// filled in then. That is one more change: the versions in between
    /// stay in the history.
    pub fn revert_contact(&mut self, id: &str, version: &Typed, now: i64) -> Result<()> {
        self.save_contact(Some(id), version, now).map(|_| ())
    }

    /// Deleting a contact puts it in the bin, on every device; it stays
    /// there until it is restored or the bin is emptied.
    pub fn trash_contact(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.contact_fields(id)?;
        fields.insert(TRASHED.into(), now.into());
        self.update(id, fields, now).map(|_| ())
    }

    /// Takes a contact back out of the bin.
    pub fn restore_contact(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.contact_fields(id)?;
        fields.remove(TRASHED);
        self.update(id, fields, now).map(|_| ())
    }

    /// Deletes the contacts in the bin for good. The other apps' bins are
    /// not touched.
    pub fn empty_contact_bin(&mut self, now: i64) -> Result<usize> {
        let bin = self.contact_bin();
        for contact in &bin {
            self.delete(&contact.id, now)?;
        }
        Ok(bin.len())
    }

    /// What to tell the user of the contacts about a sync; empty when nothing.
    /// Only what touched a contact is theirs to say.
    pub fn contact_sync_notice(&self, outcome: &crate::SyncOutcome) -> String {
        let ours = |id: &String| self.contact(id).is_some();
        if outcome.conflicts.iter().any(|c| ours(&c.id) || ours(&c.copy_id)) {
            "A contact was changed on two devices at once. Both versions were kept; look for “Conflict copy”.".into()
        } else if outcome.refused.iter().any(ours) {
            "The server offered a deletion or an older version of a contact that did not come from your devices. Your version was kept.".into()
        } else {
            crate::notes::rolled_back_notice(outcome)
        }
    }

    fn fresh_contacts(&self, file: &ContactFile) -> (Vec<usize>, usize) {
        let here: Vec<Typed> = self.every_contact().map(|contact| contact.typed()).collect();
        let mut fresh = Vec::new();
        let mut conflicts = 0;
        for (index, contact) in file.contacts.iter().enumerate() {
            if let Some(meta) = file.metadata.get(&index) {
                if !self.contains_id(&meta.id) {
                    fresh.push(index);
                } else if !self.contact(&meta.id).is_some_and(|known| known.typed() == *contact) {
                    conflicts += 1;
                }
            } else if !here.contains(contact) {
                fresh.push(index);
            }
        }
        (fresh, conflicts)
    }

    /// What importing the file would do, in words.
    pub fn contact_import_summary(&self, file: &ContactFile) -> Summary {
        let (new, conflicts) = self.fresh_contacts(file);
        let keep_me =
            new.iter().any(|i| file.metadata.get(i).is_some_and(|m| m.me)) && self.every_contact().any(|c| c.me);
        let fresh = new.len();
        let contacts = |n| count(n, "contact", "contacts");
        let known = file.contacts.len() - fresh - conflicts;
        let facts = [
            (conflicts, format!("Different contacts with existing IDs will be skipped — {conflicts}.")),
            (usize::from(keep_me), "Your current Me card will stay selected.".into()),
            (known, format!("{} already here and will be left alone.", count(known, "is", "are"))),
            (file.empty, format!("{} nothing in it and will be skipped.", count(file.empty, "card has", "cards have"))),
            (
                file.photos,
                format!(
                    "{} a photo; photos are not kept yet and will be left out.",
                    count(file.photos, "contact has", "contacts have")
                ),
            ),
        ];
        Summary {
            headline: format!("{} in this file.", contacts(file.contacts.len())),
            facts: facts.into_iter().filter(|(n, _)| *n > 0).map(|(_, fact)| fact).collect(),
            fresh,
            action: if fresh > 0 { format!("Import {}", contacts(fresh)) } else { "Nothing new to import".into() },
        }
    }

    /// Brings in the contacts of the file that are not here yet; says how
    /// many. One that is here already, in the bin or not, is left alone, so
    /// the same file can be imported twice.
    pub fn import_contacts(&mut self, file: &ContactFile, now: i64) -> Result<usize> {
        let (fresh, _) = self.fresh_contacts(file);
        let mut has_me = self.every_contact().any(|c| c.me);
        for index in &fresh {
            let contact = &file.contacts[*index];
            if let Some(meta) = file.metadata.get(index) {
                let mut fields = Fields::new();
                contact.write(&mut fields);
                if meta.me && !has_me {
                    fields.insert(ME.into(), meta.updated.into());
                    has_me = true;
                }
                self.insert_new(
                    meta.id.clone(),
                    Content {
                        kind: KIND.into(),
                        created_at: meta.created,
                        updated_at: meta.updated,
                        version: 1,
                        conflict_of: None,
                        fields,
                    },
                );
            } else {
                self.save_contact(None, contact, now)?;
            }
        }
        Ok(fresh.len())
    }

    /// Every contact that is not in the bin as a vCard file (version 3.0,
    /// which every address book reads). Nothing in it is encrypted.
    pub fn export_contacts_vcf(&self) -> String {
        self.contacts().iter().map(vcard).collect()
    }
}

/// "1 contact", "3 contacts".
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What changed between two versions of a contact, in words.
pub fn what_changed(deleted: bool, contact: Option<&Contact>, older: Option<Option<&Contact>>) -> String {
    let Some(contact) = contact else {
        return if deleted { "Deleted" } else { "Cannot be read" }.into();
    };
    let older = match older {
        None => return "Created".into(),
        Some(None) => return "Restored".into(),
        Some(Some(older)) => older,
    };
    let (new, old) = (contact.typed(), older.typed());
    let pairs = [
        ("name", (&new.given, &new.middle, &new.family) != (&old.given, &old.middle, &old.family)),
        ("nickname", new.nickname != old.nickname),
        ("company", new.company != old.company),
        ("job title", new.job != old.job),
        ("phone numbers", new.phones != old.phones),
        ("email addresses", new.emails != old.emails),
        ("websites", new.websites != old.websites),
        ("addresses", new.addresses != old.addresses),
        ("birthday", new.birthday != old.birthday),
        ("notes", new.notes != old.notes),
    ];
    let mut parts: Vec<&str> = pairs.iter().filter(|(_, changed)| *changed).map(|(name, _)| *name).collect();
    if contact.trashed_at.is_some() != older.trashed_at.is_some() {
        parts.push(if contact.trashed_at.is_some() { "put in the bin" } else { "taken out of the bin" });
    }
    if parts.is_empty() {
        "No visible change".into()
    } else {
        format!("Changed: {}", parts.join(", "))
    }
}

// ---- vCard files ----

/// The contacts of a vCard file, read but not yet imported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactFile {
    pub contacts: Vec<Typed>,
    metadata: std::collections::BTreeMap<usize, CardMeta>,
    /// Cards with nothing in them that a contact keeps.
    pub empty: usize,
    /// Contacts that came with a photo, which is left out.
    pub photos: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CardMeta {
    id: String,
    created: i64,
    updated: i64,
    me: bool,
}

fn card_meta(card: &[Property]) -> Result<Option<CardMeta>> {
    let value = |key: &str| card.iter().find(|p| p.name == key).map(Property::text);
    if value("X-MYSYNC-VERSION").is_none() {
        return Ok(None);
    }
    let invalid = || Error::Import("Invalid mysync contact metadata.".into());
    if value("X-MYSYNC-VERSION").as_deref() != Some("1") {
        return Err(invalid());
    }
    let date = |key: &str| value(key).and_then(|s| s.parse::<i64>().ok()).ok_or_else(invalid);
    Ok(Some(CardMeta {
        id: value("UID").filter(|id| crate::transfer::valid_id(id)).ok_or_else(invalid)?,
        created: date("X-MYSYNC-CREATED")?,
        updated: date("X-MYSYNC-UPDATED")?,
        me: value("X-MYSYNC-ME").as_deref() == Some("1"),
    }))
}

/// One line of a card: `item1.TEL;TYPE=CELL:+41 79 123 45 67`.
struct Property {
    /// Ties a property to its label: `item1`.
    group: String,
    /// In capitals.
    name: String,
    /// In capitals: `TYPE=CELL`, or just `CELL` as vCard 2.1 writes it.
    params: Vec<String>,
    value: String,
}

impl Property {
    fn read(line: &str) -> Option<Property> {
        // The value starts at the first colon that is not inside quotes.
        let mut quoted = false;
        let colon = line.char_indices().find_map(|(at, c)| {
            quoted ^= c == '"';
            (c == ':' && !quoted).then_some(at)
        })?;
        let (head, value) = (&line[..colon], &line[colon + 1..]);
        let mut params = head.split(';').map(|part| part.trim().to_uppercase());
        let name = params.next()?;
        let (group, name) = match name.rsplit_once('.') {
            Some((group, name)) => (group.to_string(), name.to_string()),
            None => (String::new(), name),
        };
        let params: Vec<String> = params.collect();
        let mut value = value.to_string();
        if params.iter().any(|param| param == "ENCODING=QUOTED-PRINTABLE" || param == "QUOTED-PRINTABLE") {
            value = quoted_printable(&value);
        }
        Some(Property { group, name, params, value })
    }

    /// What kinds the property says it is, small: `cell`, `home`.
    fn types(&self) -> Vec<String> {
        let mut types = Vec::new();
        for param in &self.params {
            let listed = match param.split_once('=') {
                Some(("TYPE", listed)) => listed,
                Some(_) => continue,
                None => param.as_str(),
            };
            types.extend(listed.split(',').map(|kind| kind.trim().trim_matches('"').to_lowercase()));
        }
        types
    }

    /// The parts of a value with several, such as a name's.
    fn parts(&self) -> Vec<String> {
        let mut parts = vec![String::new()];
        let mut chars = self.value.chars();
        while let Some(c) = chars.next() {
            match c {
                ';' => parts.push(String::new()),
                '\\' => {
                    if let (Some(part), Some(next)) = (parts.last_mut(), chars.next()) {
                        part.push(if next == 'n' || next == 'N' { '\n' } else { next });
                    }
                }
                c => {
                    if let Some(part) = parts.last_mut() {
                        part.push(c);
                    }
                }
            }
        }
        parts
    }

    /// A value that is one text, semicolons and all.
    fn text(&self) -> String {
        self.parts().join(";")
    }
}

fn quoted_printable(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'=').then(|| text.get(at + 1..at + 3)).flatten();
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

/// The lines of the file with those that were folded put back together.
fn unfolded(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut soft_break = false;
    for line in text.lines() {
        let continued = line.strip_prefix([' ', '\t']);
        match (lines.last_mut(), continued, soft_break) {
            (Some(last), _, true) => last.push_str(line),
            (Some(last), Some(rest), _) => last.push_str(rest),
            _ => lines.push(line.to_string()),
        }
        // vCard 2.1 breaks a quoted-printable value with an equals sign.
        soft_break = false;
        if let Some(last) = lines.last_mut() {
            if last.ends_with('=') && last.to_uppercase().contains("QUOTED-PRINTABLE") {
                last.pop();
                soft_break = true;
            }
        }
    }
    lines
}

/// What Apple's address book and the standard call a kind of number or address.
fn label_of(types: &[String], custom: Option<&String>) -> String {
    if let Some(custom) = custom {
        // Apple writes its own labels as `_$!<Mobile>!$_`.
        let label = custom.trim().trim_start_matches("_$!<").trim_end_matches(">!$_");
        return tidy_label(label);
    }
    let has = |kind: &str| types.iter().any(|t| t == kind);
    let place = ["home", "work"].into_iter().find(|place| has(place));
    let label = if has("fax") {
        place.map_or("fax".into(), |place| format!("{place} fax"))
    } else if has("cell") || has("mobile") || has("iphone") {
        "mobile".into()
    } else if let Some(place) = place {
        place.into()
    } else if has("main") {
        "main".into()
    } else if has("other") {
        "other".into()
    } else {
        String::new()
    };
    label
}

/// Reads a birthday as a card writes it: `1990-05-17`, `19900517`,
/// `--0517`, with or without a time after it. Apple writes a birthday
/// without a year as one in 1604.
fn birthday_of(value: &str) -> String {
    let date = value.split(['T', ' ']).next().unwrap_or_default();
    let (year, rest) = match date.strip_prefix("--") {
        Some(rest) => ("", rest),
        None => (date.get(..4).unwrap_or_default(), date.get(4..).unwrap_or_default()),
    };
    let rest: String = rest.chars().filter(|c| *c != '-').collect();
    let (Some(month), Some(day)) = (rest.get(..2), rest.get(2..)) else {
        return String::new();
    };
    let text =
        if year.is_empty() || year == "1604" { format!("--{month}-{day}") } else { format!("{year}-{month}-{day}") };
    birthday(&text).unwrap_or_default()
}

fn contact_of(card: &[Property]) -> (Option<Typed>, bool) {
    let mut typed = Typed::default();
    let mut full_name = String::new();
    let mut photo = false;
    let custom = |property: &Property| {
        (!property.group.is_empty())
            .then(|| card.iter().find(|other| other.name == "X-ABLABEL" && other.group == property.group))
            .flatten()
            .map(|label| label.text())
    };
    let labelled = |property: &Property| Labelled {
        label: label_of(&property.types(), custom(property).as_ref()),
        value: property.text(),
    };
    for property in card {
        let parts = property.parts();
        let part = |at: usize| parts.get(at).map(|part| part.trim().to_string()).unwrap_or_default();
        match property.name.as_str() {
            "N" => {
                // Family; given; other given names; what goes before; what comes after.
                typed.given = one_line(&format!("{} {}", part(3), part(1)));
                typed.middle = part(2);
                typed.family = one_line(&format!("{} {}", part(0), part(4)));
            }
            "FN" => full_name = property.text(),
            "NICKNAME" => typed.nickname = property.text(),
            "ORG" => typed.company = part(0),
            "TITLE" => typed.job = property.text(),
            "TEL" => typed.phones.push(labelled(property)),
            "EMAIL" => typed.emails.push(labelled(property)),
            "URL" => typed.websites.push(labelled(property)),
            "ADR" => {
                // Box; flat; street; city; region; postcode; country.
                let street = [part(0), part(1), part(2)].into_iter().filter(|line| !line.is_empty());
                typed.addresses.push(Address {
                    label: label_of(&property.types(), custom(property).as_ref()),
                    street: street.collect::<Vec<_>>().join("\n"),
                    city: part(3),
                    region: part(4),
                    postcode: part(5),
                    country: part(6),
                });
            }
            "BDAY" => typed.birthday = birthday_of(property.value.trim()),
            "NOTE" => typed.notes = property.text(),
            "PHOTO" => photo = true,
            _ => {}
        }
    }
    // A card with only the name in one piece: better whole than guessed apart.
    if typed.given.is_empty() && typed.family.is_empty() && one_line(&full_name) != one_line(&typed.company) {
        typed.given = full_name;
    }
    match typed.tidy() {
        Ok(typed) => (Some(typed), photo),
        Err(_) => (None, false),
    }
}

/// Reads a vCard file (`.vcf`), as address books export them: versions 2.1,
/// 3.0 and 4.0, one card or many.
pub fn read_vcards(file: &[u8]) -> Result<ContactFile> {
    let text = String::from_utf8_lossy(file);
    let text = text.trim_start_matches('\u{feff}');
    let mut out = ContactFile::default();
    let mut ids = std::collections::HashSet::new();
    let mut card: Option<Vec<Property>> = None;
    let mut cards = 0;
    for line in unfolded(text) {
        let Some(property) = Property::read(&line) else { continue };
        let value = property.value.trim().to_uppercase();
        match (property.name.as_str(), value.as_str()) {
            ("BEGIN", "VCARD") => card = Some(Vec::new()),
            ("END", "VCARD") => {
                if let Some(card) = card.take() {
                    cards += 1;
                    match contact_of(&card) {
                        (Some(contact), photo) => {
                            out.photos += usize::from(photo);
                            if let Some(meta) = card_meta(&card)? {
                                if !ids.insert(meta.id.clone()) {
                                    return Err(Error::Import("Duplicate mysync contact ID in this file.".into()));
                                }
                                out.metadata.insert(out.contacts.len(), meta);
                                out.contacts.push(contact);
                            } else if !out.contacts.contains(&contact) {
                                out.contacts.push(contact);
                            }
                        }
                        (None, _) => out.empty += 1,
                    }
                }
            }
            _ => {
                if let Some(card) = card.as_mut() {
                    card.push(property);
                }
            }
        }
    }
    if cards == 0 {
        return Err(Error::Import(
            "This is not a file of contacts. Export them from your address book as vCard (.vcf).".into(),
        ));
    }
    Ok(out)
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | ';' | ',' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// The `TYPE` a label is written as; none for a label of the user's own.
fn types_of(label: &str, phone: bool) -> Option<&'static str> {
    Some(match label {
        "" => "",
        "mobile" if phone => "CELL",
        "home" => "HOME",
        "work" => "WORK",
        "main" if phone => "MAIN",
        "fax" if phone => "FAX",
        "home fax" if phone => "HOME,FAX",
        "work fax" if phone => "WORK,FAX",
        "other" => "OTHER",
        _ => return None,
    })
}

/// A contact as a card.
fn vcard(contact: &Contact) -> String {
    let mut lines: Vec<String> = vec!["BEGIN:VCARD".into(), "VERSION:3.0".into()];
    lines.push(format!("N:{};{};{};;", escaped(&contact.family), escaped(&contact.given), escaped(&contact.middle)));
    lines.push(format!("FN:{}", escaped(&contact.title)));
    let singles = [("NICKNAME", &contact.nickname), ("ORG", &contact.company), ("TITLE", &contact.job)];
    for (name, value) in singles {
        if !value.is_empty() {
            lines.push(format!("{name}:{}", escaped(value)));
        }
    }
    if contact.given.is_empty() && contact.family.is_empty() && !contact.company.is_empty() {
        lines.push("X-ABShowAs:COMPANY".into());
    }
    let mut group = 0;
    let mut add = |lines: &mut Vec<String>, name: &str, label: &str, value: String| match types_of(label, name == "TEL")
    {
        Some("") => lines.push(format!("{name}:{value}")),
        Some(types) => lines.push(format!("{name};TYPE={types}:{value}")),
        None => {
            // A label of the user's own, the way Apple's address book writes one.
            group += 1;
            lines.push(format!("item{group}.{name}:{value}"));
            lines.push(format!("item{group}.X-ABLabel:{}", escaped(label)));
        }
    };
    for phone in &contact.phones {
        add(&mut lines, "TEL", &phone.label, escaped(&phone.value));
    }
    for email in &contact.emails {
        add(&mut lines, "EMAIL", &email.label, escaped(&email.value));
    }
    for address in &contact.addresses {
        let parts = address.parts().map(|part| escaped(part)).join(";");
        add(&mut lines, "ADR", &address.label, format!(";;{parts}"));
    }
    for website in &contact.websites {
        add(&mut lines, "URL", &website.label, escaped(&website.value));
    }
    match contact.birthday.strip_prefix("--") {
        // Without a year, the way Apple's address book writes it.
        Some(day) => lines.push(format!("BDAY;X-APPLE-OMIT-YEAR=1604:1604-{day}")),
        None if !contact.birthday.is_empty() => lines.push(format!("BDAY:{}", contact.birthday)),
        None => {}
    }
    if !contact.notes.is_empty() {
        lines.push(format!("NOTE:{}", escaped(&contact.notes)));
    }
    lines.push(format!("UID:{}", escaped(&contact.id)));
    lines.push("X-MYSYNC-VERSION:1".into());
    lines.push(format!("X-MYSYNC-CREATED:{}", contact.created_at));
    lines.push(format!("X-MYSYNC-UPDATED:{}", contact.updated_at));
    if contact.me {
        lines.push("X-MYSYNC-ME:1".into());
    }
    lines.push("END:VCARD".into());
    lines.iter().map(|line| folded(line)).collect()
}

/// A line of at most 75 bytes, the rest of it on lines that start with a space.
fn folded(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut length = 0;
    for c in line.chars() {
        if length + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            length = 1;
        }
        out.push(c);
        length += c.len_utf8();
    }
    out + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use crate::replica::testing::MemoryServer;

    const KEY: crypto::Key = [7; 32];

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

    fn entry(label: &str, value: &str) -> Labelled {
        Labelled { label: label.into(), value: value.into() }
    }

    fn named(given: &str, family: &str) -> Typed {
        Typed { given: given.into(), family: family.into(), ..Typed::default() }
    }

    fn titles(contacts: &[Contact]) -> Vec<&str> {
        contacts.iter().map(|contact| contact.title.as_str()).collect()
    }

    /// Syncs until there is nothing left to do; says every conflict on the way.
    fn sync(replica: &mut Replica, server: &mut MemoryServer) -> crate::SyncOutcome {
        let mut conflicts = Vec::new();
        loop {
            let request = replica.begin_sync().unwrap();
            let mut outcome = replica.finish_sync(&server.sync(&request)).unwrap();
            conflicts.append(&mut outcome.conflicts);
            if !outcome.more {
                return crate::SyncOutcome { conflicts, ..outcome };
            }
        }
    }

    #[test]
    fn a_contact_is_written_tidied_and_read() {
        let mut replica = replica();
        let typed = Typed {
            given: " Ada  ".into(),
            family: "Lovelace".into(),
            company: "Analytical Engines".into(),
            phones: vec![
                entry("Mobile", " +41 79  123 45 67 "),
                entry("", ""),
                entry("mobile", "+41 79 123 45 67"),
                entry("Boat", "044 555"),
            ],
            emails: vec![entry("work", "ada@example.org")],
            addresses: vec![
                Address { label: "home".into(), street: " 1 Main St \n\n Flat 2".into(), ..Address::default() },
                Address { label: "work".into(), ..Address::default() },
            ],
            birthday: " 1815-12-10 ".into(),
            notes: "Met in London\n\n".into(),
            ..Typed::default()
        };
        let id = replica.save_contact(None, &typed, 5).unwrap();
        let contact = replica.contact(&id).unwrap();
        assert_eq!(contact.title, "Ada Lovelace");
        assert_eq!(contact.phones, [entry("mobile", "+41 79 123 45 67"), entry("Boat", "044 555")]);
        assert_eq!(contact.addresses.len(), 1);
        assert_eq!(contact.addresses[0].street, "1 Main St\nFlat 2");
        assert_eq!((contact.birthday.as_str(), contact.notes.as_str()), ("1815-12-10", "Met in London"));
        assert!(contact.unsent && contact.created_at == 5);

        // What another version of an app added is kept through an edit.
        let mut fields = replica.get(&id).unwrap().content.fields;
        fields.insert("pronouns".into(), "she".into());
        replica.update(&id, fields, 6).unwrap();
        replica.save_contact(Some(&id), &Typed { job: "Mathematician".into(), ..contact.typed() }, 7).unwrap();
        assert_eq!(replica.get(&id).unwrap().content.fields["pronouns"], "she");
        assert_eq!(replica.contact(&id).unwrap().job, "Mathematician");

        // What cannot be a contact is refused, in words.
        for bad in [Typed::default(), Typed { birthday: "10.12.1815".into(), ..named("A", "") }] {
            assert!(matches!(replica.save_contact(None, &bad, 8), Err(Error::Refused(_))));
        }
        assert!(matches!(replica.save_contact(Some("nope"), &named("A", ""), 8), Err(Error::NotFound(_))));
    }

    #[test]
    fn birthdays_are_real_days() {
        for good in ["1990-05-17", "--05-17", "2024-02-29", "--02-29", "0001-01-01"] {
            assert_eq!(birthday(good).as_deref(), Some(good));
        }
        for bad in [
            "",
            "1990-5-17",
            "2023-02-29",
            "--13-01",
            "--04-31",
            "1990-05-17x",
            "17-05-1990",
            "0000-01-01",
            "é990-05-17",
        ] {
            assert_eq!(birthday(bad), None, "{bad}");
        }
        assert_eq!(birthday_of("19900517"), "1990-05-17");
        assert_eq!(birthday_of("1990-05-17T00:00:00Z"), "1990-05-17");
        assert_eq!(birthday_of("--0517"), "--05-17");
        assert_eq!(birthday_of("1604-05-17"), "--05-17");
        assert_eq!(birthday_of("soon"), "");
    }

    #[test]
    fn a_contact_is_called_by_the_best_there_is() {
        let mut replica = replica();
        let company = Typed { company: "Zeta Ltd".into(), ..Typed::default() };
        let email = Typed { emails: vec![entry("", "m@example.org")], ..Typed::default() };
        let phone = Typed { phones: vec![entry("", "044 123")], ..Typed::default() };
        for typed in [named("bob", "Stone"), named("", "Ames"), company, email, phone] {
            replica.save_contact(None, &typed, 1).unwrap();
        }
        assert_eq!(titles(&replica.contacts()), ["044 123", "Ames", "bob Stone", "m@example.org", "Zeta Ltd"]);
    }

    #[test]
    fn a_search_looks_everywhere_and_finds_numbers_however_spaced() {
        let mut replica = replica();
        let ada = Typed {
            phones: vec![entry("mobile", "+41 (79) 123-45-67")],
            addresses: vec![Address { city: "Zürich".into(), ..Address::default() }],
            ..named("Ada", "Lovelace")
        };
        replica.save_contact(None, &ada, 1).unwrap();
        replica.save_contact(None, &Typed { notes: "plumber".into(), ..named("Bob", "Stone") }, 1).unwrap();
        assert_eq!(replica.find_contacts("").len(), 2);
        for found in ["ada", "LOVE ada", "zürich", "7912345", "79 123 45", "+41 79"] {
            assert_eq!(titles(&replica.find_contacts(found)), ["Ada Lovelace"], "{found}");
        }
        assert_eq!(titles(&replica.find_contacts("plumb")), ["Bob Stone"]);
        assert!(replica.find_contacts("ada plumber").is_empty() && replica.find_contacts("99").is_empty());
    }

    #[test]
    fn the_bin_holds_contacts_until_it_is_emptied() {
        let mut replica = replica();
        let ada = replica.save_contact(None, &named("Ada", ""), 1).unwrap();
        let bob = replica.save_contact(None, &named("Bob", ""), 1).unwrap();
        let note = replica.create_note("A note", "x", &[], 1).unwrap();
        replica.trash(&note, 2).unwrap();
        replica.trash_contact(&ada, 2).unwrap();
        replica.trash_contact(&bob, 3).unwrap();
        assert!(replica.contacts().is_empty());
        assert_eq!(titles(&replica.contact_bin()), ["Bob", "Ada"]);
        replica.restore_contact(&ada, 4).unwrap();
        assert_eq!(titles(&replica.contacts()), ["Ada"]);
        assert_eq!(replica.empty_contact_bin(5).unwrap(), 1);
        assert!(replica.contact(&bob).is_none() && replica.bin().len() == 1);
    }

    #[test]
    fn one_contact_is_the_users_own_and_leads_the_list() {
        let mut replica = replica();
        let ada = replica.save_contact(None, &named("Ada", ""), 1).unwrap();
        let bob = replica.save_contact(None, &named("Bob", ""), 1).unwrap();
        let zoe = replica.save_contact(None, &named("Zoe", ""), 1).unwrap();
        assert!(replica.contacts().iter().all(|contact| !contact.me));

        replica.set_my_contact(&zoe, true, 2).unwrap();
        assert_eq!(titles(&replica.contacts()), ["Zoe", "Ada", "Bob"]);
        assert!(replica.contact(&zoe).unwrap().me && !replica.contact(&ada).unwrap().me);
        assert_eq!(titles(&replica.find_contacts("o")), ["Zoe", "Bob"]);

        // Saying it of another takes it from the first; an edit keeps it.
        replica.set_my_contact(&bob, true, 3).unwrap();
        replica.save_contact(Some(&bob), &named("Bob", "Builder"), 4).unwrap();
        assert_eq!(titles(&replica.contacts()), ["Bob Builder", "Ada", "Zoe"]);
        assert_eq!(replica.contacts().iter().filter(|contact| contact.me).count(), 1);

        // In the bin it is nobody's card; taken back out it is again.
        replica.trash_contact(&bob, 5).unwrap();
        assert!(replica.contacts().iter().all(|contact| !contact.me) && !replica.contact_bin()[0].me);
        replica.restore_contact(&bob, 6).unwrap();
        assert!(replica.contacts()[0].me);

        replica.set_my_contact(&bob, false, 7).unwrap();
        assert_eq!(titles(&replica.contacts()), ["Ada", "Bob Builder", "Zoe"]);
        assert!(replica.set_my_contact("nothing", true, 8).is_err());
    }

    #[test]
    fn two_devices_saying_it_of_two_contacts_leave_the_later_one() {
        let mut server = MemoryServer::default();
        let mut one = Replica::load(KEY, std::iter::empty()).unwrap();
        let mut two = Replica::load(KEY, std::iter::empty()).unwrap();
        let ada = one.save_contact(None, &named("Ada", ""), 1).unwrap();
        let bob = one.save_contact(None, &named("Bob", ""), 1).unwrap();
        sync(&mut one, &mut server);
        sync(&mut two, &mut server);

        one.set_my_contact(&ada, true, 2).unwrap();
        two.set_my_contact(&bob, true, 3).unwrap();
        sync(&mut one, &mut server);
        sync(&mut two, &mut server);
        sync(&mut one, &mut server);
        for replica in [&one, &two] {
            let mine: Vec<String> = replica.contacts().into_iter().filter(|c| c.me).map(|c| c.title).collect();
            assert_eq!(mine, ["Bob"]);
            assert_eq!(titles(&replica.contacts()), ["Bob", "Ada"]);
        }
    }

    #[test]
    fn numbers_added_on_two_devices_are_both_kept() {
        let mut server = MemoryServer::default();
        let mut one = Replica::load(KEY, std::iter::empty()).unwrap();
        let mut two = Replica::load(KEY, std::iter::empty()).unwrap();
        let typed = Typed { phones: vec![entry("home", "044 1")], ..named("Ada", "Lovelace") };
        let id = one.save_contact(None, &typed, 1).unwrap();
        sync(&mut one, &mut server);
        sync(&mut two, &mut server);

        let mut first = typed.clone();
        first.phones.push(entry("mobile", "079 2"));
        first.company = "Engines".into();
        one.save_contact(Some(&id), &first, 2).unwrap();
        let mut second = typed.clone();
        second.phones.push(entry("work", "044 3"));
        second.notes = "Likes maths".into();
        two.save_contact(Some(&id), &second, 3).unwrap();
        sync(&mut one, &mut server);
        let outcome = sync(&mut two, &mut server);
        sync(&mut one, &mut server);

        assert!(outcome.conflicts.is_empty());
        let merged = two.contact(&id).unwrap();
        assert_eq!(merged.typed(), one.contact(&id).unwrap().typed());
        assert_eq!(merged.phones.len(), 3);
        assert_eq!((merged.company.as_str(), merged.notes.as_str()), ("Engines", "Likes maths"));

        // The same name changed two ways cannot be merged: both are kept.
        one.save_contact(Some(&id), &Typed { given: "Augusta".into(), ..merged.typed() }, 4).unwrap();
        two.save_contact(Some(&id), &Typed { given: "A.".into(), ..merged.typed() }, 5).unwrap();
        sync(&mut one, &mut server);
        let outcome = sync(&mut two, &mut server);
        assert_eq!(outcome.conflicts.len(), 1);
        assert_eq!(two.contacts().len(), 2);
        let said = two.contact_sync_notice(&outcome);
        assert!(said.starts_with("A contact was changed on two devices"));
        assert!(two.note_sync_notice(&outcome).is_empty() && two.task_sync_notice(&outcome).is_empty());
        assert!(two.login_sync_notice(&outcome).is_empty());
    }

    const APPLE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Apple Inc.//iOS 18.1//EN\r\nN:Lovelace;Ada;King;Countess;\r\nFN:Countess Ada King Lovelace\r\nNICKNAME:AAL\r\nORG:Analytical Engines;Research\r\nTITLE:Mathematician\r\nEMAIL;type=INTERNET;type=WORK;type=pref:ada@example.org\r\nTEL;type=CELL;type=VOICE;type=pref:+41 79 123 45 67\r\nTEL;type=HOME;type=FAX:044 555\r\nitem1.TEL:044 777\r\nitem1.X-ABLabel:Boat\r\nitem2.ADR;type=HOME;type=pref:;;1 Main St\\nFlat 2;London;;W1;United Kingdom\r\nitem2.X-ABADR:gb\r\nitem3.URL;type=pref:https://example.org/a\\,b\r\nitem3.X-ABLabel:_$!<HomePage>!$_\r\nBDAY;value=date:1815-12-10\r\nNOTE:First line\\nsecond\\; line with a very long tail that the address bo\r\n ok folds over two lines\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQSkZJRgABAQAAAQABAAD\r\n /2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsK\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nN:;;;;\r\nFN:Zeta Ltd\r\nORG:Zeta Ltd;\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-02-29\r\nTEL;type=MAIN:0800 1\r\nX-ABShowAs:COMPANY\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nN:;;;;\r\nEND:VCARD\r\n";

    #[test]
    fn a_vcard_file_from_an_iphone_is_read() {
        let file = read_vcards(APPLE.as_bytes()).unwrap();
        assert_eq!((file.contacts.len(), file.empty, file.photos), (2, 1, 1));
        let ada = &file.contacts[0];
        assert_eq!(
            (ada.given.as_str(), ada.middle.as_str(), ada.family.as_str()),
            ("Countess Ada", "King", "Lovelace")
        );
        assert_eq!(
            (ada.nickname.as_str(), ada.company.as_str(), ada.job.as_str()),
            ("AAL", "Analytical Engines", "Mathematician")
        );
        assert_eq!(ada.emails, [entry("work", "ada@example.org")]);
        assert_eq!(
            ada.phones,
            [entry("mobile", "+41 79 123 45 67"), entry("home fax", "044 555"), entry("Boat", "044 777")]
        );
        assert_eq!(
            ada.addresses,
            [Address {
                label: "home".into(),
                street: "1 Main St\nFlat 2".into(),
                city: "London".into(),
                region: String::new(),
                postcode: "W1".into(),
                country: "United Kingdom".into(),
            }]
        );
        assert_eq!(ada.websites, [entry("HomePage", "https://example.org/a,b")]);
        assert_eq!(ada.birthday, "1815-12-10");
        assert_eq!(
            ada.notes,
            "First line\nsecond; line with a very long tail that the address book folds over two lines"
        );
        let zeta = &file.contacts[1];
        assert_eq!((zeta.given.as_str(), zeta.company.as_str(), zeta.birthday.as_str()), ("", "Zeta Ltd", "--02-29"));
        assert_eq!(zeta.phones, [entry("main", "0800 1")]);
    }

    #[test]
    fn older_and_newer_vcards_are_read_too() {
        let old = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=BCller;J=C3=\n=BCrg\nTEL;CELL;PREF:079 1\nTEL;WORK;FAX:044 2\nEMAIL;INTERNET:j@example.org\nEND:VCARD\n";
        let file = read_vcards(old.as_bytes()).unwrap();
        let contact = &file.contacts[0];
        assert_eq!((contact.given.as_str(), contact.family.as_str()), ("Jürg", "Müller"));
        assert_eq!(contact.phones, [entry("mobile", "079 1"), entry("work fax", "044 2")]);
        assert_eq!(contact.emails, [entry("", "j@example.org")]);

        let new = "\u{feff}begin:vcard\nVERSION:4.0\nFN:Grace Hopper\nTEL;VALUE=uri;TYPE=\"cell,voice\":tel:+1-555-0100\nEMAIL;TYPE=home:g@example.org\nBDAY:--1209\nEND:VCARD\n";
        let file = read_vcards(new.as_bytes()).unwrap();
        let contact = &file.contacts[0];
        assert_eq!((contact.given.as_str(), contact.birthday.as_str()), ("Grace Hopper", "--12-09"));
        assert_eq!(contact.phones, [entry("mobile", "tel:+1-555-0100")]);
        assert_eq!(contact.emails, [entry("home", "g@example.org")]);

        for bad in ["", "name,phone\nAda,1\n", "BEGIN:VCALENDAR\nEND:VCALENDAR\n"] {
            assert!(matches!(read_vcards(bad.as_bytes()), Err(Error::Import(_))), "{bad}");
        }
    }

    #[test]
    fn a_file_is_imported_once_and_comes_back_out_the_same() {
        let mut replica = replica();
        let file = read_vcards(APPLE.as_bytes()).unwrap();
        let summary = replica.contact_import_summary(&file);
        assert_eq!(summary.headline, "2 contacts in this file.");
        assert_eq!(
            summary.facts,
            [
                "1 card has nothing in it and will be skipped.",
                "1 contact has a photo; photos are not kept yet and will be left out."
            ]
        );
        assert_eq!((summary.fresh, summary.action.as_str()), (2, "Import 2 contacts"));
        assert_eq!(replica.import_contacts(&file, 1).unwrap(), 2);
        let again = replica.contact_import_summary(&file);
        assert_eq!((again.fresh, again.action.as_str()), (0, "Nothing new to import"));
        assert_eq!(again.facts[0], "2 are already here and will be left alone.");
        assert_eq!(replica.import_contacts(&file, 2).unwrap(), 0);

        // One in the bin is not exported; the rest read back as they were.
        let gone = replica.save_contact(None, &named("Gone", ""), 3).unwrap();
        replica.trash_contact(&gone, 4).unwrap();
        let exported = replica.export_contacts_vcf();
        assert!(exported.starts_with(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Lovelace;Countess Ada;King;;\r\nFN:Countess Ada King Lovelace\r\n"
        ));
        assert!(exported.contains("\r\nTEL;TYPE=CELL:+41 79 123 45 67\r\nTEL;TYPE=HOME,FAX:044 555\r\nitem1.TEL:044 777\r\nitem1.X-ABLabel:Boat\r\n"));
        assert!(exported.contains("\r\nADR;TYPE=HOME:;;1 Main St\\nFlat 2;London;;W1;United Kingdom\r\n"));
        assert!(
            exported.contains("\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-02-29\r\n")
                && exported.contains("X-ABShowAs:COMPANY")
        );
        assert!(exported.lines().all(|line| line.len() <= 75) && !exported.contains("Gone"));
        let back = read_vcards(exported.as_bytes()).unwrap();
        assert_eq!(back.contacts, file.contacts);
        assert_eq!(replica.contact_import_summary(&back).fresh, 0);
    }

    #[test]
    fn mysync_cards_keep_identity_and_dates_without_replacing_me() {
        let mut source = replica();
        let id = source.save_contact(None, &named("Ada", "Lovelace"), 12).unwrap();
        source.set_my_contact(&id, true, 34).unwrap();
        let file = read_vcards(source.export_contacts_vcf().as_bytes()).unwrap();
        let mut dest = replica();
        dest.import_contacts(&file, 99).unwrap();
        let card = dest.contact(&id).unwrap();
        assert_eq!((card.created_at, card.updated_at, card.me), (12, 34, true));
        dest.save_contact(Some(&id), &named("Ada", "King"), 100).unwrap();
        assert_eq!(dest.import_contacts(&file, 101).unwrap(), 0);
        assert!(dest.contact_import_summary(&file).facts[0].contains("existing IDs"));
        let mut other = replica();
        let own = other.save_contact(None, &named("Sam", ""), 1).unwrap();
        other.set_my_contact(&own, true, 2).unwrap();
        other.import_contacts(&file, 99).unwrap();
        assert!(other.contact(&own).unwrap().me);
        assert!(!other.contact(&id).unwrap().me);
    }

    #[test]
    fn the_history_says_what_changed() {
        let mut replica = replica();
        let id = replica.save_contact(None, &named("Ada", "Lovelace"), 1).unwrap();
        let old = replica.contact(&id).unwrap();
        let typed = Typed { family: "King".into(), phones: vec![entry("", "1")], ..old.typed() };
        replica.save_contact(Some(&id), &typed, 2).unwrap();
        replica.trash_contact(&id, 3).unwrap();
        let new = replica.contact(&id).unwrap();
        assert_eq!(what_changed(false, Some(&new), Some(Some(&old))), "Changed: name, phone numbers, put in the bin");
        assert_eq!(what_changed(false, Some(&new), Some(Some(&new))), "No visible change");
        assert_eq!(what_changed(false, Some(&new), None), "Created");
        assert_eq!(what_changed(true, None, None), "Deleted");
        replica.revert_contact(&id, &old.typed(), 4).unwrap();
        assert_eq!(replica.contact(&id).unwrap().typed(), old.typed());
    }

    #[test]
    fn contacts_and_the_other_apps_do_not_see_each_other() {
        let mut replica = replica();
        let note = replica.create_note("A note", "x", &[], 1).unwrap();
        let contact = replica.save_contact(None, &named("Ada", ""), 1).unwrap();
        assert_eq!((replica.notes().len(), replica.contacts().len()), (1, 1));
        assert!(replica.logins().is_empty() && replica.note(&contact).is_none() && replica.contact(&note).is_none());
        assert!(replica.trash_contact(&note, 2).is_err() && replica.trash(&contact, 2).is_err());
        assert!(replica.save_contact(Some(&note), &named("B", ""), 2).is_err());
        let refused = crate::SyncOutcome { refused: vec![contact.clone()], ..Default::default() };
        assert!(replica.contact_sync_notice(&refused).contains("of a contact that"));
        assert!(replica.note_sync_notice(&refused).is_empty());
    }
}
