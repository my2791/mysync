//! Takes in the notes of a Standard Notes backup: the decrypted
//! "Standard Notes Backup and Import File.txt", or the zip that holds it.
//!
//! [`read_backup`] only reads; [`Replica::import_summary`] says what would
//! come over and [`Replica::import_notes`] brings it. A note imported before
//! is left alone, so the same file can be imported twice.

use crate::merge::Fields;
use crate::notes::clean_tag;
use crate::{Error, Replica, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

/// Notes that came over as they were, but are not Markdown, get this tag.
pub const CHECK_TAG: &str = "import-check";
const ARCHIVED_TAG: &str = "archived";
const TITLE_CHARS: usize = 200;
/// The field that says where an imported note came from.
const SOURCE: &str = "source";
/// The largest file that is looked at: a zip holds every note a second
/// time, as a file of its own, next to the backup file.
pub const FILE_BYTES: usize = 256 << 20;
/// The largest backup file read, as it is or unpacked from the zip. Reading
/// it takes a few times its size in memory, and a browser gives a page 2 to
/// 4 GiB at most; years of notes are a few megabytes.
const TEXT_BYTES: usize = 128 << 20;

fn not_a_backup() -> Error {
    Error::Import("this is not a Standard Notes backup file".into())
}

fn bad_zip() -> Error {
    Error::Import("this zip file cannot be read".into())
}

fn too_large(what: &str, limit: usize) -> Error {
    Error::Import(format!("{what} is too large to be read here (over {} MB)", limit >> 20))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Notes that can come over.
    pub notes: usize,
    /// Notes in Standard Notes' trash, which stay behind.
    pub trashed: usize,
    /// Notes of the block editor, turned into Markdown.
    pub converted: usize,
    /// Notes in a format that is not Markdown, brought as they are.
    pub to_check: usize,
    /// Attached files, which mysync does not have.
    pub files: usize,
    pub tags: usize,
}

/// What a backup holds, read but not yet imported.
#[derive(Debug)]
pub struct Backup {
    notes: Vec<Incoming>,
    pub counts: Counts,
}

#[derive(Debug)]
struct Incoming {
    source: String,
    title: String,
    tags: Vec<String>,
    created_at: i64,
    updated_at: i64,
    body: Body,
    /// The sources of notes linked in Standard Notes without the link being part of the text.
    linked: Vec<String>,
}

#[derive(Debug)]
enum Body {
    Text(String),
    /// The block editor's document.
    Blocks(Value),
}

/// What an import would do, in words fit to show before it is confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub headline: String,
    pub facts: Vec<String>,
    /// How many notes are not here yet.
    pub fresh: usize,
    /// What the button that imports says.
    pub action: String,
}

fn source_of(uuid: &str) -> String {
    format!("standardnotes:{uuid}")
}

/// The rows of a CSV file; a cell in quotes may hold commas, quotes and line ends.
pub(crate) fn csv_rows(text: &str) -> Result<Vec<Vec<String>>> {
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
    if quoted {
        return Err(Error::Import("The CSV file ends inside a quoted field.".into()));
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    Ok(rows)
}

/// "1 note", "3 notes".
pub(crate) fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Reads the file the user chose. `now` dates a note that has no date of its own.
pub fn read_backup(file: &[u8], now: i64) -> Result<Backup> {
    if file.len() > FILE_BYTES {
        return Err(too_large("this file", FILE_BYTES));
    }
    read_standard_notes(&backup_text(file, TEXT_BYTES)?, now)
}

// ------------------------------------------------------------ the backup file

/// Whether JavaScript, which wrote the file, would take the value for a yes.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(yes)) => *yes,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn shown(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(yes)) => yes.to_string(),
        _ => String::new(),
    }
}

fn string<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value.get(name).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// The uuids an item refers to, of one type.
fn references<'a>(content: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a str> {
    list(content, "references")
        .iter()
        .filter(move |each| string(each, "content_type") == kind)
        .map(|each| string(each, "uuid"))
}

