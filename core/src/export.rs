//! All notes as Markdown files in one zip, for a copy that depends on nothing
//! of mysync: each file starts with the note's title, tags and dates.
//!
//! What goes into the copy and how the files are named is decided here, so
//! that a copy made in the browser and one made on a phone are the same.

use crate::notes::Note;
use crate::Replica;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const NAME_CHARS: usize = 80;
const UNTITLED: &str = "Untitled";

/// A file name for each note, by id: its title, made safe, and never the same twice.
pub fn file_names(notes: &[Note]) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    let mut taken = BTreeSet::new();
    for note in notes {
        let base = safe_name(&note.own_title);
        let mut name = base.clone();
        let mut n = 2;
        // Some file systems hold "Plan" and "plan" to be one name.
        while !taken.insert(name.to_lowercase()) {
            name = format!("{base} ({n})");
            n += 1;
        }
        names.insert(note.id.clone(), name);
    }
    names
}

/// A title as a file name that every common file system takes.
fn safe_name(title: &str) -> String {
    let mut name = String::new();
    let mut in_gap = false;
    for c in title.chars() {
        if c.is_whitespace() || c.is_control() || r#"\/:*?"<>|"#.contains(c) {
            in_gap = true;
        } else {
            if in_gap && !name.is_empty() {
                name.push(' ');
            }
            in_gap = false;
            name.push(c);
        }
    }
    let ends = |c: char| c == '.' || c == ' ';
    let name: String = name.trim_matches(ends).chars().take(NAME_CHARS).collect();
    let name = name.trim_end_matches(ends);
    if name.is_empty() {
        UNTITLED.into()
    } else {
        name.into()
    }
}

/// One note as a Markdown file. Links to other notes name their files.
pub fn note_file(note: &Note, names: &BTreeMap<String, String>) -> String {
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    let tags: Vec<String> = note.tags.iter().map(|tag| quoted(tag)).collect();
    let mut file = format!(
        "---\ntitle: {}\ntags: [{}]\ncreated: {}\nupdated: {}\nid: {}\n---\n\n",
        quoted(&note.own_title),
        tags.join(", "),
        Moment::of(note.created_at).iso(),
        Moment::of(note.updated_at).iso(),
        note.id,
    );
    let mut rest = note.text.as_str();
    while let Some(at) = rest.find("[[") {
        file.push_str(&rest[..at]);
        let name = rest.get(at + 2..at + 40).filter(|_| rest.get(at + 38..at + 40) == Some("]]"));
        match name.and_then(|link| link.get(..36)).and_then(|id| names.get(id)) {
            Some(name) => {
                file.push_str(&format!("[[{name}]]"));
                rest = &rest[at + 40..];
            }
            None => {
                file.push_str("[[");
                rest = &rest[at + 2..];
            }
        }
    }
    file.push_str(rest);
    if !file.ends_with('\n') {
        file.push('\n');
    }
    file
}

impl Replica {
    /// A zip with one Markdown file for every note that is not in the bin.
    /// Nothing in it is encrypted.
    pub fn export_zip(&self) -> Vec<u8> {
        let mut notes = self.notes();
        // Oldest first, so that of two notes with one title the older keeps the plain name.
        notes.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        let names = file_names(&notes);
        let mut files: Vec<File> = notes
            .iter()
            .map(|note| File {
                name: format!("{}.md", names[&note.id]),
                data: note_file(note, &names).into_bytes(),
                at: Moment::of(note.updated_at),
            })
            .collect();
        let metadata = json!({"savedSearches": self.views(), "settings": self.settings()});
        files.push(File {
            name: "mysync-notes.json".into(),
            data: format!("{metadata:#}\n").into_bytes(),
            at: Moment::of(notes.iter().map(|n| n.updated_at).max().unwrap_or_default()),
        });
        zip(&files)
    }

    /// Plaintext for personal recovery. The normal login view and CSV deliberately
    /// omit passkey material, so read the original fields only for this export.
    pub fn export_vault_json(&self) -> String {
        let entries: Vec<_> = self
            .logins()
            .into_iter()
            .map(|login| {
                let item = self.get(&login.id).expect("a listed login belongs to this replica");
                json!({
                    "id": login.id, "type": login.kind, "created": iso(login.created_at),
                    "updated": iso(login.updated_at), "conflictOf": login.conflict_of,
                    "fields": item.content.fields,
                })
            })
            .collect();
        let vault = json!({
            "entries": entries,
            "passkeyEncoding": "passkeyKey is a PKCS#8 private key. It, credentialId and userHandle use unpadded base64url."
        });
        format!("{vault:#}\n")
    }

