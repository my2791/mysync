//! The exact front matter and file links written by export::note_file.
use super::{bad_zip, count, timestamp, unpack, Backup, Counts, Summary, ZipEntry, UNPACKED_BYTES};
use crate::{crypto, export, notes::Note, Content, Error, Replica, Result};
use serde_json::json;
use std::collections::{HashMap, HashSet};

fn invalid() -> Error {
    Error::Import("expected a mysync Markdown ZIP with intact note headers and unique IDs".into())
}

fn header(file: &str) -> Option<(String, Content)> {
    let mut lines = file.strip_prefix("---\n")?.splitn(7, '\n');
    let title: String = serde_json::from_str(lines.next()?.strip_prefix("title: ")?).ok()?;
    let tags: Vec<String> = serde_json::from_str(lines.next()?.strip_prefix("tags: ")?).ok()?;
    let date = |s: &str| timestamp(s).filter(|&at| export::iso(at) == s);
    let created_at = date(lines.next()?.strip_prefix("created: ")?)?;
    let updated_at = date(lines.next()?.strip_prefix("updated: ")?)?;
    let id = lines.next()?.strip_prefix("id: ")?;
    if !crate::transfer::valid_id(id) || lines.next()? != "---" {
        return None;
    }
    let text = lines.next()?.strip_prefix('\n')?;
    let fields = json!({"title": title, "tags": tags, "text": text}).as_object()?.clone();
    Some((id.into(), Content { kind: "note".into(), created_at, updated_at, conflict_of: None, version: 1, fields }))
}

// File names are at most 80 characters. Use exact names, including disambiguating
// suffixes and brackets, and leave unresolved links untouched.
fn restore_links(mut text: &str, names: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some(at) = text.find("[[") {
        out.push_str(&text[..at + 2]);
        text = &text[at + 2..];
        let limit = text.char_indices().nth(96).map_or(text.len(), |(i, _)| i);
        if let Some((end, id)) =
            text[..limit].rmatch_indices("]]").find_map(|(end, _)| names.get(&text[..end]).map(|id| (end, id)))
        {
            out.push_str(id);
            out.push_str("]]");
            text = &text[end + 2..];
        }
    }
    out.push_str(text);
    out
}

pub(super) fn read(file: &[u8], entries: Vec<ZipEntry>) -> Result<Backup> {
    let mut remaining = UNPACKED_BYTES;
    let mut notes = Vec::new();
    let mut names = HashMap::new();
    let mut ids = HashSet::new();
    let mut tags = HashSet::new();
    let mut extras = None;
    for entry in entries {
        let bytes = unpack(file, &entry, remaining)?;
        if export::crc32(&bytes) != entry.crc {
            return Err(bad_zip());
        }
        remaining -= bytes.len();
        if entry.name == "mysync-notes.json" {
            #[derive(serde::Deserialize)]
            struct Extra {
                version: u32,
                items: Vec<(String, Content)>,
            }
            let data: Extra = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            if data.version != 1 || extras.is_some() {
                return Err(invalid());
            }
            extras = Some(data.items);
            continue;
        }
        let name =
            entry.name.strip_suffix(".md").filter(|n| !n.is_empty() && !n.contains(['/', '\\'])).ok_or_else(invalid)?;
        let (id, content) = header(std::str::from_utf8(&bytes).map_err(|_| invalid())?).ok_or_else(invalid)?;
        if !ids.insert(id.clone()) || names.insert(name.into(), id.clone()).is_some() {
            return Err(invalid());
        }
        tags.extend(Note::read(&id, &content, false).tags);
        notes.push((id, content));
    }
    for (_, content) in &mut notes {
        if let Some(serde_json::Value::String(text)) = content.fields.get_mut("text") {
            *text = restore_links(text, &names);
        }
    }
    let counts = Counts { notes: notes.len(), tags: tags.len(), ..Counts::default() };
    let mut has_settings = false;
    for (id, mut item) in extras.unwrap_or_default() {
        if !crate::transfer::valid_id(&id) || !ids.insert(id.clone()) {
            return Err(invalid());
        }
        let f = &item.fields;
        match item.kind.as_str() {
            "view" if f.len() == 2 && ["name", "query"].iter().all(|k| f.get(*k).is_some_and(|v| v.is_string())) => {}
            "settings"
                if !has_settings && f.len() == 1 && f.get("typingAssistance").is_some_and(|v| v.is_boolean()) =>
            {
                has_settings = true
            }
            _ => return Err(invalid()),
        }
        item.version = 1;
        notes.push((id, item));
    }
    Ok(Backup { notes: Vec::new(), markdown: Some(notes), counts })
}