fn read_standard_notes(text: &str, now: i64) -> Result<Backup> {
    let backup: Value = serde_json::from_str(text).map_err(|_| not_a_backup())?;
    let items = backup.get("items").and_then(Value::as_array).ok_or_else(not_a_backup)?;
    if items.iter().any(|item| item.get("content").is_some_and(Value::is_string)) {
        return Err(Error::Import(
            "this backup is encrypted. In Standard Notes, export a decrypted backup instead".into(),
        ));
    }
    let live: Vec<(&Value, &Value)> = items
        .iter()
        .filter(|item| !truthy(item.get("deleted")))
        .filter_map(|item| Some((item, item.get("content").filter(|content| content.is_object())?)))
        .collect();
    let of_type = |kind: &'static str| live.iter().filter(move |pair| string(pair.0, "content_type") == kind);

    // A tag names the notes it holds, and the tag it is nested in.
    let tags: HashMap<&str, &Value> = of_type("Tag").map(|(item, content)| (string(item, "uuid"), *content)).collect();
    fn names_of<'a>(uuid: &'a str, tags: &HashMap<&'a str, &'a Value>, seen: &mut BTreeSet<&'a str>) -> Vec<String> {
        let Some(content) = tags.get(uuid).filter(|_| seen.insert(uuid)) else { return Vec::new() };
        let mut names = vec![clean_tag(&shown(content.get("title")))];
        for parent in references(content, "Tag") {
            names.extend(names_of(parent, tags, seen));
        }
        names.retain(|name| !name.is_empty());
        names
    }
    let mut tags_of_note: HashMap<&str, BTreeSet<String>> = HashMap::new();
    for (uuid, content) in &tags {
        let names = names_of(uuid, &tags, &mut BTreeSet::new());
        for note in references(content, "Note") {
            tags_of_note.entry(note).or_default().extend(names.iter().cloned());
        }
    }

    let mut counts = Counts { files: of_type("SN|File").count(), ..Counts::default() };
    let known: BTreeSet<&str> = of_type("Note")
        .filter(|(_, content)| !truthy(content.get("trashed")))
        .map(|(item, _)| string(item, "uuid"))
        .collect();
    let mut notes: Vec<Incoming> = Vec::new();
    let mut read = BTreeSet::new();
    let mut used_tags = BTreeSet::new();
    for (item, content) in of_type("Note") {
        let uuid = string(item, "uuid");
        if truthy(content.get("trashed")) {
            counts.trashed += 1;
            continue;
        }
        // A backup should not hold a note twice; if it does, the first counts.
        if !read.insert(uuid) {
            continue;
        }
        let app_data = content.get("appData").and_then(|data| data.get("org.standardnotes.sn"));
        let mut note_tags = tags_of_note.get(uuid).cloned().unwrap_or_default();
        if truthy(app_data.and_then(|data| data.get("archived"))) || truthy(content.get("archived")) {
            note_tags.insert(ARCHIVED_TAG.into());
        }
        let raw = string(content, "text");
        let body = match note_kind(content, raw) {
            Kind::Text => Body::Text(raw.into()),
            Kind::Other => {
                note_tags.insert(CHECK_TAG.into());
                Body::Text(raw.into())
            }
            Kind::Super => match serde_json::from_str::<Value>(raw) {
                Ok(Value::Object(mut document)) => {
                    counts.converted += 1;
                    Body::Blocks(document.remove("root").unwrap_or_default())
                }
                _ => {
                    note_tags.insert(CHECK_TAG.into());
                    Body::Text(raw.into())
                }
            },
        };
        if note_tags.contains(CHECK_TAG) {
            counts.to_check += 1;
        }
        let created_at = date(item.get("created_at")).unwrap_or(now);
        let updated_at = date(app_data.and_then(|data| data.get("client_updated_at")))
            .or_else(|| date(item.get("updated_at")))
            .unwrap_or(created_at);
        used_tags.extend(note_tags.iter().cloned());
        notes.push(Incoming {
            source: source_of(uuid),
            title: shown(content.get("title")).chars().take(TITLE_CHARS).collect(),
            tags: note_tags.into_iter().collect(),
            created_at,
            updated_at,
            body,
            linked: references(content, "Note")
                .filter(|other| *other != uuid && known.contains(other))
                .map(source_of)
                .collect(),
        });
    }
    counts.notes = notes.len();
    counts.tags = used_tags.len();
    Ok(Backup { notes, counts })
}

enum Kind {
    /// Markdown, plain text, code.
    Text,
    /// The block editor's own format.
    Super,
    Other,
}

fn note_kind(content: &Value, raw: &str) -> Kind {
    match string(content, "noteType") {
        "super" => return Kind::Super,
        "rich-text" | "spreadsheet" | "task" | "authentication" => return Kind::Other,
        "" => {}
        _ => return Kind::Text,
    }
    // Older notes do not say; tell by the look of the text.
    let start = raw.trim_start();
    if start.starts_with(r#"{"root":{"#) {
        return Kind::Super;
    }
    let html = start.strip_prefix('<').is_some_and(|rest| {
        let name: String = rest.chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
        let after = rest[name.len()..].chars().next();
        let is_tag = matches!(
            name.as_str(),
            "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "table" | "span" | "br"
        );
        is_tag && after.is_some_and(|c| c.is_whitespace() || c == '>' || c == '/')
    });
    if html {
        Kind::Other
    } else {
        Kind::Text
    }
}