    /// Provider credentials only. The Git repositories live with the providers.
    pub fn export_repo_accounts_json(&self) -> String {
        let accounts: Vec<_> = self
            .repo_accounts()
            .into_iter()
            .map(|account| {
                let item = self.get(&account.id).expect("a listed account belongs to this replica");
                json!({
                    "id": account.id, "name": account.name, "provider": account.provider,
                    "host": account.host, "token": item.content.fields.get("token"),
                    "created": iso(item.content.created_at), "updated": iso(item.content.updated_at),
                    "conflictOf": account.conflict_of,
                })
            })
            .collect();
        format!("{:#}\n", json!({"accounts":accounts}))
    }
}

/// Milliseconds since 1970 as `2024-06-06T07:08:10.000Z`.
pub(crate) fn iso(at: i64) -> String {
    Moment::of(at).iso()
}

/// A point in time as a calendar says it, in UTC.
struct Moment {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    millisecond: u32,
}

impl Moment {
    /// `at` is milliseconds since 1970.
    fn of(at: i64) -> Moment {
        let (days, in_day) = (at.div_euclid(86_400_000), at.rem_euclid(86_400_000) as u32);
        // Days to a date, counting from 1 March of year 0 in 400-year eras
        // (Howard Hinnant's "civil_from_days").
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let day_of_era = z.rem_euclid(146_097);
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
        Moment {
            year: year_of_era + era * 400 + i64::from(month <= 2),
            month: month as u32,
            day: (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32,
            hour: in_day / 3_600_000,
            minute: in_day / 60_000 % 60,
            second: in_day / 1000 % 60,
            millisecond: in_day % 1000,
        }
    }

    fn iso(&self) -> String {
        let Moment { year, month, day, hour, minute, second, millisecond } = self;
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millisecond:03}Z")
    }

    /// The time and the date as a zip holds them; it knows no year before 1980.
    fn dos(&self) -> (u16, u16) {
        match u16::try_from(self.year - 1980) {
            Ok(years) if years < 128 => (
                (self.hour << 11 | self.minute << 5 | self.second >> 1) as u16,
                years << 9 | (self.month << 5 | self.day) as u16,
            ),
            _ => (0, 1 << 5 | 1),
        }
    }
}

struct File {
    name: String,
    data: Vec<u8>,
    at: Moment,
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    !crc
}

