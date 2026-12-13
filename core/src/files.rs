//! File manifests are a single field for three-way merging. Only encrypted
//! chunks travel outside the replica. A new upload always gets a fresh key.
use crate::{crypto, merge::Fields, Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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
        self.update(id, fields, now)?;
        Ok(id.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