/// Milliseconds since 1970 of a date as Standard Notes writes it
/// ("2021-03-04T05:06:07.000Z"); `None` for anything else, and for 1970 itself.
fn date(value: Option<&Value>) -> Option<i64> {
    let text = value?.as_str()?;
    let number = |from: usize, to: usize| {
        text.get(from..to).filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))?.parse::<i64>().ok()
    };
    let mark = |at: usize, marks: &str| text.get(at..at + 1).is_some_and(|c| marks.contains(c));
    if !(mark(4, "-") && mark(7, "-") && mark(10, "T ") && mark(13, ":") && mark(16, ":")) {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 24 || minute > 59 || second > 60 {
        return None;
    }
    let mut rest = text.get(19..)?;
    let mut milliseconds = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        milliseconds = format!("{:0<3}", &fraction[..digits.min(3)]).parse().ok()?;
        rest = &fraction[digits..];
    }
    let zone_minutes = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            if !rest.starts_with(['+', '-']) {
                return None;
            }
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            let digits: String = rest.get(1..)?.chars().filter(|c| *c != ':').collect();
            let hours: i64 = digits.get(..2)?.parse().ok()?;
            let minutes: i64 =
                digits.get(2..).filter(|rest| !rest.is_empty()).map_or(Some(0), |rest| rest.parse().ok())?;
            sign * (hours * 60 + minutes)
        }
    };
    // Days from a date, counting from 1 March in 400-year eras (Howard
    // Hinnant's "days_from_civil"); the reverse of what the export does.
    let year = year - i64::from(month <= 2);
    let (era, year_of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468;
    let at = ((days * 24 + hour) * 60 + minute - zone_minutes) * 60_000 + second * 1000 + milliseconds;
    Some(at).filter(|at| *at != 0)
}

// ------------------------------------------------------ the block editor's notes

// Text formats of the block editor, as bits.
const BOLD: i64 = 1;
const ITALIC: i64 = 2;
const STRIKE: i64 = 4;
const CODE: i64 = 16;

const BLOCKS: [&str; 10] = [
    "paragraph",
    "heading",
    "quote",
    "list",
    "code",
    "horizontalrule",
    "table",
    "collapsible-container",
    "collapsible-title",
    "collapsible-content",
];

/// How a link to another note is written, given what the document calls the note.
type LinkTo<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The block editor's document as Markdown.
pub fn super_to_markdown(root: &Value, link_to: LinkTo) -> String {
    let text = blocks(list(root, "children"), link_to);
    if text.is_empty() {
        text
    } else {
        text + "\n"
    }
}

fn inline(nodes: &[Value], link_to: LinkTo) -> String {
    nodes.iter().map(|node| span(node, link_to)).collect()
}

fn span(node: &Value, link_to: LinkTo) -> String {
    match string(node, "type") {
        "text" => {
            let text = shown(node.get("text"));
            let core = text.trim();
            if core.is_empty() {
                return text;
            }
            let format = node.get("format").and_then(Value::as_i64).unwrap_or(0);
            let mut marked = core.to_string();
            for (bit, mark) in [(CODE, "`"), (BOLD, "**"), (ITALIC, "*"), (STRIKE, "~~")] {
                if format & bit != 0 {
                    marked = format!("{mark}{marked}{mark}");
                }
            }
            // The marks hug the words; the spaces around them stay outside.
            let lead = &text[..text.len() - text.trim_start().len()];
            let trail = &text[text.trim_end().len()..];
            format!("{lead}{marked}{trail}")
        }
        "linebreak" => "\n".into(),
        "tab" => "\t".into(),
        "link" | "autolink" => {
            let label = inline(list(node, "children"), link_to);
            let url = string(node, "url");
            if url.is_empty() || label == url {
                if label.is_empty() {
                    url.into()
                } else {
                    label
                }
            } else {
                format!("[{label}]({url})")
            }
        }
        "snbubble" => link_to(string(node, "itemUuid")).map(|id| format!("[[{id}]]")).unwrap_or_default(),
        _ => match node.get("children").and_then(Value::as_array) {
            Some(children) => inline(children, link_to),
            None => shown(node.get("text")),
        },
    }
}