// The exporter adds a final newline if missing. Compare the exported form,
// without trimming any other whitespace or treating dates as edits.
fn same(a: &Note, b: &Note) -> bool {
    let body = |s: &str| if s.ends_with('\n') { s.to_owned() } else { format!("{s}\n") };
    a.own_title == b.own_title && a.tags == b.tags && body(&a.text) == body(&b.text)
}

fn plan<'a>(replica: &Replica, notes: &'a [(String, Content)]) -> Vec<(&'a str, &'a Content, bool)> {
    let mut copies: HashMap<String, Vec<Note>> = HashMap::new();
    for item in replica.list() {
        if item.content.kind == "note" {
            if let Some(id) = &item.content.conflict_of {
                copies.entry(id.clone()).or_default().push(Note::read(&item.id, &item.content, false));
            }
        }
    }
    let mut additions = Vec::new();
    for (id, content) in notes {
        if content.kind != "note" {
            if !replica.contains_id(id) && (content.kind != "settings" || replica.settings_item().is_none()) {
                additions.push((id.as_str(), content, false));
            }
            continue;
        }
        let incoming = Note::read(id, content, false);
        let matches = replica
            .get(id)
            .is_some_and(|item| item.content.kind == "note" && same(&incoming, &Note::read(id, &item.content, false)));
        if matches || copies.get(id).is_some_and(|group| group.iter().any(|n| same(&incoming, n))) {
            continue;
        }
        additions.push((id.as_str(), content, replica.contains_id(id)));
    }
    additions
}

pub(super) fn summary(replica: &Replica, notes: &[(String, Content)], counts: Counts) -> Summary {
    let additions = plan(replica, notes);
    let fresh = additions.len();
    let conflicts = additions.iter().filter(|(_, _, copy)| *copy).count();
    let number = |n| count(n, "note", "notes");
    let mut facts = Vec::new();
    let new_notes = additions.iter().filter(|(_, item, _)| item.kind == "note").count();
    if new_notes < counts.notes {
        facts.push(format!("Already here and unchanged by import — {}.", number(counts.notes - new_notes)));
    }
    if notes.len() > counts.notes {
        let views = additions.iter().filter(|(_, item, _)| item.kind == "view").count();
        facts.push(format!("New saved searches — {views}. Existing searches stay unchanged."));
        if notes.iter().any(|(_, item)| item.kind == "settings") {
            facts.push(
                if additions.iter().any(|(_, item, _)| item.kind == "settings") {
                    "Typing assistance will be imported."
                } else {
                    "Your existing settings will be kept."
                }
                .into(),
            );
        }
    }
    if conflicts > 0 {
        facts.push(format!(
            "Both versions will be kept for {}. The imported version will be a conflict copy.",
            number(conflicts)
        ));
    }
    Summary {
        headline: format!("{} with {} in this mysync ZIP.", number(counts.notes), count(counts.tags, "tag", "tags")),
        facts,
        fresh,
        action: if fresh == 0 {
            "Nothing new to import".into()
        } else if fresh != new_notes {
            format!("Import {}", count(fresh, "item", "items"))
        } else {
            format!("Import {}", number(fresh))
        },
    }
}

