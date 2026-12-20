//! File manifests are a single field for three-way merging. Only encrypted
//! chunks travel outside the replica. A new upload always gets a fresh key.
use crate::protocol::Revision;
use crate::replica::Presence;
use crate::{crypto, merge::Fields, Content, Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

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

/// Whether an item of this kind keeps data in chunks on the server, named
/// by a manifest in its `data`: a file, and a photo of a book or of a recipe.
pub(crate) fn holds_data(kind: &str) -> bool {
    kind == "file" || crate::books::holds_data(kind) || crate::recipes::holds_data(kind)
}

/// Whether a deletion, sealed by a device at `version`, is that of an item
/// that keeps data, which this device has changed (`ours`) without having
/// heard: see where `Replica::apply_remote` asks. `known` is the version
/// this device knows the server to have had. A deletion that is not newer
/// is none: the server has handed out an old one again.
pub(crate) fn gone_with_its_data(ours: &Content, version: u64, known: u64) -> bool {
    holds_data(&ours.kind) && ours.fields.contains_key("data") && version > known
}

/// The chunks `ours` names that the version it was changed from (`base`)
/// did not: those of content put in its place here, which the server has
/// under no version of the item.
pub(crate) fn data_since(ours: &Content, base: &Option<Content>) -> Vec<String> {
    let before: HashSet<&str> = base.iter().flat_map(|base| chunks(&base.fields)).collect();
    chunks(&ours.fields).filter(|chunk| !before.contains(chunk)).map(str::to_owned).collect()
}

/// How the list of an upload's chunks is named, among the lists of the
/// files deleted for good: no item is called so.
const UPLOAD: &str = "upload-";

/// How many chunks one list of an upload names at most: 1 GiB of a file.
/// A longer upload goes on in a further list, so that what is stored for
/// each chunk stays as small as this, however large the file.
const UPLOAD_LIST: usize = 256;

/// Whether a list of chunks to remove is that of an upload that was begun
/// here ([`Replica::begin_upload`]) and not that of a file.
pub(crate) fn is_upload(id: &str) -> bool {
    id.starts_with(UPLOAD)
}

/// How the list an upload writes its chunks to is named, once it has
/// filled so many: by the upload's own name at first, and with a number
/// after it from then on.
fn upload_list(upload: &str, filled: usize) -> String {
    if filled == 0 {
        upload.into()
    } else {
        format!("{upload}.{filled}")
    }
}

/// The upload a list is of, where it is one of an upload's.
fn upload_of(list: &str) -> &str {
    list.split_once('.').map_or(list, |(upload, _)| upload)
}

/// The chunks a file's fields name, where they name any.
fn chunks(fields: &Fields) -> impl Iterator<Item = &str> {
    let list = fields.get("data").and_then(|data| data.get("chunks")).and_then(Value::as_array);
    list.into_iter().flatten().filter_map(Value::as_str)
}

/// A digest as the server names a chunk by it.
fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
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
                self.delete_for_good(&child, now)?;
            }
        }
        self.delete_for_good(id, now)
    }

    // The server keeps a file's chunks until a device says they can go, and
    // only a device can read which they are. What this version has is noted
    // here, for a file the server never saw; the older versions are read
    // from the server's history once it has taken the deletion. The same
    // goes for whatever else keeps its data as a file does (`holds_data`).
    pub(crate) fn delete_for_good(&mut self, id: &str, now: i64) -> Result<()> {
        let item = self.get(id).ok_or_else(invalid)?.content;
        self.delete(id, now)?;
        if holds_data(&item.kind) && item.fields.contains_key("data") {
            self.set_removal(id, Some(chunks(&item.fields).map(str::to_owned).collect()));
        }
        Ok(())
    }

    // An upload sends its chunks before there is an item to name them. One
    // that stops half way (the server is full, the connection drops, the
    // app is closed) would leave what it sent on the server with nothing
    // on any device to say so, counted toward the account's limit for
    // good. So an upload writes down each chunk before it sends it, under
    // a name of its own, where the chunks of files deleted for good are
    // written down: what is listed there is asked to be removed, less what
    // an item uses. While the upload runs its list is left alone.
    //
    // Such a list does not wait for unsent files as a file's does. That
    // wait is for chunks the server's version of a file may still use
    // while this device already has another. An upload's chunks are new,
    // sealed under a key of their own: no version on the server names
    // them, only an item made here from this very upload could, and what
    // an item here uses is never removed. And it must not wait: the chunks
    // of an upload that stopped may be what leaves the account no room to
    // take the unsent file.
    //
    // A file can have 65,536 chunks, and the list is stored before each of
    // them is sent. One list of them all would be stored again in full
    // every time, longer and longer: 6 MB at the end, and 190 GB of writing
    // in all for a file of 256 GiB. So a list takes `UPLOAD_LIST` chunks
    // and the upload goes on in the next: what is stored for a chunk is
    // one record of 23 KB at most, whatever the size of the file, under
    // 0.3% of what is sent. Each list is then removed like any other, on
    // its own.

    /// Begins an upload whose chunks are written down as they are sent.
    /// Says under which name. Follow with [`Replica::upload_sends`] before
    /// each chunk, and with [`Replica::end_upload`] however it ends.
    pub fn begin_upload(&mut self) -> Result<String> {
        let id = format!("{UPLOAD}{}", crate::crypto::new_id()?);
        self.set_uploading(&id, Some(0));
        Ok(id)
    }

    /// Writes down a chunk that the upload is about to send. Store the
    /// replica before sending it: what is not stored is not known after
    /// the app was closed.
    pub fn upload_sends(&mut self, upload: &str, chunk: &str) -> Result<()> {
        let Some(mut filled) = self.uploading(upload).filter(|_| is_digest(chunk)) else {
            return Err(invalid());
        };
        let mut sent = self.removals().get(&upload_list(upload, filled)).cloned().unwrap_or_default();
        if sent.iter().any(|known| known == chunk) {
            return Ok(());
        }
        if sent.len() >= UPLOAD_LIST {
            filled += 1;
            self.set_uploading(upload, Some(filled));
            sent = Vec::new();
        }
        sent.push(chunk.into());
        self.set_removal(&upload_list(upload, filled), Some(sent));
        Ok(())
    }

    /// The upload is over. With `kept`, an item names its chunks now, and
    /// its lists are forgotten. Without, it stopped before that: its
    /// chunks stay listed, and are removed from the server like those of a
    /// file deleted for good ([`Replica::file_removals`]).
    pub fn end_upload(&mut self, upload: &str, kept: bool) {
        self.set_uploading(upload, None);
        if kept {
            let lists: Vec<String> = self.removals().keys().filter(|list| upload_of(list) == upload).cloned().collect();
            for list in lists {
                self.set_removal(&list, None);
            }
        }
    }

    /// Makes the lists of uploads here what is stored: `records` is
    /// everything stored, read anew. For a program that shares its storage
    /// with another that was at work on the account when this one read it,
    /// as two tabs of a browser are. The other may have ended an upload
    /// since, in a file that this replica has never seen: what this one
    /// still lists of it is then that file's data, and must not be asked
    /// to be removed. Or it sent more of one and stopped: then this one
    /// lists too little. So call this once the other has stopped and all
    /// it stored is stored, and ask the server to remove what an upload's
    /// list names only after. The lists of uploads under way here are left
    /// as they are. A record that cannot be read fails the whole, and
    /// nothing is changed.
    pub fn adopt_uploads<'a>(&mut self, records: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<()> {
        let mut stored = BTreeMap::new();
        for (name, value) in records {
            if let Some((list, chunks)) = self.read_removal(name, value)?.filter(|(list, _)| is_upload(list)) {
                stored.insert(list, chunks);
            }
        }
        let here: Vec<String> = self.removals().keys().filter(|list| is_upload(list)).cloned().collect();
        for list in here.iter().filter(|list| !stored.contains_key(*list)) {
            if self.uploading(upload_of(list)).is_none() {
                self.set_removal(list, None);
            }
        }
        for (list, chunks) in stored {
            if self.uploading(upload_of(&list)).is_none() {
                self.set_removal(&list, Some(chunks));
            }
        }
        Ok(())
    }

    /// The files deleted for good whose data the server can remove now: it
    /// has taken the deletion, or the file never left this device. One that
    /// is back, because an edit made on another device won over the
    /// deletion, keeps its data and is forgotten here.
    ///
    /// None while a file here is changed or deleted and the server has not
    /// confirmed it (`unsent_files`). Which chunks are in use is read from
    /// the files as they are here, and the server's version of such a file
    /// is another: a file whose content was replaced here still has its
    /// old chunks as its current version there, for every other device,
    /// until the replacement has synced. They wait for that sync. What an
    /// upload that stopped has sent does not wait ([`Replica::begin_upload`]).
    pub fn file_removals(&mut self) -> Vec<String> {
        let ids: Vec<String> = self.removals().keys().cloned().collect();
        let mut ready = Vec::new();
        for id in ids {
            match self.presence(&id) {
                Presence::Live => self.set_removal(&id, None),
                Presence::Leaving => {}
                // An upload under way: what it sent is still wanted.
                Presence::Gone if self.uploading(upload_of(&id)).is_some() => {}
                Presence::Gone => ready.push(id),
            }
        }
        if self.unsent_files() {
            // The lists of uploads do not wait for that: see `begin_upload`.
            ready.retain(|id| is_upload(id));
        }
        ready
    }

    /// The chunks the server can remove for such a file: those of every
    /// version it has (`revisions`, all of them) and of the last one here,
    /// less what another file uses. A copy kept after a conflict shares its
    /// chunks with the file it is a copy of.
    ///
    /// Another file counts for as long as it can still be there: while it
    /// is live, while it is deleted here and the server has not taken the
    /// deletion, and while it waits for its own chunks to be removed. So a
    /// shared chunk goes only with the request of the last file that used
    /// it, and not at all if an edit made on another device brings one of
    /// them back.
    ///
    /// That last part this device cannot see for itself: a file it knows
    /// as gone may be back on the server since its last sync. The request
    /// therefore says how far the device has followed the server, and the
    /// server removes nothing if the account has changed since: see
    /// [`crate::client::Session::file_removal_requests`]. Only the version
    /// a file is at counts as in use; an older version of a file that is
    /// still there does not hold on to a chunk it shared with this one.
    pub fn file_removal_chunks(&self, id: &str, revisions: &[Revision]) -> Vec<String> {
        let mut found: BTreeSet<String> = self.removals().get(id).into_iter().flatten().cloned().collect();
        for revision in revisions.iter().filter(|revision| !revision.deleted) {
            if let Ok(content) = self.decrypt(id, &revision.blob) {
                if holds_data(&content.kind) {
                    found.extend(chunks(&content.fields).map(str::to_owned));
                }
            }
        }
        let live = self.live_items().map(|(other, item, _)| (other, item));
        for (_, item) in live.chain(self.leaving_items()).filter(|(other, item)| *other != id && holds_data(&item.kind))
        {
            for chunk in chunks(&item.fields) {
                found.remove(chunk);
            }
        }
        for (_, waiting) in self.removals().iter().filter(|(other, _)| other.as_str() != id) {
            for chunk in waiting {
                found.remove(chunk);
            }
        }
        found.into_iter().filter(|chunk| is_digest(chunk)).collect()
    }

    /// The server has removed the file's data.
    pub fn file_removed(&mut self, id: &str) {
        self.set_removal(id, None);
    }

    pub fn empty_file_bin(&mut self, now: i64) -> Result<()> {
        let ids: Vec<_> = self
            .live_items()
            .filter(|(_, item, _)| item.kind == "file" && item.fields.contains_key("trashed"))
            .map(|(id, _, _)| id.to_owned())
            .collect();
        for id in ids {
            self.delete_for_good(&id, now)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A device has changed a file of which the server has confirmed nothing
    // to it. The device made the file and the answer to the request that
    // took it to the server was lost; or it stopped before it had stored
    // that anything was sent; or the server was put back to an older state,
    // and the device has forgotten what it knew of it. Another device has
    // the file, and deletes it for good. However often the first has
    // changed the file, that says nothing of what the server had: the
    // deletion stands.
    #[test]
    fn a_file_deleted_for_good_is_not_brought_back_by_changes_the_server_confirmed_nothing_of() {
        let key = [1; 32];
        let mut manifest = Manifest::new(1000, String::new()).unwrap();
        manifest.push(&[1; 1000]).unwrap();
        let file = |name: &str, binned: bool| {
            let mut fields = json!({ "name": name, "folder": false, "parent": "", "data": manifest });
            if binned {
                fields["trashed"] = json!(1);
            }
            fields.as_object().unwrap().clone()
        };
        for lost in ["the answer", "what was stored of sending", "what the server knew"] {
            let (mut server, mut a, mut b) = (Server::default(), Replica::new(key), Replica::new(key));
            server.epoch = "first".into();
            let id = b.save_file("", file("made", false), 1).unwrap();
            let stored = b.drain_persist().unwrap();
            if lost == "what the server knew" {
                sync(&mut b, &mut server);
                server.epoch = "second".into();
                sync(&mut b, &mut server);
            } else {
                let request = b.begin_sync().unwrap();
                server.sync(&request);
                b.abort_sync();
            }
            if lost == "what was stored of sending" {
                let stored: Vec<(String, String)> =
                    stored.into_iter().filter_map(|op| Some((op.key, op.value?))).collect();
                b = Replica::load(key, stored.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
            }
            sync(&mut a, &mut server);
            a.save_file(&id, file("made", true), 2).unwrap();
            sync(&mut a, &mut server);
            a.delete_binned_file(&id, 3).unwrap();
            sync(&mut a, &mut server);
            assert!(server.items[id.as_str()].deleted);

            // Changed here as often as there, and once more.
            for (later, name) in ["one", "two", "three"].into_iter().enumerate() {
                b.save_file(&id, file(name, false), 4 + later as i64).unwrap();
            }
            sync(&mut b, &mut server);
            assert!(b.get(&id).is_none() && b.files().is_empty(), "lost: {lost}");
            assert_eq!(b.unsent(), 0);
            assert!(server.items[id.as_str()].deleted);
            sync(&mut a, &mut server);
            assert!(a.files().is_empty());
            // Nothing of it is under a version this device knows the server
            // to have: all of its data is put down to be removed.
            assert_eq!(b.file_removals(), [id.as_str()]);
            assert_eq!(b.file_removal_chunks(&id, &[]), manifest.chunks);
        }
    }

    // One device deletes a file for good, and the server has the deletion.
    // Another, which has not heard, takes the file out of the bin, or
    // renames it. An edit beats a deletion: that one would bring the file
    // back on every device, when its data is removed from the server, or
    // about to be.
    #[test]
    fn a_file_deleted_for_good_is_not_brought_back_by_a_device_that_had_not_heard() {
        use crate::replica::testing::MemoryServer;
        fn sync(replica: &mut Replica, server: &mut MemoryServer) {
            loop {
                let request = replica.begin_sync().unwrap();
                if !replica.finish_sync(&server.sync(&request)).unwrap().more {
                    return;
                }
            }
        }
        let data = |fill: u8| {
            let mut manifest = Manifest::new(1000, String::new()).unwrap();
            manifest.push(&[fill; 1000]).unwrap();
            manifest
        };
        let file = |name: &str, binned: bool, data: &Manifest| {
            let mut fields = json!({ "name": name, "folder": false, "parent": "", "data": data });
            if binned {
                fields["trashed"] = json!(1);
            }
            fields.as_object().unwrap().clone()
        };
        let name = |replica: &Replica, id: &str| replica.get(id).map(|entry| entry.content.fields["name"].clone());
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new([1; 32]), Replica::new([1; 32]));
        let first = data(1);
        let restored = a.save_file("", file("restored", true, &first), 1).unwrap();
        let renamed = a.save_file("", file("renamed", true, &first), 1).unwrap();
        let replaced = a.save_file("", file("replaced", true, &first), 1).unwrap();
        let earlier = a.save_file("", file("earlier", true, &first), 1).unwrap();
        let dir = |binned: bool| {
            let mut fields = json!({ "name": "dir", "folder": true, "parent": "" });
            if binned {
                fields["trashed"] = json!(1);
            }
            fields.as_object().unwrap().clone()
        };
        let folder = a.save_file("", dir(true), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // The deletions are on the server before the other device's edits.
        for id in [&restored, &renamed, &replaced, &folder] {
            a.delete_binned_file(id, 2).unwrap();
        }
        sync(&mut a, &mut server);
        let second = data(2);
        b.save_file(&restored, file("restored", false, &first), 3).unwrap();
        b.save_file(&renamed, file("another name", true, &first), 3).unwrap();
        b.save_file(&replaced, file("replaced", true, &second), 3).unwrap();
        b.save_file(&folder, dir(false), 3).unwrap();
        assert_eq!(b.unsent(), 4);
        sync(&mut b, &mut server);
        // The files stay deleted, here and there, and nothing waits to go.
        for id in [&restored, &renamed, &replaced] {
            assert_eq!(name(&b, id), None);
            assert!(server.items[id.as_str()].deleted);
        }
        assert_eq!(b.unsent(), 0);
        sync(&mut a, &mut server);
        assert_eq!(a.files().len(), b.files().len());
        // A folder keeps no data: it is back, as a note would be.
        assert_eq!((name(&a, &folder), name(&b, &folder)), (Some(json!("dir")), Some(json!("dir"))));
        // The content put in a file's place there never reached the
        // server: its chunks are that device's to have removed.
        assert_eq!(b.file_removals(), [replaced.as_str()]);
        assert_eq!(b.file_removal_chunks(&replaced, &[]), second.chunks);

        // An edit that reaches the server before the deletion wins as
        // before: the file is back, with its data.
        b.save_file(&earlier, file("earlier", false, &first), 4).unwrap();
        sync(&mut b, &mut server);
        a.delete_binned_file(&earlier, 5).unwrap();
        sync(&mut a, &mut server);
        assert_eq!((name(&a, &earlier), a.unsent()), (Some(json!("earlier")), 0));
        assert!(!server.items[earlier.as_str()].deleted);
        assert!(!a.file_removals().contains(&earlier));
    }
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

    type Server = crate::replica::testing::MemoryServer;

    fn sync(replica: &mut Replica, server: &mut Server) {
        let request = replica.begin_sync().unwrap();
        replica.finish_sync(&server.sync(&request)).unwrap();
    }

    /// Every version the server has of an item, newest first.
    fn history(server: &Server, id: &str) -> Vec<Revision> {
        let versions = server.history.iter().rev().filter(|item| item.id == id);
        versions.map(|i| Revision { rev: i.rev, deleted: i.deleted, blob: i.blob.clone(), created_at: 0 }).collect()
    }

    /// The data of a file of one chunk, and the chunk's digest.
    fn data(bytes: &[u8]) -> (Value, String) {
        let mut manifest = Manifest::new(bytes.len() as u64, String::new()).unwrap();
        manifest.push(bytes).unwrap();
        (json!(manifest), manifest.chunks[0].clone())
    }

    fn file(data: &Value, trashed: bool) -> Fields {
        let mut fields = json!({"name":"f","folder":false,"parent":"","data":data}).as_object().unwrap().clone();
        if trashed {
            fields.insert("trashed".into(), json!(1));
        }
        fields
    }

    #[test]
    fn data_of_a_file_deleted_for_good_is_removed_once_the_server_has_the_deletion() {
        use crate::client::{Response, Session};
        use crate::protocol::RevisionPage;
        let key = [1; 32];
        let mut server = Server::default();
        let (mut r, mut peer) = (Replica::new(key), Replica::new(key));

        // Two versions of a file.
        let ((old, old_chunk), (new, new_chunk)) = (data(b"old"), data(b"new"));
        let id = r.save_file("", file(&old, false), 1).unwrap();
        sync(&mut r, &mut server);
        r.save_file(&id, file(&new, true), 2).unwrap();
        sync(&mut r, &mut server);

        // Nothing is asked of the server before it has the deletion.
        r.delete_binned_file(&id, 3).unwrap();
        assert!(r.file_removals().is_empty());
        sync(&mut r, &mut server);
        assert_eq!(r.file_removals(), [id.as_str()]);
        // What is kept on the device says so after a restart too.
        let stored: Vec<(String, String)> =
            r.drain_persist().unwrap().into_iter().filter_map(|op| Some((op.key, op.value?))).collect();
        let mut r = Replica::load(key, stored.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        assert_eq!(r.file_removals(), [id.as_str()]);
        // The chunks of every version go: the last one's are known here,
        // the older ones' are read from the server's history.
        let mut both = [old_chunk, new_chunk.clone()];
        both.sort();
        assert_eq!(r.file_removal_chunks(&id, &[]), [new_chunk.as_str()]);
        assert_eq!(r.file_removal_chunks(&id, &history(&server, &id)), both);

        // The requests name them, and good answers end it.
        let session = Session {
            server: "https://s.example".into(),
            username: "me".into(),
            token: "t".into(),
            master_key: crypto::encode(&key),
        };
        let page = RevisionPage { revisions: history(&server, &id), ..Default::default() };
        let answer = |status: u16| Response { status, body: String::new() };
        let pages = Response { status: 200, body: serde_json::to_string(&page).unwrap() };
        let requests = session.file_removal_requests(&mut r, &id, &pages).unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].url.ends_with(&format!("/v1/items/{id}/objects/remove")));
        assert_eq!(
            serde_json::from_str::<Value>(requests[0].body.as_ref().unwrap()).unwrap(),
            json!({"digests": both, "seen": server.seq, "epoch": ""})
        );
        assert!(session.file_removal_requests(&mut r, &id, &answer(500)).is_err());
        // While a file is changed here and not yet synced, what is in use
        // on the server cannot be read off this device: nothing is asked,
        // also when the change came while the history was fetched, and the
        // file stays listed for later.
        let (other, _) = data(b"other");
        let unsynced = r.save_file("", file(&other, false), 3).unwrap();
        assert!(r.file_removals().is_empty());
        assert!(session.file_removal_requests(&mut r, &id, &pages).unwrap().is_empty());
        assert_eq!(session.finish_file_removal(&mut r, &id, &[]), Ok(true));
        r.delete(&unsynced, 3).unwrap();
        assert_eq!(r.file_removals(), [id.as_str()]);
        assert_eq!(session.file_removal_requests(&mut r, &id, &pages).unwrap().len(), 1);
        // A server from before, one that fails and one that has the file
        // back: the file is asked about again later.
        assert_eq!(session.finish_file_removal(&mut r, &id, &[answer(404)]), Ok(false));
        assert!(session.finish_file_removal(&mut r, &id, &[answer(204), answer(500)]).is_err());
        assert_eq!(session.finish_file_removal(&mut r, &id, &[answer(409)]), Ok(true));
        assert_eq!(r.file_removals(), [id.as_str()]);
        assert_eq!(session.finish_file_removal(&mut r, &id, &[answer(204)]), Ok(true));
        assert!(r.file_removals().is_empty());
        let forgotten = r.drain_persist().unwrap();
        assert!(forgotten.iter().any(|op| op.key == format!("removal:{id}") && op.value.is_none()));

        // A file that never left this device has its chunks on the server
        // all the same, and no history there.
        let (lone, lone_chunk) = data(b"lone");
        let unsent = r.save_file("", file(&lone, true), 4).unwrap();
        r.delete_binned_file(&unsent, 4).unwrap();
        assert_eq!(r.file_removals(), [unsent.as_str()]);
        assert_eq!(r.file_removal_chunks(&unsent, &[]), [lone_chunk]);
        r.file_removed(&unsent);

        // An edit made on another device wins over the deletion: the file
        // is back, and keeps its data.
        sync(&mut r, &mut server);
        let (kept, _) = data(b"kept");
        let back = r.save_file("", file(&kept, true), 5).unwrap();
        sync(&mut r, &mut server);
        sync(&mut peer, &mut server);
        let mut renamed = file(&kept, true);
        renamed.insert("name".into(), json!("renamed"));
        peer.save_file(&back, renamed, 6).unwrap();
        sync(&mut peer, &mut server);
        r.empty_file_bin(7).unwrap();
        assert!(r.file_removals().is_empty());
        sync(&mut r, &mut server);
        assert_eq!(r.get(&back).unwrap().content.fields["name"], "renamed");
        assert!(r.file_removals().is_empty());
        assert!(r.drain_persist().unwrap().iter().any(|op| op.key == format!("removal:{back}") && op.value.is_none()));
    }

    // Two files share a chunk, as a file and the copy kept of it after a
    // conflict do. The chunk must not be named while the other file may be
    // there. (That it is not removed either when the other file comes back
    // on the server unknown to this device is the server's to see to: the
    // request says what the device has seen. The server's tests have it.)
    #[test]
    fn a_shared_chunk_goes_only_with_the_last_file_that_uses_it() {
        let key = [1; 32];
        let (shared, chunk) = data(b"shared");
        let two_files = |server: &mut Server| {
            let mut r = Replica::new(key);
            let first = r.save_file("", file(&shared, true), 1).unwrap();
            let second = r.save_file("", file(&shared, true), 1).unwrap();
            sync(&mut r, server);
            (r, first, second)
        };

        // Both deleted for good, one after the other.
        let mut server = Server::default();
        let (mut r, first, second) = two_files(&mut server);
        r.delete_binned_file(&first, 2).unwrap();
        sync(&mut r, &mut server);
        assert_eq!(r.file_removals(), [first.as_str()]);
        // While the second is live it keeps the chunk.
        assert!(r.file_removal_chunks(&first, &history(&server, &first)).is_empty());
        // Deleted here, it may still come back: the server has not heard.
        // Nothing is asked for meanwhile, and the chunk would not be named.
        r.delete_binned_file(&second, 3).unwrap();
        assert!(r.file_removals().is_empty());
        assert!(r.file_removal_chunks(&first, &history(&server, &first)).is_empty());
        // The server has both deletions. The chunk is left to the request
        // of the file that is asked about last.
        sync(&mut r, &mut server);
        let mut ready = r.file_removals();
        ready.sort();
        let mut expected = [first.clone(), second.clone()];
        expected.sort();
        assert_eq!(ready, expected);
        assert!(r.file_removal_chunks(&first, &history(&server, &first)).is_empty());
        assert!(r.file_removal_chunks(&second, &history(&server, &second)).is_empty());
        r.file_removed(&first);
        assert_eq!(r.file_removal_chunks(&second, &history(&server, &second)), [chunk.as_str()]);
        r.file_removed(&second);
        assert!(r.file_removals().is_empty());

        // The second file's deletion loses to an edit made on another
        // device: it is back, readable, and its chunk is never named.
        let mut server = Server::default();
        let (mut r, first, second) = two_files(&mut server);
        let mut peer = Replica::new(key);
        sync(&mut peer, &mut server);
        r.delete_binned_file(&first, 2).unwrap();
        sync(&mut r, &mut server);
        let mut renamed = file(&shared, false);
        renamed.insert("name".into(), json!("kept"));
        peer.save_file(&second, renamed, 3).unwrap();
        sync(&mut peer, &mut server);
        r.delete_binned_file(&second, 4).unwrap();
        // The first file waits while the second's fate is open.
        assert!(r.file_removals().is_empty());
        sync(&mut r, &mut server);
        let survivor = r.get(&second).unwrap().content;
        assert_eq!(survivor.fields["name"], "kept");
        assert_eq!(chunks(&survivor.fields).collect::<Vec<_>>(), [chunk.as_str()]);
        assert_eq!(r.file_removals(), [first.as_str()]);
        assert!(r.file_removal_chunks(&first, &history(&server, &first)).is_empty());
        r.file_removed(&first);
        assert!(r.file_removals().is_empty());
    }

    // A file of many chunks: what an upload writes down before each of them
    // must not grow with the file. (The lifecycle itself, with a photo of
    // two chunks, is in `books::photos`.)
    #[test]
    fn a_long_upload_is_written_down_in_lists_of_a_bounded_size() {
        use crate::client::{Response, Session};
        let key = [1; 32];
        let mut r = Replica::new(key);
        let chunks: Vec<String> = (0..2 * UPLOAD_LIST + 3).map(|i| digest(&i.to_le_bytes())).collect();
        let mut sorted = chunks.clone();
        sorted.sort();
        let stored = |r: &mut Replica| -> Vec<(String, Option<String>)> {
            r.drain_persist().unwrap().into_iter().map(|op| (op.key, op.value)).collect()
        };

        let upload = r.begin_upload().unwrap();
        let (mut disk, mut longest) = (HashMap::new(), 0);
        for chunk in &chunks {
            r.upload_sends(&upload, chunk).unwrap();
            // Named twice, it is listed once.
            r.upload_sends(&upload, chunk).unwrap();
            // One record for a chunk, and no longer than a list is.
            let records = stored(&mut r);
            assert_eq!(records.len(), 1);
            for (name, value) in records {
                assert!(name.starts_with(&format!("removal:{upload}")));
                longest = longest.max(value.as_ref().unwrap().len());
                disk.insert(name, value.unwrap());
            }
            assert!(r.file_removals().is_empty(), "it is still under way");
        }
        assert_eq!(disk.len(), 3);
        // A digest is 64 characters, 67 in a list, and sealing adds a third.
        assert!(longest < UPLOAD_LIST * 100);

        // It stops: every list is asked about, and between them they name
        // every chunk once, whichever is asked about first.
        r.end_upload(&upload, false);
        let lists = r.file_removals();
        assert_eq!(lists.len(), 3);
        assert!(lists.iter().all(|list| is_upload(list) && upload_of(list) == upload));
        let session = Session {
            server: "https://s.example".into(),
            username: "me".into(),
            token: "t".into(),
            master_key: crypto::encode(&key),
        };
        let none = Response { status: 200, body: "{\"revisions\":[]}".into() };
        let done = Response { status: 204, body: String::new() };
        // A file that is not sent yet does not hold them up.
        let (other, _) = data(b"other");
        r.save_file("", file(&other, false), 1).unwrap();
        let mut named = Vec::new();
        for list in lists.iter().rev() {
            let requests = session.file_removal_requests(&mut r, list, &none).unwrap();
            assert_eq!(requests.len(), 1);
            assert!(requests[0].url.ends_with(&format!("/v1/items/{list}/objects/remove")));
            let asked: Value = serde_json::from_str(requests[0].body.as_ref().unwrap()).unwrap();
            named.extend(asked["digests"].as_array().unwrap().iter().map(|d| d.as_str().unwrap().to_owned()));
            assert_eq!(session.finish_file_removal(&mut r, list, std::slice::from_ref(&done)), Ok(true));
        }
        named.sort();
        assert_eq!(named, sorted);
        assert!(r.file_removals().is_empty());
        assert!(r.upload_sends(&upload, &chunks[0]).is_err(), "it is over");

        // The app was closed on it: what was stored says the same after.
        let mut reopened = Replica::load(key, disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        let lists = reopened.file_removals();
        assert_eq!(lists.len(), 3);
        let mut named: Vec<String> =
            lists.iter().flat_map(|list| reopened.removals().get(list).unwrap().clone()).collect();
        named.sort();
        assert_eq!(named, sorted);

        // One that ends with a file: every list is forgotten, also on disk.
        let mut r = Replica::new(key);
        let kept = r.begin_upload().unwrap();
        for chunk in &chunks {
            r.upload_sends(&kept, chunk).unwrap();
        }
        let before: Vec<String> = stored(&mut r).into_iter().map(|(name, _)| name).collect();
        assert_eq!(before.len(), 3);
        // Another upload goes on meanwhile, and is not touched.
        let running = r.begin_upload().unwrap();
        r.upload_sends(&running, &chunks[0]).unwrap();
        stored(&mut r);
        r.end_upload(&kept, true);
        let mut forgotten = stored(&mut r);
        forgotten.sort();
        let mut expected: Vec<(String, Option<String>)> = before.into_iter().map(|name| (name, None)).collect();
        expected.sort();
        assert_eq!(forgotten, expected);
        assert!(r.file_removals().is_empty());
        r.end_upload(&running, false);
        assert_eq!(r.file_removals(), std::slice::from_ref(&running));
    }

    // The iOS Files extension stores no copy of the account, only what its
    // uploads have sent. Started again, it has those records and what a
    // sync brings, and that is enough to tell what is left on the server.
    #[test]
    fn the_records_of_uploads_alone_say_what_to_remove_after_a_sync() {
        let key = [1; 32];
        let mut server = Server::default();
        let mut r = Replica::new(key);
        let (before, _) = data(b"before");
        r.save_file("", file(&before, false), 1).unwrap();
        sync(&mut r, &mut server);
        r.drain_persist().unwrap();

        // One upload stops. Another ends with a file the server takes, and
        // the program is stopped before it has forgotten that one's list.
        let lost = digest(b"lost");
        let stopped = r.begin_upload().unwrap();
        r.upload_sends(&stopped, &lost).unwrap();
        let (made, made_chunk) = data(b"made");
        let done = r.begin_upload().unwrap();
        r.upload_sends(&done, &made_chunk).unwrap();
        let records = r.drain_removals().unwrap();
        let mut names: Vec<&str> = records.iter().map(|op| op.key.as_str()).collect();
        names.sort();
        let mut expected = [format!("removal:{stopped}"), format!("removal:{done}")];
        expected.sort();
        assert_eq!(names, expected);
        assert!(r.drain_removals().unwrap().is_empty());
        r.save_file("", file(&made, false), 2).unwrap();
        // Nothing of the file itself is among them: that is `drain_persist`'s.
        assert!(r.drain_removals().unwrap().is_empty());
        assert_eq!(r.drain_persist().unwrap().len(), 1);
        sync(&mut r, &mut server);

        let stored = records.iter().filter_map(|op| Some((op.key.as_str(), op.value.as_deref()?)));
        let mut again = Replica::load(key, stored).unwrap();
        sync(&mut again, &mut server);
        let mut lists = again.file_removals();
        lists.sort();
        let mut both = [stopped.clone(), done.clone()];
        both.sort();
        assert_eq!(lists, both);
        // What the stopped one sent goes; what a file names stays.
        assert_eq!(again.file_removal_chunks(&stopped, &[]), [lost]);
        assert!(again.file_removal_chunks(&done, &[]).is_empty());
        again.file_removed(&stopped);
        again.file_removed(&done);
        let forgotten = again.drain_removals().unwrap();
        assert!(forgotten.len() == 2 && forgotten.iter().all(|op| op.value.is_none()));
    }

    // Two tabs of a browser on one account. The second read the records
    // while the first was sending two files, and then took over. Its copy
    // lists both uploads as ones that stopped. The first tab has made a
    // file of one meanwhile, which the second has never seen and the
    // server has not got yet, and has sent more of the other. What is
    // stored says so, read again once the first tab has stopped.
    #[test]
    fn a_copy_read_too_early_takes_the_lists_of_uploads_from_what_is_stored() {
        let key = [1; 32];
        let mut disk: BTreeMap<String, String> = BTreeMap::new();
        let store = |disk: &mut BTreeMap<String, String>, r: &mut Replica| {
            for op in r.drain_persist().unwrap() {
                match op.value {
                    Some(value) => disk.insert(op.key, value),
                    None => disk.remove(&op.key),
                };
            }
        };
        let mut first = Replica::new(key);
        let (made, made_chunk) = data(b"made");
        let kept = first.begin_upload().unwrap();
        first.upload_sends(&kept, &made_chunk).unwrap();
        let grown = first.begin_upload().unwrap();
        let (early, late) = (digest(b"early"), digest(b"late"));
        first.upload_sends(&grown, &early).unwrap();
        store(&mut disk, &mut first);

        let mut second = Replica::load(key, disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        first.save_file("", file(&made, false), 1).unwrap();
        first.end_upload(&kept, true);
        first.upload_sends(&grown, &late).unwrap();
        first.end_upload(&grown, false);
        store(&mut disk, &mut first);

        // As it read them, the second would have the file's chunk removed.
        let mut both = [kept.clone(), grown.clone()];
        both.sort();
        assert_eq!(second.file_removals(), both);
        assert_eq!(second.file_removal_chunks(&kept, &[]), [made_chunk]);
        // An upload of its own is under way, and stays as it is.
        let mine = second.begin_upload().unwrap();
        let own = digest(b"own");
        second.upload_sends(&mine, &own).unwrap();

        // A record that cannot be read changes nothing.
        let unread = [(format!("removal:{grown}"), "not a record".to_string())];
        assert!(second.adopt_uploads(unread.iter().map(|(k, v)| (k.as_str(), v.as_str()))).is_err());
        assert_eq!(second.file_removals(), both);

        second.adopt_uploads(disk.iter().map(|(k, v)| (k.as_str(), v.as_str()))).unwrap();
        assert_eq!(second.file_removals(), std::slice::from_ref(&grown));
        let mut left = [early, late];
        left.sort();
        assert_eq!(second.file_removal_chunks(&grown, &[]), left);
        second.end_upload(&mine, false);
        assert_eq!(second.file_removal_chunks(&mine, &[]), [own]);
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