fn bullets(node: &Value, depth: usize, link_to: LinkTo) -> String {
    let mut lines = Vec::new();
    let mut number = node.get("start").and_then(Value::as_i64).filter(|start| *start != 0).unwrap_or(1);
    for item in list(node, "children") {
        let (nested, own): (Vec<&Value>, Vec<&Value>) =
            list(item, "children").iter().partition(|child| string(child, "type") == "list");
        if !own.is_empty() || nested.is_empty() {
            let marker = match string(node, "listType") {
                "number" => {
                    number += 1;
                    format!("{}. ", number - 1)
                }
                "check" => format!("- [{}] ", if truthy(item.get("checked")) { 'x' } else { ' ' }),
                _ => "- ".into(),
            };
            let text: String = own.iter().map(|child| span(child, link_to)).collect();
            lines.push(format!("{}{marker}{}", "  ".repeat(depth), text.replace('\n', " ")));
        }
        for child in nested {
            lines.push(bullets(child, depth + 1, link_to));
        }
    }
    lines.join("\n")
}

fn block(node: &Value, link_to: LinkTo) -> String {
    let children = list(node, "children");
    match string(node, "type") {
        "heading" => {
            let level = string(node, "tag")
                .get(1..)
                .and_then(|digits| digits.parse().ok())
                .filter(|level| (1..=6).contains(level))
                .unwrap_or(1);
            format!("{} {}", "#".repeat(level), inline(children, link_to).replace('\n', " "))
        }
        "quote" => inline(children, link_to).split('\n').map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n"),
        "list" => bullets(node, 0, link_to),
        "code" => {
            let code: String = children
                .iter()
                .map(|child| if string(child, "type") == "linebreak" { "\n".into() } else { shown(child.get("text")) })
                .collect();
            format!("```{}\n{code}\n```", string(node, "language"))
        }
        "horizontalrule" => "---".into(),
        "table" => {
            let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
            let mut rows = children
                .iter()
                .map(|row| list(row, "children").iter().map(|cell| cell_text(cell, link_to)).collect::<Vec<_>>());
            let Some(head) = rows.next() else { return String::new() };
            let rule = line(head.iter().map(|_| "---".into()).collect());
            [line(head), rule].into_iter().chain(rows.map(line)).collect::<Vec<_>>().join("\n")
        }
        "paragraph" => inline(children, link_to),
        // Containers such as collapsible sections: what is in them, one after the other.
        _ if children.iter().any(|child| BLOCKS.contains(&string(child, "type"))) => blocks(children, link_to),
        _ => span(node, link_to),
    }
}

/// What a table cell holds, on one line.
fn cell_text(cell: &Value, link_to: LinkTo) -> String {
    let text = blocks(list(cell, "children"), link_to);
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len() - 1;
    let lines: Vec<&str> = lines
        .iter()
        .enumerate()
        .map(|(n, line)| {
            let line = if n > 0 { line.trim_start() } else { line };
            if n < last {
                line.trim_end()
            } else {
                line
            }
        })
        .collect();
    lines.join(" ").replace('|', "\\|")
}

fn blocks(nodes: &[Value], link_to: LinkTo) -> String {
    nodes.iter().map(|node| block(node, link_to)).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n\n")
}

impl Incoming {
    /// The note's text. `ids` gives the id here of each note of the backup, by its source.
    fn text(&self, ids: &HashMap<String, String>) -> String {
        let body = match &self.body {
            Body::Text(text) => text.clone(),
            Body::Blocks(root) => super_to_markdown(root, &|uuid| ids.get(&source_of(uuid)).cloned()),
        };
        let mut text = body.replace("\r\n", "\n").replace('\r', "\n");
        let missing: Vec<String> = self
            .linked
            .iter()
            .filter_map(|source| ids.get(source))
            .map(|id| format!("[[{id}]]"))
            .filter(|link| !text.contains(link))
            .collect();
        if !missing.is_empty() {
            text = format!("{}\n\n{}\n", text.trim_end(), missing.join(" "));
        }
        text
    }
}

// --------------------------------------------------------------------- the zip

