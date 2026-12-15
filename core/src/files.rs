//! File manifests are a single field for three-way merging. Only encrypted
//! chunks travel outside the replica. A new upload always gets a fresh key.
use crate::{crypto, merge::Fields, Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub const CHUNK: usize = 4 * 1024 * 1024;
pub const MAX: u64 = 256 * 1024 * 1024 * 1024;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Manifest {
    key: String,
    pub size: u64,
    pub chunks: Vec<String>,
    pub mime: String,
}

fn invalid() -> Error {
    Error::Invalid("Invalid file or incomplete upload".into())
}

impl Manifest {
    pub fn new(size: u64, mime: String) -> Result<Self> {
        if size > MAX {
            return Err(invalid());
        }
        Ok(Self { key: crypto::encode(&crypto::generate_key()?), size, chunks: vec![], mime })
    }

    fn context(&self, index: usize) -> String {
        format!("mysync file v1/{}/{index}", self.size)
    }

    fn length(&self, index: usize) -> Result<usize> {
        if self.size > MAX || index >= self.size.div_ceil(CHUNK as u64) as usize {
            return Err(invalid());
        }
        Ok((self.size - index as u64 * CHUNK as u64).min(CHUNK as u64) as usize)
    }

    pub fn push(&mut self, plain: &[u8]) -> Result<Vec<u8>> {
        let index = self.chunks.len();
        if plain.len() != self.length(index)? {
            return Err(invalid());
        }
        let sealed = crypto::seal(&crypto::decode_key(&self.key)?, self.context(index).as_bytes(), plain)?;
        self.chunks.push(digest(&sealed));
        Ok(sealed)
    }

    pub fn read(&self, index: usize, sealed: &[u8]) -> Result<Vec<u8>> {
        let len = self.length(index)?;
        if self.chunks.get(index) != Some(&digest(sealed)) {
            return Err(Error::Decrypt);
        }
        let bytes = crypto::open(&crypto::decode_key(&self.key)?, self.context(index).as_bytes(), sealed)?;
        if bytes.len() != len {
            return Err(Error::Decrypt);
        }
        Ok(bytes)
    }

    pub fn validate(&self) -> Result<()> {
        crypto::decode_key(&self.key)?;
        if self.size > MAX
            || self.chunks.len() != self.size.div_ceil(CHUNK as u64) as usize
            || self.chunks.iter().any(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Replica {
    // Browsing needs sizes and version identity, never the full digest lists.
    pub fn files(&self) -> Vec<Value> {
        self.live_items()
            .filter(|(_, content, _)| content.kind == "file")
            .map(|(id, content, dirty)| {
                let fields: Fields = content
                    .fields
                    .iter()
                    .map(|(name, value)| {
                        let summary = if name == "data" {
                            json!({"id":id,"key":value["key"],"size":value["size"],"mime":value["mime"]})
                        } else {
                            value.clone()
                        };
                        (name.clone(), summary)
                    })
                    .collect();
                json!({"id":id,"fields":fields,"updated":content.updated_at,
                    "conflict":content.conflict_of,"dirty":dirty})
            })
            .collect()
    }

    pub fn file_manifest(&self, id: &str, key: &str) -> Result<Value> {
        let mut content = self.get(id).ok_or_else(invalid)?.content;
        let data = content.fields.remove("data").ok_or_else(invalid)?;
        if content.kind != "file" || data["key"] != key {
            return Err(Error::Invalid("This file changed. Reopen it to try again.".into()));
        }
        Ok(data)
    }

    pub fn save_file(&mut self, id: &str, fields: Fields, now: i64) -> Result<String> {
        let name = fields.get("name").and_then(Value::as_str).ok_or_else(invalid)?;
        if name.trim().is_empty() || name.contains(['/', '\\', '\0']) || matches!(name, "." | "..") || name.len() > 255
        {
            return Err(Error::Invalid("Choose a file name without path separators".into()));
        }
        let folder = fields.get("folder").and_then(Value::as_bool).ok_or_else(invalid)?;
        if !folder {
            let manifest: Manifest =
                serde_json::from_value(fields.get("data").ok_or_else(invalid)?.clone()).map_err(|_| invalid())?;
            manifest.validate()?;
        } else if fields.contains_key("data") {
            return Err(invalid());
        }
        let mut parent = fields.get("parent").and_then(Value::as_str).ok_or_else(invalid)?.to_owned();
        let mut seen = std::collections::HashSet::new();
        while !parent.is_empty() {
            if parent == id || !seen.insert(parent.clone()) {
                return Err(Error::Invalid("A folder cannot contain itself".into()));
            }
            let p = self.get(&parent).ok_or_else(invalid)?.content;
            if p.kind != "file"
                || p.fields.get("folder") != Some(&Value::Bool(true))
                || p.fields.contains_key("trashed")
            {
                return Err(invalid());
            }
            parent = p.fields.get("parent").and_then(Value::as_str).ok_or_else(invalid)?.to_owned();
        }
        if id.is_empty() {
            return self.create("file", fields, now);
        }
        let old = self.get(id).ok_or_else(invalid)?.content;
        if old.kind != "file" || old.fields.get("folder") != fields.get("folder") {
            return Err(invalid());
        }
        let before = old.fields.get("trashed");
        let after = fields.get("trashed");
        if folder && before.is_some() != after.is_some() {
            for child in self.file_descendants(id, before) {
                let mut content = self.get(&child).ok_or_else(invalid)?.content;
                if let Some(at) = after {
                    content.fields.insert("trashed".into(), at.clone());
                } else {
                    content.fields.remove("trashed");
                }
                self.update(&child, content.fields, now)?;
            }
        }
        self.update(id, fields, now)?;
        Ok(id.into())
    }

    // The same trash timestamp travels with the whole subtree. Stop at
    // independently binned children, and tolerate cycles from concurrent moves.
    fn file_descendants(&self, root: &str, trashed: Option<&Value>) -> Vec<String> {
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        for (id, item, _) in self.live_items() {
            if item.kind == "file" && item.fields.get("trashed") == trashed {
                if let Some(parent) = item.fields.get("parent").and_then(Value::as_str) {
                    children.entry(parent).or_default().push(id);
                }
            }
        }
        let mut stack = vec![root];
        let mut seen = HashSet::from([root]);
        let mut result = Vec::new();
        while let Some(parent) = stack.pop() {
            for child in children.remove(parent).unwrap_or_default() {
                if seen.insert(child) {
                    result.push(child.to_owned());
                    stack.push(child);
                }
            }
        }
        result
    }

    pub fn delete_binned_file(&mut self, id: &str, now: i64) -> Result<()> {
        let item = self.get(id).ok_or_else(invalid)?.content;
        if item.kind != "file" {
            return Err(invalid());
        }
        let at = item.fields.get("trashed").ok_or_else(|| Error::Invalid("File is no longer in the bin".into()))?;
        if item.fields.get("folder") == Some(&Value::Bool(true)) {
            for child in self.file_descendants(id, Some(at)) {
                self.delete(&child, now)?;
            }
        }
        self.delete(id, now)
    }

    pub fn empty_file_bin(&mut self, now: i64) -> Result<()> {
        let ids: Vec<_> = self
            .live_items()
            .filter(|(_, item, _)| item.kind == "file" && item.fields.contains_key("trashed"))
            .map(|(id, _, _)| id.to_owned())
            .collect();
        for id in ids {
            self.delete(&id, now)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_bin_operations_preserve_independent_items_and_sync_deletions() {
        let mut r = Replica::new([1; 32]);
        let folder = |parent: &str| json!({"name":"dir","folder":true,"parent":parent}).as_object().unwrap().clone();
        let root = r.save_file("", folder(""), 1).unwrap();
        let nested = r.save_file("", folder(&root), 2).unwrap();
        let file =
            json!({"name":"empty","folder":false,"parent":nested,"data":Manifest::new(0,String::new()).unwrap()});
        let leaf = r.save_file("", file.as_object().unwrap().clone(), 3).unwrap();
        let mut earlier = folder(&root);
        earlier.insert("trashed".into(), json!(4));
        let separate = r.save_file("", earlier, 4).unwrap();
        let other = r.save_file("", folder(""), 5).unwrap();
        let note = r.create("note", json!({"trashed":4}).as_object().unwrap().clone(), 5).unwrap();
        assert!(r.delete_binned_file(&root, 5).is_err());
        assert!(r.delete_binned_file(&note, 5).is_err());

        let mut trash = folder("");
        trash.insert("trashed".into(), json!(6));
        r.save_file(&root, trash.clone(), 6).unwrap();
        for id in [&root, &nested, &leaf] {
            assert_eq!(r.get(id).unwrap().content.fields["trashed"], 6);
        }
        r.save_file(&root, folder(""), 7).unwrap();
        assert_eq!(r.get(&leaf).unwrap().content.fields, *file.as_object().unwrap());
        assert_eq!(r.get(&nested).unwrap().content.fields, folder(&root));
        assert_eq!(r.get(&separate).unwrap().content.fields["trashed"], 4);

        let mut server = crate::replica::testing::MemoryServer::default();
        let mut peer = Replica::new([1; 32]);
        let mut sync = |replica: &mut Replica| {
            let request = replica.begin_sync().unwrap();
            replica.finish_sync(&server.sync(&request)).unwrap();
        };
        r.save_file(&root, trash, 8).unwrap();
        sync(&mut r);
        sync(&mut peer);
        peer.delete_binned_file(&root, 9).unwrap();
        assert!(peer.get(&separate).is_some());
        peer.empty_file_bin(10).unwrap();
        sync(&mut peer);
        sync(&mut r);
        for id in [&root, &nested, &leaf, &separate] {
            assert!(r.get(id).is_none());
        }
        assert!(r.get(&other).is_some());
        assert!(r.get(&note).is_some());
    }

    #[test]
    fn large_file_round_trips_through_sync_and_authenticates_tail() {
        // Stand in for earlier ciphertext objects without allocating their contents.
        let size = 200_u64 * 1024 * 1024 * 1024 + 3;
        let mut m = Manifest::new(size, String::new()).unwrap();
        let index = (size / CHUNK as u64) as usize;
        m.chunks.resize(index, digest(b"earlier chunk"));
        let tail = m.push(b"end").unwrap();
        let mut r = Replica::new([1; 32]);
        let fields = json!({"name":"archive","folder":false,"parent":"","data":m});
        let id = r.save_file("", fields.as_object().unwrap().clone(), 1).unwrap();
        let mut server = crate::replica::testing::MemoryServer::default();
        let request = r.begin_sync().unwrap();
        assert_eq!(request.changes.len(), 1);
        r.finish_sync(&server.sync(&request)).unwrap();
        let mut other = Replica::new([1; 32]);
        let pull = other.begin_sync().unwrap();
        other.finish_sync(&server.sync(&pull)).unwrap();
        let items = other.files();
        assert!(items[0]["fields"]["data"].get("chunks").is_none());
        assert!(other.file_manifest(&id, "stale").is_err());
        let restored: Manifest = serde_json::from_value(other.file_manifest(&id, &m.key).unwrap()).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored.size, size);
        assert_eq!(restored.read(index, &tail).unwrap(), b"end");
    }

    #[test]
    fn authenticates_order_length_and_contents() {
        let mut m = Manifest::new(CHUNK as u64 + 1, String::new()).unwrap();
        assert!(m.validate().is_err());
        let first = m.push(&vec![7; CHUNK]).unwrap();
        let mut last = m.push(&[2]).unwrap();
        m.validate().unwrap();
        assert_eq!(m.read(1, &last).unwrap(), [2]);
        assert!(m.read(1, &first).is_err());
        last[1] ^= 1;
        m.chunks[1] = digest(&last);
        assert!(m.read(1, &last).is_err());
        assert!(Manifest::new(MAX + 1, String::new()).is_err());
    }
    #[test]
    fn folders_cannot_cycle_or_overwrite_other_apps() {
        let mut r = Replica::new([1; 32]);
        let folder = |parent: &str| json!({"name":"folder","folder":true,"parent":parent}).as_object().unwrap().clone();
        let a = r.save_file("", folder(""), 1).unwrap();
        let b = r.save_file("", folder(&a), 2).unwrap();
        assert!(r.save_file(&a, folder(&b), 3).is_err());
        let note = r.create("note", folder(""), 4).unwrap();
        assert!(r.save_file(&note, folder(""), 5).is_err());
        assert_eq!(r.files().len(), 2);
    }
}
