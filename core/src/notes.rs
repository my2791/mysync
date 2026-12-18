//! Notes as every app shows them, and the searches over them.
//!
//! What a note's title, preview and tags are, which notes a search finds and
//! what a saved view means are decided here, so that the browser and the
//! native apps cannot come to disagree about them.

use crate::replica::{Content, ItemView};
use crate::Replica;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

const PREVIEW_CHARS: usize = 120;
const TAG_CHARS: usize = 40;
const QUERY_DEPTH: usize = 8;
/// The field a note in the bin carries: when it was put there.
pub(crate) use crate::merge::TRASHED;

/// Tidies a tag as typed: lower case, no leading #, no commas or spaces.
pub fn clean_tag(text: &str) -> String {
    let mut out = String::new();
    let mut in_gap = false;
    for c in text.trim().trim_start_matches('#').chars() {
        if c == ',' || c.is_whitespace() {
            if !in_gap {
                out.push('-');
            }
            in_gap = true;
        } else {
            in_gap = false;
            out.extend(c.to_lowercase());
        }
    }
    out.chars().take(TAG_CHARS).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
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
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the note it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the note is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

impl Note {
    pub fn read(id: &str, content: &Content, unsent: bool) -> Note {
        let string = |name: &str| content.fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        let text = string("text");
        let own_title = string("title");
        let untitled = own_title.trim().is_empty();
        let mut preview = String::new();
        for word in text.split_whitespace() {
            if !preview.is_empty() {
                preview.push(' ');
            }
            preview.push_str(word);
            if preview.chars().count() >= PREVIEW_CHARS {
                preview = preview.chars().take(PREVIEW_CHARS).collect();
                break;
            }
        }
        let tags = match content.fields.get("tags") {
            Some(Value::Array(tags)) => tags.iter().filter_map(Value::as_str).map(String::from).collect(),
            _ => Vec::new(),
        };
        Note {
            id: id.into(),
            title: if untitled { "Untitled".into() } else { own_title.trim().into() },
            untitled,
            preview,
            text,
            own_title,
            tags,
            created_at: content.created_at,
            updated_at: content.updated_at,
            conflict_of: content.conflict_of.clone(),
            unsent,
            trashed_at: content.fields.get(TRASHED).and_then(Value::as_i64),
        }
    }

    fn of(item: &ItemView) -> Note {
        Note::read(&item.id, &item.content, item.dirty)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    Any,
    Title,
    Content,
    Tag,
    /// How many tags the note carries.
    TagCount,
    /// How many characters the note's title has; none when it is untitled.
    TitleLength,
}

impl Field {
    /// Whether the condition compares a number rather than looking for text.
    fn counts(self) -> bool {
        matches!(self, Field::TagCount | Field::TitleLength)
    }
}

/// How a number of the note compares with the one in the condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cmp {
    Eq,
    Lt,
    Gt,
    Le,
    Ge,
}

impl Cmp {
    pub(crate) fn holds(self, have: usize, wanted: usize) -> bool {
        match self {
            Cmp::Eq => have == wanted,
            Cmp::Lt => have < wanted,
            Cmp::Gt => have > wanted,
            Cmp::Le => have <= wanted,
            Cmp::Ge => have >= wanted,
        }
    }

    pub(crate) fn sign(self) -> &'static str {
        match self {
            Cmp::Eq => "=",
            Cmp::Lt => "<",
            Cmp::Gt => ">",
            Cmp::Le => "≤",
            Cmp::Ge => "≥",
        }
    }
}

/// A search: a tree of conditions on a note's title, text and tags.
///
/// Title and content match when they contain the value, whatever the case; a
/// tag matches when the note carries exactly that tag. The number of tags and
/// the length of the title are compared (`cmp`) with the whole number in the
/// value. A condition without a value (or, where a number is due, without
/// one), and a group without any, is left out rather than matching nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Query {
    Group {
        op: Op,
        not: bool,
        items: Vec<Query>,
    },
    Cond {
        field: Field,
        /// Set on the conditions that compare a number, and only on those.
        #[serde(skip_serializing_if = "Option::is_none")]
        cmp: Option<Cmp>,
        not: bool,
        value: String,
    },
}

/// The whole number a counting condition names, if it names one.
fn number(value: &str) -> Option<usize> {
    value.trim().parse().ok()
}

impl Query {
    /// A stored search, checked; `None` when it is not one. Parts that make
    /// no sense are dropped, and whatever is unknown reads as the default.
    pub fn parse(json: &str) -> Option<Query> {
        let query = Query::tidy(&serde_json::from_str(json).ok()?, 0)?;
        matches!(query, Query::Group { .. }).then_some(query)
    }

    fn tidy(node: &Value, depth: usize) -> Option<Query> {
        if depth > QUERY_DEPTH {
            return None;
        }
        let not = node.get("not").and_then(Value::as_bool).unwrap_or(false);
        match node.get("kind")?.as_str()? {
            "group" => Some(Query::Group {
                op: if node.get("op").and_then(Value::as_str) == Some("or") { Op::Or } else { Op::And },
                not,
                items: node.get("items")?.as_array()?.iter().filter_map(|item| Query::tidy(item, depth + 1)).collect(),
            }),
            "cond" => {
                let field = match node.get("field").and_then(Value::as_str) {
                    Some("title") => Field::Title,
                    Some("content") => Field::Content,
                    Some("tag") => Field::Tag,
                    Some("tagcount") => Field::TagCount,
                    Some("titlelength") => Field::TitleLength,
                    _ => Field::Any,
                };
                let cmp = field.counts().then(|| match node.get("cmp").and_then(Value::as_str) {
                    Some("lt") => Cmp::Lt,
                    Some("gt") => Cmp::Gt,
                    Some("le") => Cmp::Le,
                    Some("ge") => Cmp::Ge,
                    _ => Cmp::Eq,
                });
                Some(Query::Cond { field, cmp, not, value: node.get("value")?.as_str()?.into() })
            }
            _ => None,
        }
    }