/// The backup file's text: the file itself, or the one inside the zip
/// Standard Notes makes. Never more than `limit` bytes of it: a zip of a few
/// kilobytes can claim to unpack to gigabytes.
fn backup_text(file: &[u8], limit: usize) -> Result<String> {
    let too_large = || too_large("the backup file", limit);
    // A file that starts with a byte order mark is still the backup.
    let decode = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_string();
    if !file.starts_with(b"PK") {
        return if file.len() > limit { Err(too_large()) } else { Ok(decode(file)) };
    }
    let entries = zip_entries(file).ok_or_else(bad_zip)?;
    let named = |fits: &dyn Fn(&str) -> bool| entries.iter().find(|entry| fits(&entry.name.to_lowercase()));
    let entry = named(&|name| name.contains("standard notes backup and import file") && name.ends_with(".txt"))
        .or_else(|| named(&|name| (name.ends_with(".txt") || name.ends_with(".json")) && !name.contains('/')))
        .ok_or_else(|| Error::Import("there is no Standard Notes backup file in this zip".into()))?;
    // What the zip says the file unpacks to settles it early where it is
    // said (a zip64 entry says it elsewhere); what comes out is what counts.
    if entry.unpacked != u32::MAX as usize && entry.unpacked > limit {
        return Err(too_large());
    }
    let start = (|| {
        let lengths = usize::from(u16_at(file, entry.local.checked_add(26)?)?)
            + usize::from(u16_at(file, entry.local.checked_add(28)?)?);
        entry.local.checked_add(30 + lengths)
    })();
    let packed = start.and_then(|start| file.get(start..start.checked_add(entry.size)?)).ok_or_else(bad_zip)?;
    match entry.method {
        0 if packed.len() > limit => Err(too_large()),
        0 => Ok(decode(packed)),
        8 => {
            use miniz_oxide::inflate::{decompress_to_vec_with_limit, TINFLStatus};
            let bytes = decompress_to_vec_with_limit(packed, limit).map_err(|error| match error.status {
                TINFLStatus::HasMoreOutput => too_large(),
                _ => bad_zip(),
            })?;
            // Text that is valid, as a backup's is, stays where it was
            // unpacked instead of being copied once more at full size.
            let mut text =
                String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
            let marks = text.len() - text.trim_start_matches('\u{feff}').len();
            text.drain(..marks);
            Ok(text)
        }
        _ => Err(bad_zip()),
    }
}

struct ZipEntry {
    name: String,
    /// 0 for stored as it is, 8 for deflated.
    method: u16,
    /// How many bytes it takes in the zip.
    size: usize,
    /// How many bytes the zip says it unpacks to.
    unpacked: usize,
    /// Where its own header starts.
    local: usize,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The files in a zip, read from its directory at the end.
fn zip_entries(bytes: &[u8]) -> Option<Vec<ZipEntry>> {
    let end = (0..=bytes.len().checked_sub(22)?).rev().find(|at| u32_at(bytes, *at) == Some(0x0605_4b50))?;
    let mut at = u32_at(bytes, end + 16)? as usize;
    let mut entries = Vec::new();
    for _ in 0..u16_at(bytes, end + 10)? {
        if at > bytes.len() || u32_at(bytes, at) != Some(0x0201_4b50) {
            break;
        }
        let name_length = usize::from(u16_at(bytes, at + 28)?);
        entries.push(ZipEntry {
            name: String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name_length)?).into_owned(),
            method: u16_at(bytes, at + 10)?,
            size: u32_at(bytes, at + 20)? as usize,
            unpacked: u32_at(bytes, at + 24)? as usize,
            local: u32_at(bytes, at + 42)? as usize,
        });
        at += 46 + name_length + usize::from(u16_at(bytes, at + 30)?) + usize::from(u16_at(bytes, at + 32)?);
    }
    Some(entries)
}

// ----------------------------------------------------------------- the replica

impl Replica {
    /// The id of every note imported before, the ones in the bin included, by its source.
    fn imported(&self) -> HashMap<String, String> {
        let source = |fields: &Fields| {
            fields.get(SOURCE).and_then(Value::as_str).filter(|source| !source.is_empty()).map(String::from)
        };
        self.list()
            .into_iter()
            .filter(|item| item.content.kind == "note")
            .filter_map(|item| Some((source(&item.content.fields)?, item.id)))
            .collect()
    }

    /// What importing the backup would do, in words.
    pub fn import_summary(&self, backup: &Backup) -> Summary {
        let here = self.imported();
        let counts = backup.counts;
        let fresh = backup.notes.iter().filter(|note| !here.contains_key(&note.source)).count();
        let notes = |n| count(n, "note", "notes");
        let facts = [
            (counts.notes - fresh, format!("{} already here from an earlier import and will be left alone.", count(counts.notes - fresh, "is", "are"))),
            (counts.converted, format!("{} from the block editor will be turned into Markdown.", notes(counts.converted))),
            (
                counts.to_check,
                format!(
                    "{} in a format that is not Markdown (rich text, spreadsheet, tasks…). They come over as they are, tagged #{CHECK_TAG}.",
                    count(counts.to_check, "note is", "notes are"),
                ),
            ),
            (counts.trashed, format!("{} in the trash will be skipped.", notes(counts.trashed))),
            (counts.files, format!("{} cannot be imported; mysync has no attachments.", count(counts.files, "file", "files"))),
        ];
        Summary {
            headline: format!("{} with {} in this backup.", notes(counts.notes), count(counts.tags, "tag", "tags")),
            facts: facts.into_iter().filter(|(n, _)| *n > 0).map(|(_, fact)| fact).collect(),
            fresh,
            action: if fresh > 0 { format!("Import {}", notes(fresh)) } else { "Nothing new to import".into() },
        }
    }