pub(super) fn apply(replica: &mut Replica, notes: &[(String, Content)]) -> Result<usize> {
    let mut pending = Vec::new();
    let mut reserved: HashSet<String> = notes.iter().map(|(id, _)| id.clone()).collect();
    for (id, content, copy) in plan(replica, notes) {
        let mut content = content.clone();
        let target = if copy {
            content.conflict_of = Some(id.into());
            let mut candidate = crypto::derived_id(&[
                b"mysync markdown",
                id.as_bytes(),
                &serde_json::to_vec(&content).map_err(|_| invalid())?,
            ]);
            while replica.contains_id(&candidate) || !reserved.insert(candidate.clone()) {
                candidate = crypto::new_id()?;
            }
            candidate
        } else {
            id.into()
        };
        pending.push((target, content));
    }
    let count = pending.len();
    for (id, content) in pending {
        replica.insert_new(id, content);
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::read_backup;

    #[test]
    fn round_trip_and_repeated_conflict() {
        let mut source = Replica::new(crypto::generate_key().unwrap());
        let a = source.create_note("A/B", "one", &["work".into()], 0).unwrap();
        let b = source.create_note("A B", &format!("[[{a}]] [[unknown]]"), &[], 23).unwrap();
        source.edit_note(&a, None, Some(format!("[[{b}]]")), None, 1234).unwrap();
        let zip = source.export_zip();
        let backup = read_backup(&zip, 0).unwrap();
        assert_eq!(source.import_summary(&backup).fresh, 0);
        let mut dest = Replica::new(crypto::generate_key().unwrap());
        assert_eq!(dest.import_notes(&backup).unwrap(), 2);
        let first = dest.note(&a).unwrap();
        assert_eq!((first.created_at, first.updated_at), (0, 1234));
        assert_eq!(first.tags, ["work"]);
        assert_eq!(first.text, format!("[[{b}]]\n"));
        assert_eq!(dest.note(&b).unwrap().text, format!("[[{a}]] [[unknown]]\n"));
        dest.trash(&b, 2000).unwrap();
        dest.edit_note(&a, None, Some("my edit".into()), None, 3000).unwrap();
        assert_eq!(dest.import_summary(&backup).fresh, 1);
        assert_eq!(dest.import_notes(&backup).unwrap(), 1);
        assert_eq!(dest.note(&a).unwrap().text, "my edit");
        assert_eq!(dest.bin().len(), 1);
        let copy = dest.notes().into_iter().find(|n| n.conflict_of.as_ref() == Some(&a)).unwrap();
        assert_eq!(copy.text, first.text);
        assert_eq!(dest.import_notes(&backup).unwrap(), 0);
        dest.edit_note(&copy.id, None, Some("second edit".into()), None, 4000).unwrap();
        assert_eq!(dest.import_notes(&backup).unwrap(), 1);
        assert_eq!(dest.note(&copy.id).unwrap().text, "second edit");
    }

    #[test]
    fn searches_and_typing_settings_do_not_replace_local_preferences() {
        let mut source = Replica::new(crypto::generate_key().unwrap());
        let view = source.save_view(None, "Work", "{}", 5).unwrap();
        source.set_setting("typingAssistance", false.into(), 6).unwrap();
        source.set_setting("unrelated", "private".into(), 7).unwrap();
        let bytes = source.export_zip();
        assert!(!String::from_utf8_lossy(&bytes).contains("private"));
        let backup = read_backup(&bytes, 0).unwrap();
        let mut dest = Replica::new(crypto::generate_key().unwrap());
        assert_eq!(dest.import_notes(&backup).unwrap(), 2);
        assert_eq!(dest.get(&view).unwrap().content.fields["name"], "Work");
        assert!(!dest.settings().typing_assistance);
        dest.set_setting("typingAssistance", true.into(), 10).unwrap();
        assert_eq!(dest.import_notes(&backup).unwrap(), 0);
        assert!(dest.settings().typing_assistance);
        let mut existing = Replica::new(crypto::generate_key().unwrap());
        existing.set_setting("typingAssistance", true.into(), 12).unwrap();
        assert_eq!(existing.import_notes(&backup).unwrap(), 1);
        assert!(existing.settings().typing_assistance);
    }

    #[test]
    fn bad_file_never_imports_a_subset() {
        let mut source = Replica::new(crypto::generate_key().unwrap());
        assert_eq!(read_backup(&source.export_zip(), 0).unwrap().counts.notes, 0);
        source.create_note("first", "first", &[], 0).unwrap();
        source.create_note("other", "second", &[], 1).unwrap();
        let mut zip = source.export_zip();
        assert!(read_backup(&zip[..zip.len() - 1], 0).is_err());
        let at = zip.windows(6).position(|w| w == b"second").unwrap();
        zip[at] = b'x';
        assert!(read_backup(&zip, 0).is_err());
    }
}