    /// Whether the search has no condition with a value yet.
    pub fn is_blank(&self) -> bool {
        match self {
            Query::Group { items, .. } => items.iter().all(Query::is_blank),
            Query::Cond { field, value, .. } if field.counts() => number(value).is_none(),
            Query::Cond { value, .. } => value.trim().is_empty(),
        }
    }

    pub fn matches(&self, note: &Note) -> bool {
        self.evaluate(note) != Some(false)
    }

    /// `None` when this part says nothing.
    fn evaluate(&self, note: &Note) -> Option<bool> {
        let (result, not) = match self {
            Query::Group { op, not, items } => {
                let mut parts = items.iter().filter_map(|item| item.evaluate(note)).peekable();
                parts.peek()?;
                (if *op == Op::Or { parts.any(|part| part) } else { parts.all(|part| part) }, not)
            }
            Query::Cond { field, cmp, not, value } if field.counts() => {
                let wanted = number(value)?;
                let have = match field {
                    Field::TagCount => note.tags.len(),
                    _ if note.untitled => 0,
                    _ => note.title.chars().count(),
                };
                (cmp.unwrap_or(Cmp::Eq).holds(have, wanted), not)
            }
            Query::Cond { field, not, value, .. } => {
                let value = value.trim().to_lowercase();
                if value.is_empty() {
                    return None;
                }
                let found = match field {
                    Field::TagCount | Field::TitleLength => return None,
                    Field::Tag => note.tags.contains(&clean_tag(&value)),
                    Field::Title => note.own_title.to_lowercase().contains(&value),
                    Field::Content => note.text.to_lowercase().contains(&value),
                    Field::Any => format!("{}\n{}\n{}", note.own_title, note.text, note.tags.join("\n"))
                        .to_lowercase()
                        .contains(&value),
                };
                (found, not)
            }
        };
        Some(result != *not)
    }

    /// The search in words: title: “milk” AND NOT (tag: weekly OR content: “oat”).
    pub fn describe(&self) -> String {
        self.words(true)
    }

    fn words(&self, top: bool) -> String {
        if self.is_blank() {
            return String::new();
        }
        let (text, not) = match self {
            Query::Group { op, not, items } => {
                let parts: Vec<String> =
                    items.iter().map(|item| item.words(false)).filter(|part| !part.is_empty()).collect();
                let text = parts.join(if *op == Op::Or { " OR " } else { " AND " });
                (if parts.len() > 1 && (*not || !top) { format!("({text})") } else { text }, not)
            }
            Query::Cond { field, cmp, not, value } => {
                let value = value.trim();
                let sign = cmp.unwrap_or(Cmp::Eq).sign();
                let text = match field {
                    Field::TagCount => format!("tags {sign} {value}"),
                    Field::TitleLength => format!("title length {sign} {value}"),
                    Field::Any => format!("“{value}”"),
                    Field::Title => format!("title: “{value}”"),
                    Field::Content => format!("content: “{value}”"),
                    Field::Tag => format!("tag: {}", clean_tag(value)),
                };
                (text, not)
            }
        };
        if *not {
            format!("NOT {text}")
        } else {
            text
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagCount {
    pub tag: String,
    pub count: usize,
}

/// A saved search. `query` is `None` when what was stored cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct View {
    pub id: String,
    pub name: String,
    pub query: Option<Query>,
    /// The search in words.
    pub description: String,
    /// How many notes it finds.
    pub count: usize,
}

/// The account's settings, the same on every device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Let the device check spelling, correct and capitalise while typing.
    pub typing_assistance: bool,
    /// Let a book be given half a star: three and a half. Without it only
    /// whole stars are given; a half that a book has already stays.
    pub half_stars: bool,
}

impl Replica {
    /// The settings are one encrypted item, synced like a note. Should two
    /// devices each have created one, the older is the one that counts.
    fn settings_item(&self) -> Option<ItemView> {
        self.list()
            .into_iter()
            .filter(|item| item.content.kind == "settings")
            .min_by(|a, b| a.content.created_at.cmp(&b.content.created_at).then_with(|| a.id.cmp(&b.id)))
    }

    /// What is not set, or set to something that cannot be read, is as it
    /// was at the start: typing assistance on, half stars off.
    pub fn settings(&self) -> Settings {
        let fields = self.settings_item().map(|item| item.content.fields).unwrap_or_default();
        let set = |name: &str| fields.get(name).and_then(Value::as_bool);
        Settings {
            typing_assistance: set("typingAssistance").unwrap_or(true),
            half_stars: set("halfStars").unwrap_or(false),
        }
    }

    /// Changes one setting; the others stay as they are.
    pub fn set_setting(&mut self, name: &str, value: Value, now: i64) -> crate::Result<()> {
        match self.settings_item() {
            Some(item) => {
                let mut fields = item.content.fields;
                fields.insert(name.into(), value);
                self.update(&item.id, fields, now)?;
            }
            None => {
                self.create("settings", [(name.to_string(), value)].into_iter().collect(), now)?;
            }
        }
        Ok(())
    }

    /// The item, if it is a note. Whatever else shares the account (logins,
    /// views, settings) is not for these operations to touch.
    fn note_item(&self, id: &str) -> Option<ItemView> {
        self.get(id).filter(|item| item.content.kind == "note")
    }