    /// Brings in the notes of the backup that are not here yet, with their
    /// titles, tags, dates and the links between them. Says how many.
    pub fn import_notes(&mut self, backup: &Backup) -> Result<usize> {
        let mut ids = self.imported();
        let fresh: Vec<&Incoming> = backup.notes.iter().filter(|note| !ids.contains_key(&note.source)).collect();
        // First an empty note each, so that every link has an id to point to.
        for note in &fresh {
            ids.insert(note.source.clone(), self.create("note", Fields::new(), note.created_at)?);
        }
        for note in &fresh {
            let fields =
                json!({ "title": note.title, "text": note.text(&ids), "tags": note.tags, SOURCE: note.source });
            self.update(
                &ids[&note.source],
                fields.as_object().cloned().unwrap_or_default(),
                note.updated_at.max(note.created_at),
            )?;
        }
        Ok(fresh.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use std::collections::BTreeMap;

    /// The tags of every note of a backup, by title.
    fn tags_by_title(backup: &Backup) -> BTreeMap<&str, Vec<&str>> {
        backup.notes.iter().map(|note| (note.title.as_str(), note.tags.iter().map(String::as_str).collect())).collect()
    }

    const NOW: i64 = 1_800_000_000_000;

    fn text(text: &str, format: i64) -> Value {
        json!({ "type": "text", "text": text, "format": format })
    }

    fn cell(content: &str) -> Value {
        json!({ "type": "tablecell", "children": [{ "type": "paragraph", "children": [text(content, 0)] }] })
    }

    fn backup() -> Value {
        let document = json!({ "root": { "children": [
            { "type": "heading", "tag": "h2", "children": [text("Plan", 0)] },
            { "type": "paragraph", "children": [
                text("Some ", 0), text("bold", 1), text(" and ", 0), text("code", 16), text(", see ", 0),
                { "type": "link", "url": "https://example.org", "children": [text("here", 0)] },
                text(" and ", 0), { "type": "snbubble", "itemUuid": "n-plain" }, { "type": "snbubble", "itemUuid": "n-trash" },
            ] },
            { "type": "list", "listType": "check", "children": [
                { "type": "listitem", "checked": true, "children": [text("done", 0)] },
                { "type": "listitem", "checked": false, "children": [text("open", 0)] },
                { "type": "listitem", "children": [{ "type": "list", "listType": "number", "children": [{ "type": "listitem", "children": [text("inner", 0)] }] }] },
            ] },
            { "type": "quote", "children": [text("said", 0)] },
            { "type": "code", "language": "js", "children": [
                { "type": "code-highlight", "text": "let a" }, { "type": "linebreak" }, { "type": "code-highlight", "text": "a = 1" },
            ] },
            { "type": "horizontalrule" },
            { "type": "table", "children": [
                { "type": "tablerow", "children": [cell("A"), cell("B")] },
                { "type": "tablerow", "children": [cell("1"), cell("2 | 3")] },
            ] },
        ] } });
        let dates = |more: Value| {
            let mut item = json!({ "content_type": "Note", "created_at": "2023-01-01T00:00:00.000Z", "updated_at": "2023-01-02T00:00:00.000Z" });
            item.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            item
        };
        json!({ "version": "004", "items": [
            { "uuid": "n-plain", "content_type": "Note", "created_at": "2021-03-04T05:06:07.000Z", "updated_at": "2024-01-01T00:00:00.000Z",
              "content": { "title": "Plain", "text": "one\r\ntwo", "references": [], "appData": { "org.standardnotes.sn": { "client_updated_at": "2022-02-02T02:02:02.000Z" } } } },
            dates(json!({ "uuid": "n-super", "content": { "title": "Super", "noteType": "super", "text": document.to_string(),
              "references": [{ "uuid": "n-plain", "content_type": "Note" }, { "uuid": "n-html", "content_type": "Note" }] } })),
            dates(json!({ "uuid": "n-html", "content": { "title": "Html", "text": "<p>hello</p>", "references": [], "appData": { "org.standardnotes.sn": { "archived": true } } } })),
            dates(json!({ "uuid": "n-trash", "content": { "title": "Gone", "text": "x", "trashed": true, "references": [] } })),
            { "uuid": "n-deleted", "content_type": "Note", "deleted": true },
            { "uuid": "t-work", "content_type": "Tag", "content": { "title": "Work", "references": [{ "uuid": "t-proj", "content_type": "Tag" }] } },
            { "uuid": "t-proj", "content_type": "Tag", "content": { "title": "Big Project", "references": [
                { "uuid": "t-work", "content_type": "Tag" }, { "uuid": "n-plain", "content_type": "Note" }, { "uuid": "n-trash", "content_type": "Note" },
            ] } },
            { "uuid": "f-1", "content_type": "SN|File", "content": { "name": "a.pdf" } },
            { "uuid": "v-1", "content_type": "SN|SmartView", "content": { "title": "x" } },
        ] })
    }

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

    #[test]
    fn brings_notes_tags_dates_and_links_and_not_twice() {
        let backup = read_backup(backup().to_string().as_bytes(), NOW).unwrap();
        assert_eq!(backup.counts, Counts { notes: 3, trashed: 1, converted: 1, to_check: 1, files: 1, tags: 4 });
        let tags = tags_by_title(&backup);
        assert_eq!(tags["Plain"], ["big-project", "work"]);
        assert_eq!(tags["Html"], ["archived", CHECK_TAG]);

        let mut replica = replica();
        let summary = replica.import_summary(&backup);
        assert_eq!(summary.headline, "3 notes with 4 tags in this backup.");
        assert_eq!(
            summary.facts,
            [
                "1 note from the block editor will be turned into Markdown.",
                "1 note is in a format that is not Markdown (rich text, spreadsheet, tasks…). They come over as they are, tagged #import-check.",
                "1 note in the trash will be skipped.",
                "1 file cannot be imported; mysync has no attachments.",
            ]
        );
        assert_eq!((summary.fresh, summary.action.as_str()), (3, "Import 3 notes"));

        assert_eq!(replica.import_notes(&backup).unwrap(), 3);
        let notes = replica.notes();
        let note = |title: &str| notes.iter().find(|note| note.own_title == title).unwrap();
        let (plain, html) = (note("Plain"), note("Html"));
        assert_eq!(plain.text, "one\ntwo");
        assert_eq!(plain.tags, ["big-project", "work"]);
        assert_eq!((plain.created_at, plain.updated_at), (1_614_834_367_000, 1_643_767_322_000));
        assert_eq!(html.text, "<p>hello</p>");
        let expected = [
            "## Plan".to_string(),
            format!("Some **bold** and `code`, see [here](https://example.org) and [[{}]]", plain.id),
            "- [x] done\n- [ ] open\n  1. inner".into(),
            "> said".into(),
            "```js\nlet a\na = 1\n```".into(),
            "---".into(),
            "| A | B |\n| --- | --- |\n| 1 | 2 \\| 3 |".into(),
            format!("[[{}]]", html.id),
        ];
        assert_eq!(note("Super").text, expected.join("\n\n") + "\n");

        // The same file again, with one of its notes now in the bin here: nothing new.
        replica.trash(&html.id, NOW).unwrap();
        let summary = replica.import_summary(&backup);
        assert_eq!(summary.facts[0], "3 are already here from an earlier import and will be left alone.");
        assert_eq!((summary.fresh, summary.action.as_str()), (0, "Nothing new to import"));
        assert_eq!(replica.import_notes(&backup).unwrap(), 0);
        assert_eq!(replica.notes().len() + replica.bin().len(), 3);
    }

    #[test]
    fn refuses_what_is_not_a_decrypted_backup() {
        let refusal = |file: &str| read_backup(file.as_bytes(), NOW).unwrap_err().to_string();
        assert!(refusal("hello").contains("not a Standard Notes backup"));
        assert!(refusal(r#"{"a":1}"#).contains("not a Standard Notes backup"));
        assert!(refusal(r#"{"items":[{"uuid":"a","content_type":"Note","content":"004:abc"}]}"#).contains("encrypted"));
        assert!(refusal("PK\u{3}\u{4}not really a zip").contains("zip file cannot be read"));
    }

    #[test]
    fn an_empty_document_becomes_an_empty_note() {
        let root = json!({ "children": [{ "type": "paragraph", "children": [] }] });
        assert_eq!(super_to_markdown(&root, &|_| None), "");
    }

    #[test]
    fn reads_the_dates_standard_notes_writes() {
        let at = |text: &str| date(Some(&json!(text)));
        assert_eq!(at("2021-03-04T05:06:07.000Z"), Some(1_614_834_367_000));
        assert_eq!(at("2021-03-04T05:06:07Z"), Some(1_614_834_367_000));
        assert_eq!(at("2021-03-04T07:06:07.5+02:00"), Some(1_614_834_367_500));
        assert_eq!(at("2024-02-29T00:00:00.000Z"), Some(1_709_164_800_000));
        assert_eq!(at("1969-12-31T23:59:59.999Z"), Some(-1));
        for wrong in [
            "",
            "yesterday",
            "2021-03-04",
            "2021-13-04T05:06:07Z",
            "2021-03-04T05:06:07 CET",
            "1970-01-01T00:00:00.000Z",
        ] {
            assert_eq!(at(wrong), None, "{wrong}");
        }
    }

    /// A zip of one file. `unpacked` is what it says the file unpacks to.
    fn zip(name: &str, method: u16, packed: &[u8], unpacked: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let header = |sign: u32, before: usize, after: usize| {
            let mut header = sign.to_le_bytes().to_vec();
            header.extend(vec![0; before]);
            header.extend(method.to_le_bytes());
            header.extend([0; 8]);
            header.extend((packed.len() as u32).to_le_bytes());
            header.extend(unpacked.to_le_bytes());
            header.extend((name.len() as u16).to_le_bytes());
            header.extend(vec![0; after]);
            header.extend(name.as_bytes());
            header
        };
        out.extend(header(0x0403_4b50, 4, 2));
        out.extend(packed);
        let directory = header(0x0201_4b50, 6, 16);
        let start = out.len() as u32;
        out.extend(&directory);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0, 0, 0, 0, 1, 0, 1, 0]);
        out.extend((directory.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn finds_the_backup_file_inside_the_zip() {
        let body = backup().to_string();
        let size = body.len() as u32;
        let text = |file: &[u8]| backup_text(file, TEXT_BYTES);
        let deflated = miniz_oxide::deflate::compress_to_vec(body.as_bytes(), 6);
        assert_eq!(text(&zip("Standard Notes Backup and Import File.txt", 8, &deflated, size)).unwrap(), body);
        assert_eq!(text(&zip("backup.json", 0, body.as_bytes(), size)).unwrap(), body);
        assert!(text(&zip("folder/notes.txt", 0, body.as_bytes(), size))
            .unwrap_err()
            .to_string()
            .contains("no Standard Notes backup file"));
        assert_eq!(text("\u{feff}{\"items\":[]}".as_bytes()).unwrap(), "{\"items\":[]}");
        let marked = miniz_oxide::deflate::compress_to_vec("\u{feff}{\"items\":[]}".as_bytes(), 6);
        assert_eq!(text(&zip("backup.json", 8, &marked, 15)).unwrap(), "{\"items\":[]}");
        // A zip64 entry keeps its size elsewhere, and a size that is wrong is
        // no reason to refuse a file that unpacks: what comes out is what counts.
        assert_eq!(text(&zip("backup.json", 8, &deflated, u32::MAX)).unwrap(), body);
        assert_eq!(text(&zip("backup.json", 8, &deflated, 10)).unwrap(), body);
        // Cut short anywhere, a zip is refused and nothing worse.
        let whole = zip("backup.json", 8, &deflated, size);
        for length in 0..whole.len() {
            let _ = text(&whole[..length]);
        }
    }

    #[test]
    fn a_backup_that_is_too_large_is_refused_before_it_takes_the_memory() {
        let refused = |result: Result<String>| result.unwrap_err().to_string().contains("too large to be read here");
        // A megabyte of nothing packs into a kilobyte.
        let body = vec![b' '; 1 << 20];
        let deflated = miniz_oxide::deflate::compress_to_vec(&body, 6);
        assert!(deflated.len() < 2000);
        let zip = |method: u16, packed: &[u8], unpacked: u32| zip("backup.json", method, packed, unpacked);
        let limit = body.len() - 1;
        assert_eq!(backup_text(&zip(8, &deflated, body.len() as u32), body.len()).unwrap().len(), body.len());
        // Said by the zip, or not said, or said wrong: it stops at the limit.
        assert!(refused(backup_text(&zip(8, &deflated, body.len() as u32), limit)));
        assert!(refused(backup_text(&zip(8, &deflated, u32::MAX), limit)));
        assert!(refused(backup_text(&zip(8, &deflated, 10), limit)));
        // Stored as it is, and not in a zip at all.
        assert!(refused(backup_text(&zip(0, &body, body.len() as u32), limit)));
        assert!(refused(backup_text(&body, limit)));
        assert_eq!(backup_text(&body, body.len()).unwrap().len(), body.len());

        let error = read_backup(&vec![0; FILE_BYTES + 1], NOW).unwrap_err().to_string();
        assert_eq!(error, "this file is too large to be read here (over 256 MB)");
    }
}