/// A zip of files stored as they are (notes are small; this needs no compressor).
fn zip(files: &[File]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for file in files {
        let offset = out.len() as u32;
        let (time, date) = file.at.dos();
        // Shared by the entry before the file and the one in the directory:
        // version 2.0, names in UTF-8, stored, time, date, checksum, sizes, name length, no extra.
        let mut common = Vec::with_capacity(26);
        for field in [20, 0x0800, 0, time, date] {
            common.extend(field.to_le_bytes());
        }
        common.extend(crc32(&file.data).to_le_bytes());
        common.extend((file.data.len() as u32).to_le_bytes());
        common.extend((file.data.len() as u32).to_le_bytes());
        common.extend((file.name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());

        out.extend(0x0403_4b50u32.to_le_bytes());
        out.extend(&common);
        out.extend(file.name.as_bytes());
        out.extend(&file.data);

        directory.extend(0x0201_4b50u32.to_le_bytes());
        directory.extend(20u16.to_le_bytes());
        directory.extend(&common);
        // No comment, first disk, no attributes; then where the file starts.
        directory.extend([0; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(file.name.as_bytes());
    }
    let start = out.len() as u32;
    let size = directory.len() as u32;
    out.extend(directory);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use serde_json::json;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    /// 2 January 2024, and 6 June 2024 at 07:08:10, in UTC.
    const CREATED: i64 = 1_704_153_600_000;
    const UPDATED: i64 = 1_717_657_690_000;

    fn note(id: &str, title: &str, text: &str, tags: &[&str]) -> Note {
        let content = crate::Content {
            kind: "note".into(),
            created_at: CREATED,
            updated_at: UPDATED,
            conflict_of: None,
            version: 1,
            fields: json!({ "title": title, "text": text, "tags": tags }).as_object().unwrap().clone(),
        };
        Note::read(id, &content, false)
    }

    #[test]
    fn file_names_are_safe_and_never_the_same_twice() {
        let notes: Vec<Note> = ["Plan: a/b?", "plan  a b", "", "  ", "..", "a\tb\u{0}c"]
            .iter()
            .enumerate()
            .map(|(n, title)| note(&n.to_string(), title, "", &[]))
            .collect();
        let names = file_names(&notes);
        let names: Vec<&str> = notes.iter().map(|note| names[&note.id].as_str()).collect();
        assert_eq!(names, ["Plan a b", "plan a b (2)", "Untitled", "Untitled (2)", "Untitled (3)", "a b c"]);
        assert_eq!(safe_name(&"é".repeat(200)).chars().count(), NAME_CHARS);
    }

    #[test]
    fn a_note_becomes_markdown_with_its_title_tags_and_dates_on_top() {
        let text = format!("milk\nsee [[{B}]] and [[99999999-9999-4999-8999-999999999999]] [[x]] [[");
        let notes = [note(A, "Shop \"now\"", &text, &["food", "home"]), note(B, "Other", "", &[])];
        let expected = [
            "---",
            "title: \"Shop \\\"now\\\"\"",
            "tags: [\"food\", \"home\"]",
            "created: 2024-01-02T00:00:00.000Z",
            "updated: 2024-06-06T07:08:10.000Z",
            &format!("id: {A}"),
            "---",
            "",
            "milk",
            "see [[Other]] and [[99999999-9999-4999-8999-999999999999]] [[x]] [[",
            "",
        ]
        .join("\n");
        assert_eq!(note_file(&notes[0], &file_names(&notes)), expected);
    }

    #[test]
    fn dates_come_out_right_around_leap_days_and_before_1970() {
        assert_eq!(Moment::of(0).iso(), "1970-01-01T00:00:00.000Z");
        assert_eq!(Moment::of(-1).iso(), "1969-12-31T23:59:59.999Z");
        assert_eq!(Moment::of(1_709_164_800_000).iso(), "2024-02-29T00:00:00.000Z");
        assert_eq!(Moment::of(951_868_799_999).iso(), "2000-02-29T23:59:59.999Z");
        // A zip cannot say 1969: such a file is dated 1 January 1980.
        assert_eq!(Moment::of(-1).dos(), (0, 0b100001));
    }

    #[test]
    fn the_zip_opens_with_an_ordinary_unzipper() {
        let mut replica = Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap();
        let mut add =
            |fields: serde_json::Value, now| replica.create("note", fields.as_object().unwrap().clone(), now).unwrap();
        add(json!({ "title": "Größe ✓", "text": "ünïcode\n", "tags": [] }), 1);
        add(json!({ "title": "Second", "text": "two", "tags": [] }), 2);
        let binned = add(json!({ "title": "Thrown away", "text": "", "tags": ["x"] }), 3);
        replica.trash(&binned, 4).unwrap();

        let path = std::env::temp_dir().join(format!("mysync-export-{}.zip", std::process::id()));
        std::fs::write(&path, replica.export_zip()).unwrap();
        let script = "import sys, zipfile, json; z = zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; print(json.dumps([[n, z.read(n).decode()] for n in z.namelist()]))";
        let output = std::process::Command::new("python3").args(["-c", script]).arg(&path).output().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

        let files: Vec<(String, String)> = serde_json::from_slice(&output.stdout).unwrap();
        let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Größe ✓.md", "Second.md", "mysync-notes.json"], "the note in the bin stays out");
        let metadata: serde_json::Value = serde_json::from_str(&files[2].1).unwrap();
        assert_eq!(metadata["settings"]["typingAssistance"], true);
        assert_eq!(metadata["savedSearches"], json!([]));
        assert!(files[0].1.ends_with("---\n\nünïcode\n"));
        assert!(files[1].1.ends_with("---\n\ntwo\n"));
    }
}