    fn view_item(&self, id: &str) -> Option<ItemView> {
        self.get(id).filter(|item| item.content.kind == "view")
    }

    /// A new note; gives back its id.
    pub fn create_note(&mut self, title: &str, text: &str, tags: &[String], now: i64) -> crate::Result<String> {
        let mut fields = crate::merge::Fields::new();
        fields.insert("title".into(), title.into());
        fields.insert("text".into(), text.into());
        fields.insert("tags".into(), tags.to_vec().into());
        self.create("note", fields, now)
    }

    /// Links were first written with the target's title, `[[Title]]`. This
    /// turns those that name an existing note into links by id, and says how
    /// many notes it changed. It can go once no such link is left anywhere.
    pub fn convert_title_links(&mut self, now: i64) -> crate::Result<usize> {
        let notes = self.notes();
        let mut by_title = BTreeMap::new();
        // Where two notes share a title, the one changed last is meant.
        for note in notes.iter().rev().filter(|note| !note.untitled) {
            by_title.insert(note.own_title.trim().to_lowercase(), note.id.clone());
        }
        let mut changed = 0;
        for note in &notes {
            let text = links_by_id(&note.text, &by_title);
            if text != note.text && self.edit_note(&note.id, None, Some(text), None, now)? {
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// What to tell the user of the notes app about a sync; empty when nothing.
    pub fn note_sync_notice(&self, outcome: &crate::SyncOutcome) -> String {
        // What belongs to another app is that app's to say.
        let login = |id: &String| {
            self.get(id).is_some_and(|item| {
                let kind = item.content.kind.as_str();
                kind == "login"
                    || crate::tasks::is_theirs(kind)
                    || crate::contacts::is_theirs(kind)
                    || crate::repos::is_theirs(kind)
                    || crate::books::is_theirs(kind)
                    || crate::recipes::is_theirs(kind)
            })
        };
        let refused = outcome.refused.iter().filter(|id| !login(id)).count();
        if outcome.conflicts.iter().any(|c| !login(&c.id) || !login(&c.copy_id)) {
            "A note was changed on two devices at once. Both versions were kept; look for “Conflict copy”.".into()
        } else if refused == 1 {
            "The server offered a deletion or an older version of a note that did not come from your devices. Your version was kept.".into()
        } else if refused > 1 {
            format!("The server offered a deletion or an older version of {refused} notes that did not come from your devices. Your versions were kept.")
        } else if !outcome.unreadable.is_empty() {
            "Some notes on the server could not be read with this account’s key.".into()
        } else {
            rolled_back_notice(outcome)
        }
    }

    /// Changes a note's title, text or tags; what is left out stays as it
    /// is. Says whether anything changed.
    pub fn edit_note(
        &mut self,
        id: &str,
        title: Option<String>,
        text: Option<String>,
        tags: Option<Vec<String>>,
        now: i64,
    ) -> crate::Result<bool> {
        let mut fields = self.note_item(id).ok_or_else(|| crate::Error::NotFound(id.into()))?.content.fields;
        if let Some(title) = title {
            fields.insert("title".into(), title.into());
        }
        if let Some(text) = text {
            fields.insert("text".into(), text.into());
        }
        if let Some(tags) = tags {
            fields.insert("tags".into(), tags.into());
        }
        self.update(id, fields, now)
    }

    /// Takes in what was typed into a note's text: `shown` is the text the
    /// editor held before, `typed` what it holds now. Gives back the text the
    /// note has afterwards, for the editor to show.
    ///
    /// The two are the same unless a sync changed the note in between, on
    /// another thread, before the editor could show it. Then what was typed
    /// is combined with what the sync brought, as two devices' edits are.
    /// Where both changed the same lines, what was typed stays in the note
    /// and the text the sync brought is kept as a copy next to it.
    pub fn type_note(&mut self, id: &str, shown: &str, typed: &str, now: i64) -> crate::Result<String> {
        let item = self.note_item(id).ok_or_else(|| crate::Error::NotFound(id.into()))?;
        let current = item.content.fields.get("text").and_then(|text| text.as_str()).unwrap_or_default();
        let text = if current == shown || current == typed {
            typed.to_string()
        } else if let Some(merged) = crate::merge::merge_text(shown, typed, current) {
            merged
        } else {
            self.keep_aside(id, item.content.clone())?;
            typed.to_string()
        };
        self.edit_note(id, None, Some(text.clone()), None, now)?;
        Ok(text)
    }

    /// Saves a search under a name; `id` names the view to change. What the
    /// view holds besides stays. Gives back the view's id.
    pub fn save_view(&mut self, id: Option<&str>, name: &str, query_json: &str, now: i64) -> crate::Result<String> {
        match id.and_then(|id| self.view_item(id)) {
            Some(view) => {
                let mut fields = view.content.fields;
                fields.insert("name".into(), name.into());
                fields.insert("query".into(), query_json.into());
                self.update(&view.id, fields, now).map(|_| view.id)
            }
            None => {
                let mut fields = crate::merge::Fields::new();
                fields.insert("name".into(), name.into());
                fields.insert("query".into(), query_json.into());
                self.create("view", fields, now)
            }
        }
    }

    /// Deletes a view for good. Only a view: notes go through the bin.
    pub fn delete_view(&mut self, id: &str, now: i64) -> crate::Result<()> {
        self.view_item(id).ok_or_else(|| crate::Error::NotFound(id.into()))?;
        self.delete(id, now)
    }

    fn every_note(&self) -> impl Iterator<Item = Note> {
        self.list().into_iter().filter(|item| item.content.kind == "note").map(|item| Note::of(&item))
    }

    /// Every note that is not in the bin, the most recently changed first.
    /// Searches, views, tags and links are about these only.
    pub fn notes(&self) -> Vec<Note> {
        let mut notes: Vec<Note> = self.every_note().filter(|note| note.trashed_at.is_none()).collect();
        notes.sort_by_key(|note| std::cmp::Reverse(note.updated_at));
        notes
    }

    /// The notes in the bin, the most recently binned first.
    pub fn bin(&self) -> Vec<Note> {
        let mut notes: Vec<Note> = self.every_note().filter(|note| note.trashed_at.is_some()).collect();
        notes.sort_by_key(|note| std::cmp::Reverse(note.trashed_at));
        notes
    }

    /// Deleting a note puts it in the bin, on every device; it stays there
    /// until it is restored or the bin is emptied. A note with nothing in it
    /// is not worth keeping and goes at once.
    pub fn trash(&mut self, id: &str, now: i64) -> crate::Result<()> {
        let item = self.note_item(id).ok_or_else(|| crate::Error::NotFound(id.into()))?;
        let note = Note::of(&item);
        if note.untitled && note.text.trim().is_empty() {
            return self.delete(id, now);
        }
        let mut fields = item.content.fields;
        fields.insert(TRASHED.into(), now.into());
        self.update(id, fields, now).map(|_| ())
    }

    /// Puts several notes in the bin; ids that are no longer there are passed over.
    pub fn trash_all(&mut self, ids: &[String], now: i64) -> crate::Result<usize> {
        let ids: Vec<&String> = ids.iter().filter(|id| self.note_item(id).is_some()).collect();
        for id in &ids {
            self.trash(id, now)?;
        }
        Ok(ids.len())
    }

    /// Takes several notes back out of the bin.
    pub fn restore_all(&mut self, ids: &[String], now: i64) -> crate::Result<usize> {
        let ids: Vec<&String> = ids.iter().filter(|id| self.note_item(id).is_some()).collect();
        for id in &ids {
            self.restore(id, now)?;
        }
        Ok(ids.len())
    }

    /// Adds a tag to several notes, or takes it off them. Returns how many
    /// notes that changed.
    pub fn tag_all(&mut self, ids: &[String], tag: &str, add: bool, now: i64) -> crate::Result<usize> {
        let tag = clean_tag(tag);
        let mut changed = 0;
        for id in ids {
            let Some(item) = self.note_item(id) else { continue };
            let mut tags = Note::of(&item).tags;
            if tag.is_empty() || tags.contains(&tag) == add {
                continue;
            }
            if add {
                tags.push(tag.clone());
            } else {
                tags.retain(|each| *each != tag);
            }
            let mut fields = item.content.fields;
            fields.insert("tags".into(), tags.into());
            self.update(id, fields, now)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// Takes a note back out of the bin.
    pub fn restore(&mut self, id: &str, now: i64) -> crate::Result<()> {
        let mut fields = self.note_item(id).ok_or_else(|| crate::Error::NotFound(id.into()))?.content.fields;
        fields.remove(TRASHED);
        self.update(id, fields, now).map(|_| ())
    }

    /// Deletes what is in the bin for good; the only way a note with
    /// something in it is ever deleted. Returns how many went.
    pub fn empty_bin(&mut self, now: i64) -> crate::Result<usize> {
        let bin = self.bin();
        for note in &bin {
            self.delete(&note.id, now)?;
        }
        Ok(bin.len())
    }

    pub fn note(&self, id: &str) -> Option<Note> {
        self.note_item(id).map(|item| Note::of(&item))
    }

    /// The ids of the notes a search finds, the most recently changed first.
    pub fn matching(&self, query: &Query) -> Vec<String> {
        self.notes().into_iter().filter(|note| query.matches(note)).map(|note| note.id).collect()
    }

    /// Every tag in use, with the number of notes that carry it.
    pub fn tags(&self) -> Vec<TagCount> {
        let mut counts = BTreeMap::new();
        for note in self.notes() {
            for tag in note.tags {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
        counts.into_iter().map(|(tag, count)| TagCount { tag, count }).collect()
    }

    /// The saved searches, by name.
    pub fn views(&self) -> Vec<View> {
        let notes = self.notes();
        let mut views: Vec<View> = self
            .list()
            .iter()
            .filter(|item| item.content.kind == "view")
            .map(|item| {
                let string = |name: &str| item.content.fields.get(name).and_then(Value::as_str).unwrap_or_default();
                let query = Query::parse(string("query"));
                View {
                    id: item.id.clone(),
                    name: string("name").into(),
                    description: query.as_ref().map(Query::describe).unwrap_or_default(),
                    count: query.as_ref().map_or(0, |query| notes.iter().filter(|note| query.matches(note)).count()),
                    query,
                }
            })
            .collect();
        views.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        views
    }

    /// The notes whose text links to this note.
    pub fn linking_to(&self, id: &str) -> Vec<Note> {
        let link = format!("[[{id}]]");
        self.notes().into_iter().filter(|note| note.id != id && note.text.contains(&link)).collect()
    }
}

/// What both apps say when the server went back in time; empty otherwise.
pub(crate) fn rolled_back_notice(outcome: &crate::SyncOutcome) -> String {
    if outcome.server_rolled_back {
        "The server had lost recent changes; this device is sending them again.".into()
    } else {
        String::new()
    }
}

/// `text` with every `[[Title]]` that names a note (`by_title`: lowercase
/// title to id) written as `[[id]]`.
fn links_by_id(text: &str, by_title: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        let inside = &rest[start + 2..];
        let end = inside.find(['[', ']', '\n']).filter(|&end| end > 0 && inside[end..].starts_with("]]"));
        match end {
            Some(end) => {
                out.push_str(&rest[..start]);
                match by_title.get(&inside[..end].trim().to_lowercase()) {
                    Some(id) => out.extend(["[[", id, "]]"]),
                    None => out.push_str(&rest[start..start + end + 4]),
                }
                rest = &inside[end + 2..];
            }
            // Not a link: one bracket on, as `[[[Title]]` holds one further in.
            None => {
                out.push_str(&rest[..start + 1]);
                rest = &rest[start + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use serde_json::json;

    #[test]
    fn typing_as_a_sync_lands_keeps_what_the_sync_brought() {
        use crate::replica::testing::MemoryServer;
        let sync = |replica: &mut Replica, server: &mut MemoryServer| loop {
            let request = replica.begin_sync().unwrap();
            if !replica.finish_sync(&server.sync(&request)).unwrap().more {
                break;
            }
        };
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new([7; 32]), Replica::new([7; 32]));
        let shown = "one\ntwo\nthree\n";
        let id = a.create_note("Plan", shown, &[], 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // The other device changes the last line; the sync that brings it
        // ends just before a key is pressed here, on what the editor still shows.
        b.edit_note(&id, None, Some("one\ntwo\nTHREE\n".into()), None, 2).unwrap();
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        let now = a.type_note(&id, shown, "one!\ntwo\nthree\n", 3).unwrap();
        assert_eq!(now, "one!\ntwo\nTHREE\n");
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        assert_eq!(b.note(&id).unwrap().text, "one!\ntwo\nTHREE\n");
        assert_eq!(b.notes().len(), 1);

        // Ordinary typing, with no sync in between, is taken as it is.
        assert_eq!(a.type_note(&id, &now, "one!\ntwo\nTHREE\nfour\n", 4).unwrap(), "one!\ntwo\nTHREE\nfour\n");
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // Both on the same line: what was typed stays, and what the sync
        // brought is kept as a copy next to it.
        let shown = "one!\ntwo\nTHREE\nfour\n";
        b.edit_note(&id, None, Some("one!\ntwo\nTHREE\nFOUR\n".into()), None, 5).unwrap();
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        let typed = "one!\ntwo\nTHREE\nfour and more\n";
        assert_eq!(a.type_note(&id, shown, typed, 6).unwrap(), typed);
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        assert_eq!(b.note(&id).unwrap().text, typed);
        let copies: Vec<Note> = b.notes().into_iter().filter(|note| note.conflict_of.as_deref() == Some(&id)).collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].text, "one!\ntwo\nTHREE\nFOUR\n");
    }

    /// Issue #141. One device types a word into a note, key by key, while it
    /// syncs: answers come late, get lost before or after the server took
    /// the request, and now and then the app is stopped and opened again.
    /// None of that makes the device's own keystrokes somebody else's.
    #[test]
    fn typing_on_one_device_never_makes_a_conflict_copy() {
        use crate::replica::testing::MemoryServer;
        const KEY: crypto::Key = [7; 32];
        let (before, word, after) = ("one\ntwo ", "abcdefghijklmnopqrstuvwxyz", "\nthree\n");
        // What the app has on disk: it stores after every change and sync.
        fn store(device: &mut Replica, disk: &mut BTreeMap<String, String>) {
            for op in device.drain_persist().unwrap() {
                match op.value {
                    Some(value) => disk.insert(op.key, value),
                    None => disk.remove(&op.key),
                };
            }
        }
        // One device changed nothing but what it typed: a sync has nothing
        // to bring, to combine or to keep aside.
        fn quiet(outcome: &crate::SyncOutcome) -> bool {
            outcome.changed.is_empty()
                && outcome.merged.is_empty()
                && outcome.conflicts.is_empty()
                && outcome.refused.is_empty()
                && !outcome.server_rolled_back
        }

        for seed in 0..200u64 {
            let mut state = seed;
            let mut dice = move |sides: u64| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (state >> 33) % sides
            };
            let (mut server, mut device, mut disk) = (MemoryServer::default(), Replica::new(KEY), BTreeMap::new());
            let mut shown = format!("{before}{after}");
            let id = device.create_note("Plan", &shown, &[], 1).unwrap();
            let request = device.begin_sync().unwrap();
            device.finish_sync(&server.sync(&request)).unwrap();
            store(&mut device, &mut disk);

            // The request under way, and how many more keys until its answer.
            let mut under_way: Option<(crate::protocol::SyncRequest, u64)> = None;
            for (typed, _) in word.char_indices() {
                match under_way.take() {
                    None if dice(2) == 0 => under_way = Some((device.begin_sync().unwrap(), dice(4))),
                    None => {}
                    Some((request, 0)) => match dice(4) {
                        0 | 1 => {
                            let outcome = device.finish_sync(&server.sync(&request)).unwrap();
                            assert!(quiet(&outcome), "seed {seed}: {outcome:?}");
                        }
                        // The server took it; its answer went missing.
                        2 => {
                            server.sync(&request);
                            device.abort_sync();
                        }
                        // It never got there.
                        _ => device.abort_sync(),
                    },
                    Some((request, keys)) => under_way = Some((request, keys - 1)),
                }
                store(&mut device, &mut disk);

                // The app is stopped. A request under way may still arrive.
                if dice(8) == 0 {
                    if let Some((request, _)) = under_way.take().filter(|_| dice(2) == 0) {
                        server.sync(&request);
                    }
                    device =
                        Replica::load(KEY, disk.iter().map(|(key, value)| (key.as_str(), value.as_str()))).unwrap();
                    assert_eq!(device.note(&id).unwrap().text, shown, "seed {seed}");
                }

                // A key: the editor says what it showed and what it holds now.
                let now = format!("{before}{}{after}", &word[..=typed]);
                assert_eq!(device.type_note(&id, &shown, &now, 2 + typed as i64).unwrap(), now, "seed {seed}");
                shown = now;
                store(&mut device, &mut disk);
            }

            // The connection holds again: everything goes through.
            if let Some((request, _)) = under_way.take() {
                if dice(2) == 0 {
                    server.sync(&request);
                }
                device.abort_sync();
            }
            loop {
                let request = device.begin_sync().unwrap();
                let outcome = device.finish_sync(&server.sync(&request)).unwrap();
                assert!(quiet(&outcome), "seed {seed}: {outcome:?}");
                if !outcome.more {
                    break;
                }
            }
            let mut other = Replica::new(KEY);
            let request = other.begin_sync().unwrap();
            other.finish_sync(&server.sync(&request)).unwrap();
            for replica in [&device, &other] {
                let notes = replica.notes();
                assert_eq!(notes.len(), 1, "seed {seed}: one note, no copy");
                assert_eq!((notes[0].text.as_str(), &notes[0].conflict_of), (shown.as_str(), &None), "seed {seed}");
            }
            assert_eq!((device.unsent(), server.items.len()), (0, 1), "seed {seed}");
        }
    }

    #[test]
    fn links_by_title_become_links_by_id() {
        let mut replica = replica();
        let food = replica.create_note("Food list", "", &[], 1).unwrap();
        replica.create_note("food LIST", "an older note of the same name", &[], 0).unwrap();
        let text = "see [[ food list ]], [[[Food list]] and [[Nothing]], [[a\nb]], [[]] and [[open";
        let other = replica.create_note("Other", text, &[], 2).unwrap();
        // The newest note of that name is the one meant.
        replica.edit_note(&food, None, Some("eggs".into()), None, 5).unwrap();
        assert_eq!(replica.convert_title_links(9).unwrap(), 1);
        let expected = format!("see [[{food}]], [[[{food}]] and [[Nothing]], [[a\nb]], [[]] and [[open");
        assert_eq!(replica.note(&other).unwrap().text, expected);
        assert_eq!(replica.convert_title_links(10).unwrap(), 0);
        assert_eq!(replica.linking_to(&food).len(), 1);
    }

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

    fn add(replica: &mut Replica, kind: &str, fields: Value, now: i64) -> String {
        replica.create(kind, fields.as_object().unwrap().clone(), now).unwrap()
    }

    #[test]
    fn settings_start_with_typing_assistance_and_keep_what_they_do_not_know() {
        let mut replica = replica();
        assert!(replica.settings().typing_assistance);
        // A later version of an app may have set something this one has never heard of.
        let id = add(&mut replica, "settings", json!({ "later": "kept" }), 5);
        add(&mut replica, "settings", json!({ "typingAssistance": false }), 9);
        assert!(replica.settings().typing_assistance, "the older item counts");
        replica.set_setting("typingAssistance", json!(false), 10).unwrap();
        assert!(!replica.settings().typing_assistance);
        assert_eq!(replica.get(&id).unwrap().content.fields["later"], json!("kept"));

        // Half stars are off until they are turned on, and one setting leaves the other.
        assert!(!replica.settings().half_stars);
        replica.set_setting("halfStars", json!(true), 11).unwrap();
        assert_eq!(replica.settings(), Settings { typing_assistance: false, half_stars: true });
        replica.set_setting("typingAssistance", json!(true), 12).unwrap();
        assert!(replica.settings().half_stars);
    }

    fn query(json: Value) -> Query {
        Query::parse(&json.to_string()).unwrap()
    }

    #[test]
    fn tags_are_tidied() {
        assert_eq!(clean_tag("  ##Shopping List, weekly "), "shopping-list-weekly");
        assert_eq!(clean_tag("È"), "è");
        assert_eq!(clean_tag(&"x".repeat(60)).len(), 40);
    }

    #[test]
    fn a_note_is_read_from_its_fields() {
        let mut replica = replica();
        let id =
            add(&mut replica, "note", json!({ "title": " ", "text": "one\n\n two\tthree", "tags": ["a", 7, "b"] }), 5);
        let note = replica.note(&id).unwrap();
        assert_eq!((note.title.as_str(), note.untitled), ("Untitled", true));
        assert_eq!(note.preview, "one two three");
        assert_eq!(note.tags, ["a", "b"]);
        assert!(note.unsent);
        let long = add(&mut replica, "note", json!({ "title": " Plan ", "text": "word ".repeat(100) }), 6);
        let note = replica.note(&long).unwrap();
        assert_eq!(note.title, "Plan");
        assert_eq!(note.preview.chars().count(), 120);
        assert_eq!(serde_json::to_value(&note).unwrap()["ownTitle"], " Plan ");
    }

    #[test]
    fn searches_combine_conditions() {
        let mut replica = replica();
        let milk = add(&mut replica, "note", json!({ "title": "Shopping", "text": "Oat MILK", "tags": ["home"] }), 1);
        let diary =
            add(&mut replica, "note", json!({ "title": "Diary", "text": "milk spilled", "tags": ["journal"] }), 2);
        let plan = add(&mut replica, "note", json!({ "title": "Plan", "text": "nothing", "tags": ["home"] }), 3);
        add(&mut replica, "view", json!({ "name": "x", "query": "{}" }), 4);

        let both = query(json!({ "kind": "group", "op": "and", "items": [
            { "kind": "cond", "field": "content", "value": "milk" },
            { "kind": "cond", "field": "tag", "value": "#Home" },
        ] }));
        assert_eq!(replica.matching(&both), std::slice::from_ref(&milk));

        let either = query(json!({ "kind": "group", "op": "or", "items": [
            { "kind": "cond", "field": "title", "value": "diary" },
            { "kind": "cond", "field": "any", "value": "journal" },
            { "kind": "cond", "field": "title", "value": "plan" },
        ] }));
        assert_eq!(replica.matching(&either), [plan.clone(), diary.clone()]);

        let nested = query(json!({ "kind": "group", "op": "and", "items": [
            { "kind": "cond", "field": "tag", "value": "home" },
            { "kind": "group", "op": "or", "not": true, "items": [
                { "kind": "cond", "field": "content", "value": "milk" },
                { "kind": "cond", "field": "content", "value": "" },
            ] },
        ] }));
        assert_eq!(replica.matching(&nested), std::slice::from_ref(&plan));
        assert_eq!(nested.describe(), "tag: home AND NOT content: “milk”");

        // A search that says nothing finds everything.
        let blank = query(json!({ "kind": "group", "items": [{ "kind": "cond", "value": " " }] }));
        assert!(blank.is_blank());
        assert_eq!(replica.matching(&blank).len(), 3);
        assert_eq!(blank.describe(), "");
    }

    #[test]
    fn searches_count_tags_and_title_characters() {
        let mut replica = replica();
        let bare = add(&mut replica, "note", json!({ "title": " ", "text": "x" }), 1);
        let short = add(&mut replica, "note", json!({ "title": " Più ", "text": "x", "tags": ["a"] }), 2);
        let long = add(&mut replica, "note", json!({ "title": "Shopping list", "text": "x", "tags": ["a", "b"] }), 3);
        let one = |field: &str, cmp: &str, value: &str| {
            query(json!({ "kind": "group", "items": [{ "kind": "cond", "field": field, "cmp": cmp, "value": value }] }))
        };

        assert_eq!(replica.matching(&one("tagcount", "eq", "0")), std::slice::from_ref(&bare));
        assert_eq!(replica.matching(&one("tagcount", "ge", " 1 ")), [long.clone(), short.clone()]);
        assert_eq!(replica.matching(&one("tagcount", "gt", "1")), std::slice::from_ref(&long));
        assert_eq!(replica.matching(&one("tagcount", "lt", "2")), [short.clone(), bare.clone()]);
        // Characters, not bytes, and without the spaces around; an untitled note has none.
        assert_eq!(replica.matching(&one("titlelength", "eq", "3")), std::slice::from_ref(&short));
        assert_eq!(replica.matching(&one("titlelength", "le", "3")), [short.clone(), bare.clone()]);
        assert_eq!(replica.matching(&one("titlelength", "nonsense", "0")), std::slice::from_ref(&bare));

        let both = query(json!({ "kind": "group", "op": "and", "items": [
            { "kind": "cond", "field": "tagcount", "cmp": "ge", "value": "1" },
            { "kind": "cond", "field": "titlelength", "cmp": "gt", "not": true, "value": "10" },
        ] }));
        assert_eq!(replica.matching(&both), std::slice::from_ref(&short));
        assert_eq!(both.describe(), "tags ≥ 1 AND NOT title length > 10");
        assert_eq!(
            serde_json::to_value(&both).unwrap()["items"][0],
            json!({ "kind": "cond", "field": "tagcount", "cmp": "ge", "not": false, "value": "1" })
        );

        // Without a whole number the condition says nothing.
        for value in ["", "many", "-1", "1.5"] {
            let blank = one("tagcount", "gt", value);
            assert!(blank.is_blank(), "{value}");
            assert_eq!(replica.matching(&blank).len(), 3);
            assert_eq!(blank.describe(), "");
        }
    }

    #[test]
    fn searches_are_described_in_words() {
        let q = query(json!({ "kind": "group", "op": "and", "items": [
            { "kind": "cond", "field": "title", "value": "milk" },
            { "kind": "group", "op": "or", "not": true, "items": [
                { "kind": "cond", "field": "tag", "value": "Weekly" },
                { "kind": "cond", "field": "any", "not": true, "value": "oat" },
            ] },
        ] }));
        assert_eq!(q.describe(), "title: “milk” AND NOT (tag: weekly OR NOT “oat”)");
    }

    #[test]
    fn stored_searches_are_checked() {
        assert_eq!(Query::parse("nonsense"), None);
        assert_eq!(Query::parse(r#"{"kind":"cond","value":"x"}"#), None);
        let tidy = Query::parse(
            r#"{"kind":"group","op":"xor","items":[{"kind":"cond","field":"author","value":"x"},{"kind":"cond"},7]}"#,
        );
        assert_eq!(
            serde_json::to_value(tidy).unwrap(),
            json!({ "kind": "group", "op": "and", "not": false, "items": [{ "kind": "cond", "field": "any", "not": false, "value": "x" }] })
        );
    }

    #[test]
    fn deleting_goes_through_the_bin() {
        let mut replica = replica();
        let kept = add(&mut replica, "note", json!({ "title": "Kept", "text": "x", "tags": ["t"] }), 1);
        let binned =
            add(&mut replica, "note", json!({ "title": "Binned", "text": format!("[[{kept}]]"), "tags": ["t"] }), 2);
        let blank = add(&mut replica, "note", json!({ "title": " ", "text": "\n" }), 3);
        add(&mut replica, "view", json!({ "name": "v", "query": "{}" }), 4);

        replica.trash(&binned, 10).unwrap();
        replica.trash(&blank, 11).unwrap();
        // The blank one is simply gone; the other is in the bin and nowhere else.
        assert!(replica.note(&blank).is_none());
        assert_eq!(replica.notes().iter().map(|note| note.id.as_str()).collect::<Vec<_>>(), [kept.as_str()]);
        assert_eq!(replica.bin().iter().map(|note| note.id.as_str()).collect::<Vec<_>>(), [binned.as_str()]);
        assert_eq!(replica.note(&binned).unwrap().trashed_at, Some(10));
        assert_eq!(replica.tags(), [TagCount { tag: "t".into(), count: 1 }]);
        assert!(replica.linking_to(&kept).is_empty());

        replica.restore(&binned, 20).unwrap();
        assert!(replica.bin().is_empty());
        assert_eq!(replica.note(&binned).unwrap().trashed_at, None);
        assert_eq!(replica.linking_to(&kept).len(), 1);

        replica.trash(&binned, 30).unwrap();
        assert_eq!(replica.empty_bin(40).unwrap(), 1);
        assert!(replica.note(&binned).is_none());
        // Only notes were ever in it.
        assert_eq!((replica.notes().len(), replica.views().len()), (1, 1));
    }

    #[test]
    fn several_notes_at_once() {
        let mut replica = replica();
        let a = add(&mut replica, "note", json!({ "title": "A", "text": "a", "tags": ["x"] }), 1);
        let b = add(&mut replica, "note", json!({ "title": "B", "text": "b" }), 2);
        let c = add(&mut replica, "note", json!({ "title": "C", "text": "c" }), 3);
        let some = [a.clone(), b.clone(), "gone".to_string()];

        // Only the notes that do not have the tag yet change.
        assert_eq!(replica.tag_all(&some, " #X ", true, 10).unwrap(), 1);
        assert_eq!(replica.tags(), [TagCount { tag: "x".into(), count: 2 }]);
        assert_eq!(replica.note(&a).unwrap().updated_at, 1);
        assert_eq!(replica.tag_all(&some, "x", false, 11).unwrap(), 2);
        assert!(replica.tags().is_empty());
        assert_eq!(replica.tag_all(&some, " ", true, 12).unwrap(), 0);

        assert_eq!(replica.trash_all(&some, 20).unwrap(), 2);
        assert_eq!(replica.notes().iter().map(|note| note.id.clone()).collect::<Vec<_>>(), [c]);
        assert_eq!(replica.restore_all(std::slice::from_ref(&b), 30).unwrap(), 1);
        assert_eq!(replica.bin().iter().map(|note| note.id.clone()).collect::<Vec<_>>(), [a]);
    }

    #[test]
    fn tags_views_and_links() {
        let mut replica = replica();
        let a = add(&mut replica, "note", json!({ "title": "A", "text": "", "tags": ["x", "y"] }), 1);
        let b = add(&mut replica, "note", json!({ "title": "B", "text": format!("see [[{a}]]"), "tags": ["x"] }), 2);
        let stored =
            json!({ "kind": "group", "op": "and", "items": [{ "kind": "cond", "field": "tag", "value": "x" }] })
                .to_string();
        add(&mut replica, "view", json!({ "name": "with x", "query": stored }), 3);
        add(&mut replica, "view", json!({ "name": "Broken", "query": "?" }), 3);

        assert_eq!(replica.tags(), [TagCount { tag: "x".into(), count: 2 }, TagCount { tag: "y".into(), count: 1 }]);
        assert_eq!(replica.linking_to(&a).iter().map(|note| note.id.clone()).collect::<Vec<_>>(), [b]);
        let views = replica.views();
        assert_eq!(views.iter().map(|view| view.name.as_str()).collect::<Vec<_>>(), ["Broken", "with x"]);
        assert_eq!(views[0].query, None);
        assert_eq!((views[1].count, views[1].description.as_str()), (2, "tag: x"));
    }

    #[test]
    fn what_is_not_a_note_is_left_alone() {
        let mut replica = replica();
        let login = add(&mut replica, "login", json!({ "name": "Bank", "password": "p" }), 1);
        let view = add(&mut replica, "view", json!({ "name": "v", "query": "{}", "later": 1 }), 2);
        let note = add(&mut replica, "note", json!({ "title": "N", "text": "x" }), 3);
        let all = [login.clone(), view.clone(), note.clone()];

        assert!(replica.trash(&login, 10).is_err() && replica.restore(&view, 10).is_err());
        assert!(replica.edit_note(&login, Some("x".into()), None, None, 10).is_err());
        assert!(replica.delete_view(&login, 10).is_err() && replica.delete_view(&note, 10).is_err());
        assert!(replica.note(&login).is_none());
        assert_eq!(replica.tag_all(&all, "t", true, 11).unwrap(), 1);
        assert_eq!(replica.trash_all(&all, 12).unwrap(), 1);
        assert_eq!(
            replica.get(&login).unwrap().content.fields,
            json!({ "name": "Bank", "password": "p" }).as_object().unwrap().clone()
        );

        // Saving a view under a note's id makes a new view; a view keeps what it does not know.
        let made = replica.save_view(Some(&note), "w", "{}", 13).unwrap();
        assert_ne!(made, note);
        assert_eq!(replica.save_view(Some(&view), "renamed", "{}", 14).unwrap(), view);
        assert_eq!(replica.get(&view).unwrap().content.fields["later"], json!(1));
        replica.delete_view(&view, 15).unwrap();
        assert_eq!(replica.views().len(), 1);
    }
}
