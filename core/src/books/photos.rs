//! Photos of a book: a page, a dedication, the shelf it stood on.
//!
//! A photo is kept as it was taken, and that is too much for an item:
//! every device of the account keeps every item. So its bytes are sealed
//! in chunks that the server keeps beside the items, as a file's are
//! ([`crate::files`]), and a device fetches them only when the photo is
//! looked at. The item names the chunks and carries a small picture of the
//! photo, so that a grid of them shows at once, offline too.
//!
//! A photo is never changed, only added and deleted. It goes where its
//! book goes: into the bin with it, back out with it, and for good when
//! the bin is emptied. Deleted on its own it is gone at once: the server
//! is then told which chunks it can remove, the way a file's are
//! ([`Replica::file_removals`]).

use super::{picture, Cover, BASE64, OF};
use crate::files::Manifest;
use crate::{Error, Replica, Result};
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) const PHOTO: &str = "bookphoto";
const THUMB: &str = "thumb";

/// The most a photo may weigh.
pub const PHOTO_LIMIT: u64 = 64 * 1024 * 1024;
/// The most the small picture of a photo may weigh: every device keeps
/// every one of them.
pub const THUMB_LIMIT: usize = 48 * 1024;
/// The longer side of that small picture as the apps make it, in pixels.
pub const THUMB_SIDE: u32 = 320;

/// The kinds of picture a photo can be. All of them are pictures made of
/// dots: one that can carry a script (SVG) is none.
const KINDS: [&str; 7] =
    ["image/jpeg", "image/png", "image/webp", "image/gif", "image/heic", "image/heif", "image/avif"];

/// A photo kept with a book. Its small picture and its chunks are asked
/// for by its id: a list of photos is asked for often.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Photo {
    pub id: String,
    /// The id of the book it belongs to.
    pub book: String,
    pub book_title: String,
    /// "image/jpeg", "image/heic": what the photo is, as it was taken.
    pub mime: String,
    /// How much it weighs, in bytes.
    pub size: u64,
    /// When it was added.
    pub created_at: i64,
    /// Not yet on the server.
    pub unsent: bool,
}

impl Replica {
    /// Every photo, each with what its book is called; `shown` says
    /// whether a book's photos are wanted, given the book if it is there.
    fn photos_where(&self, shown: impl Fn(&str, Option<&super::Book>) -> bool) -> Vec<Photo> {
        let books: HashMap<String, super::Book> =
            self.every_book().into_iter().map(|book| (book.id.clone(), book)).collect();
        let mut photos = Vec::new();
        for (id, content, unsent) in self.live_items().filter(|(_, content, _)| content.kind == PHOTO) {
            let of = content.fields.get(OF).and_then(Value::as_str).unwrap_or_default();
            let book = books.get(of);
            let Some(data) = content.fields.get("data").filter(|_| shown(of, book)) else { continue };
            photos.push(Photo {
                id: id.into(),
                book: of.into(),
                book_title: book.map(|book| book.title.clone()).unwrap_or_default(),
                mime: data.get("mime").and_then(Value::as_str).unwrap_or_default().into(),
                size: data.get("size").and_then(Value::as_u64).unwrap_or_default(),
                created_at: content.created_at,
                unsent,
            });
        }
        photos
    }

    /// The photos kept with a book, in the order they were added.
    pub fn photos_of(&self, book: &str) -> Vec<Photo> {
        let mut photos = self.photos_where(|of, _| of == book);
        photos.sort_by_cached_key(|photo| (photo.created_at, photo.id.clone()));
        photos
    }

    /// Every photo of a book that is not in the bin, the newest first.
    /// One whose book is gone, deleted for good on another device while
    /// the photo was added on this one, shows nowhere, as its cover does
    /// not: it goes once this device has seen the book's deletion
    /// ([`Replica::drop_lost_book_parts`]).
    pub fn book_photos(&self) -> Vec<Photo> {
        let mut photos = self.photos_where(|_, book| book.is_some_and(|book| book.trashed_at.is_none()));
        photos.sort_by_cached_key(|photo| (std::cmp::Reverse(photo.created_at), photo.id.clone()));
        photos
    }

    fn photo_fields(&self, id: &str) -> Result<&crate::merge::Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == PHOTO);
        item.map(|(_, content, _)| &content.fields).ok_or(Error::NotFound(id.into()))
    }

    /// The small picture of a photo.
    pub fn book_photo_thumb(&self, id: &str) -> Option<Cover> {
        let bytes = BASE64.decode(self.photo_fields(id).ok()?.get(THUMB).and_then(Value::as_str)?).ok()?;
        Some(Cover { mime: picture(&bytes)?, bytes })
    }

    /// Where the photo itself is: what [`crate::files::Manifest`] reads its
    /// chunks with. It holds the photo's key, and stays on the device.
    pub fn book_photo_manifest(&self, id: &str) -> Result<Value> {
        self.photo_fields(id)?.get("data").cloned().ok_or(Error::NotFound(id.into()))
    }

    /// Keeps a photo with a book. Its chunks are on the server already, as
    /// `manifest` names them; `thumb` is the small picture of it that the
    /// app made (`THUMB_SIDE`), a JPEG, PNG or WebP. Says which photo it is.
    pub fn add_book_photo(&mut self, book: &str, manifest: &Manifest, thumb: &[u8], now: i64) -> Result<String> {
        self.book_fields(book)?;
        manifest.validate()?;
        if manifest.size == 0 || !KINDS.contains(&manifest.mime.as_str()) {
            return Err(Error::Refused("a photo is a JPEG, PNG, WebP, GIF, HEIC or AVIF picture".into()));
        }
        if manifest.size > PHOTO_LIMIT {
            return Err(Error::Refused(format!("a photo takes {} MB at most", PHOTO_LIMIT / 1024 / 1024)));
        }
        if picture(thumb).is_none() || thumb.len() > THUMB_LIMIT {
            let limit = THUMB_LIMIT / 1024;
            return Err(Error::Refused(format!("a photo needs a small picture of it, of {limit} KB at most")));
        }
        let fields = json!({ OF: book, "data": manifest, THUMB: BASE64.encode(thumb) });
        self.create(PHOTO, fields.as_object().cloned().unwrap_or_default(), now)
    }

    /// Deletes a photo, for good: it does not go through the bin. What the
    /// server keeps of it goes once it has taken the deletion.
    pub fn delete_book_photo(&mut self, id: &str, now: i64) -> Result<()> {
        self.photo_fields(id)?;
        self.delete_for_good(id, now)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Typed;
    use super::*;
    use crate::replica::testing::MemoryServer;

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

    fn book(replica: &mut Replica, title: &str, now: i64) -> String {
        replica.save_book(None, &Typed { title: title.into(), ..Typed::default() }, now).unwrap()
    }

    /// A photo's manifest as an app hands it over, its chunks sent.
    fn taken(bytes: &[u8], mime: &str) -> Manifest {
        let mut manifest = Manifest::new(bytes.len() as u64, mime.into()).unwrap();
        for chunk in bytes.chunks(crate::files::CHUNK) {
            manifest.push(chunk).unwrap();
        }
        manifest
    }

    fn sync(replica: &mut Replica, server: &mut MemoryServer) {
        loop {
            let request = replica.begin_sync().unwrap();
            if !replica.finish_sync(&server.sync(&request)).unwrap().more {
                return;
            }
        }
    }

    fn refused<T: std::fmt::Debug>(result: Result<T>) -> String {
        match result {
            Err(Error::Refused(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn photos_are_kept_with_their_book() {
        let mut replica = Replica::new([7; 32]);
        let dune = book(&mut replica, "Dune", 1);
        let emma = book(&mut replica, "Emma", 2);
        let first = replica.add_book_photo(&dune, &taken(b"a page", "image/jpeg"), JPEG, 3).unwrap();
        let second = replica.add_book_photo(&dune, &taken(b"the spine", "image/heic"), JPEG, 4).unwrap();
        let third = replica.add_book_photo(&emma, &taken(b"a dedication", "image/png"), JPEG, 5).unwrap();

        let ids = |photos: Vec<Photo>| photos.into_iter().map(|photo| photo.id).collect::<Vec<_>>();
        assert_eq!(ids(replica.photos_of(&dune)), [first.as_str(), second.as_str()]);
        assert_eq!(ids(replica.book_photos()), [third.as_str(), second.as_str(), first.as_str()]);
        let photo = &replica.photos_of(&dune)[1];
        assert_eq!((photo.mime.as_str(), photo.size, photo.book_title.as_str()), ("image/heic", 9, "Dune"));
        assert_eq!((replica.book(&dune).unwrap().photos, replica.book(&emma).unwrap().photos), (2, 1));
        assert_eq!(replica.book_counts().photos, 3);

        // The small picture and the chunks are asked for by the photo's id.
        let thumb = replica.book_photo_thumb(&first).unwrap();
        assert_eq!((thumb.mime, thumb.bytes.as_slice()), ("image/jpeg", JPEG));
        let manifest: Manifest = serde_json::from_value(replica.book_photo_manifest(&first).unwrap()).unwrap();
        assert_eq!((manifest.size, manifest.chunks.len()), (6, 1));
        assert!(replica.book_photo_thumb(&dune).is_none());
        assert!(matches!(replica.book_photo_manifest("nothing"), Err(Error::NotFound(_))));

        // What is no photo is not kept.
        let page = taken(b"a page", "image/jpeg");
        assert!(refused(replica.add_book_photo(&dune, &taken(b"<svg/>", "image/svg+xml"), JPEG, 6)).contains("JPEG"));
        assert!(refused(replica.add_book_photo(&dune, &taken(b"", "image/jpeg"), JPEG, 6)).contains("JPEG"));
        assert!(refused(replica.add_book_photo(&dune, &page, b"<svg/>", 6)).contains("small picture"));
        assert!(
            refused(replica.add_book_photo(&dune, &page, &[JPEG, &vec![0; THUMB_LIMIT]].concat(), 6)).contains("48 KB")
        );
        let heavy = Manifest::new(PHOTO_LIMIT + 1, "image/jpeg".into()).unwrap();
        assert!(replica.add_book_photo(&dune, &heavy, JPEG, 6).is_err(), "its chunks are not all there");
        assert!(matches!(replica.add_book_photo("nothing", &page, JPEG, 6), Err(Error::NotFound(_))));
        assert!(matches!(replica.add_book_photo(&first, &page, JPEG, 6), Err(Error::NotFound(_))));

        // A photo is not a file, and the files app does not list it.
        assert!(replica.files().is_empty());

        // In the bin with its book a photo shows only there, and is counted with no shelf.
        replica.trash_book(&dune, 7).unwrap();
        assert_eq!(ids(replica.book_photos()), [third.as_str()]);
        assert_eq!(replica.photos_of(&dune).len(), 2);
        assert_eq!(replica.book_counts().photos, 1);
        replica.restore_book(&dune, 8).unwrap();
        assert_eq!(replica.book_photos().len(), 3);
    }

    #[test]
    fn what_the_server_keeps_of_a_photo_goes_when_the_photo_does() {
        let mut server = MemoryServer::default();
        let mut replica = Replica::new([7; 32]);
        let dune = book(&mut replica, "Dune", 1);
        let emma = book(&mut replica, "Emma", 2);
        let page = taken(b"a page", "image/jpeg");
        let spine = taken(b"the spine", "image/jpeg");
        let kept = taken(b"a dedication", "image/jpeg");
        let first = replica.add_book_photo(&dune, &page, JPEG, 3).unwrap();
        let second = replica.add_book_photo(&dune, &spine, JPEG, 4).unwrap();
        replica.add_book_photo(&emma, &kept, JPEG, 5).unwrap();
        sync(&mut replica, &mut server);

        // Deleted on its own: nothing can be asked of the server before it has the deletion.
        replica.delete_book_photo(&first, 6).unwrap();
        assert!(matches!(replica.delete_book_photo(&first, 6), Err(Error::NotFound(_))));
        assert!(matches!(replica.delete_book_photo(&dune, 6), Err(Error::NotFound(_))));
        assert_eq!(replica.book(&dune).unwrap().photos, 1);
        assert!(replica.file_removals().is_empty());
        sync(&mut replica, &mut server);
        assert_eq!(replica.file_removals(), std::slice::from_ref(&first));
        assert_eq!(replica.file_removal_chunks(&first, &[]), page.chunks);
        replica.file_removed(&first);

        // With its book, when the bin is emptied; the other book's photo stays.
        replica.trash_book(&dune, 7).unwrap();
        assert_eq!(replica.empty_book_bin(8).unwrap(), 1);
        sync(&mut replica, &mut server);
        assert_eq!(replica.file_removals(), std::slice::from_ref(&second));
        assert_eq!(replica.file_removal_chunks(&second, &[]), spine.chunks);
        replica.file_removed(&second);
        assert!(replica.file_removals().is_empty());
        assert_eq!(replica.book_photos().len(), 1);
    }

    #[test]
    fn a_photo_added_to_a_book_deleted_elsewhere_goes_once_that_is_seen() {
        let mut server = MemoryServer::default();
        let (mut a, mut b) = (Replica::new([7; 32]), Replica::new([7; 32]));
        let id = book(&mut a, "Dune", 1);
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        a.trash_book(&id, 2).unwrap();
        a.empty_book_bin(3).unwrap();
        let page = taken(b"a page", "image/jpeg");
        let photo = b.add_book_photo(&id, &page, JPEG, 4).unwrap();
        // Until it has synced the book is there, as far as this device knows.
        assert_eq!((b.drop_lost_book_parts(4).unwrap(), b.photos_of(&id).len()), (0, 1));
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        for replica in [&a, &b] {
            assert!(replica.book(&id).is_none() && replica.book_photos().is_empty());
        }
        // The device that added it was handed the book's deletion: the
        // photo shows nowhere, and it has the server remove its chunks.
        assert_eq!(b.drop_lost_book_parts(5).unwrap(), 1);
        assert!(b.file_removals().is_empty(), "the server has not taken the deletion yet");
        sync(&mut b, &mut server);
        assert_eq!(b.file_removals(), std::slice::from_ref(&photo));
        assert_eq!(b.file_removal_chunks(&photo, &[]), page.chunks);
    }

    #[test]
    fn a_photo_stays_while_its_book_is_not_fetched_yet() {
        let mut server = MemoryServer::default();
        let mut a = Replica::new([7; 32]);
        let (kept, binned) = (book(&mut a, "Dune", 1), book(&mut a, "Emma", 2));
        sync(&mut a, &mut server);
        let photo = a.add_book_photo(&kept, &taken(b"a page", "image/jpeg"), JPEG, 3).unwrap();
        a.set_book_cover(&kept, JPEG, 3).unwrap();
        a.trash_book(&binned, 4).unwrap();
        sync(&mut a, &mut server);
        // Changed after that: the server hands the book out after its photo.
        a.rate_book(&kept, Some(super::super::Stars::of(4.0)), 5).unwrap();
        sync(&mut a, &mut server);

        // A device that has just signed in, and got the first page only:
        // the photo, the cover and the book in the bin. The photo's book
        // is not here yet, which is no sign that it was deleted.
        let mut b = Replica::new([7; 32]);
        server.page = 3;
        let request = b.begin_sync().unwrap();
        assert!(b.finish_sync(&server.sync(&request)).unwrap().more);
        assert!(b.book(&kept).is_none() && b.book_bin().len() == 1);
        assert_eq!(b.live_items().filter(|(_, content, _)| content.kind == PHOTO).count(), 1);
        assert_eq!(b.empty_book_bin(6).unwrap(), 1);
        assert_eq!(b.drop_lost_book_parts(6).unwrap(), 0);
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        assert_eq!(b.drop_lost_book_parts(7).unwrap(), 0);
        for replica in [&mut a, &mut b] {
            assert!(replica.book(&binned).is_none());
            let photos = replica.photos_of(&kept);
            assert_eq!((photos.len(), photos[0].id.as_str()), (1, photo.as_str()));
            assert!(replica.book_cover(&kept).is_some());
            assert!(replica.file_removals().is_empty());
        }
    }

    #[test]
    fn an_upload_that_stops_leaves_its_chunks_to_be_removed() {
        let mut server = MemoryServer::default();
        let mut replica = Replica::new([7; 32]);
        let id = book(&mut replica, "Dune", 1);
        sync(&mut replica, &mut server);
        let page = taken(&vec![7; crate::files::CHUNK + 1], "image/jpeg");
        assert_eq!(page.chunks.len(), 2);

        // The second chunk is refused: the server is full. The first is there.
        let stopped = replica.begin_upload().unwrap();
        replica.upload_sends(&stopped, &page.chunks[0]).unwrap();
        replica.upload_sends(&stopped, &page.chunks[1]).unwrap();
        assert!(replica.upload_sends(&stopped, "not a chunk").is_err());
        assert!(replica.file_removals().is_empty(), "it is still under way");
        replica.end_upload(&stopped, false);
        assert_eq!(replica.file_removals(), std::slice::from_ref(&stopped));
        assert_eq!(replica.file_removal_chunks(&stopped, &[]), sorted(&page.chunks));
        // That is kept: the app may be closed before the server is asked.
        let kept = replica.drain_persist().unwrap();
        assert!(kept.iter().any(|op| op.key == format!("removal:{stopped}") && op.value.is_some()));
        replica.file_removed(&stopped);
        assert!(replica.upload_sends(&stopped, &page.chunks[0]).is_err(), "it is over");

        // One that ends with a photo has nothing to remove.
        let done = replica.begin_upload().unwrap();
        for chunk in &page.chunks {
            replica.upload_sends(&done, chunk).unwrap();
        }
        let photo = replica.add_book_photo(&id, &page, JPEG, 2).unwrap();
        replica.end_upload(&done, true);
        sync(&mut replica, &mut server);
        assert!(replica.file_removals().is_empty());

        // One that the app was closed on: the list was stored, and after
        // that the upload is not known as under way any more.
        let closed = replica.begin_upload().unwrap();
        let other = taken(b"another page", "image/png");
        replica.upload_sends(&closed, &other.chunks[0]).unwrap();
        let records = replica.drain_persist().unwrap();
        let stored = records.iter().filter_map(|op| Some((op.key.as_str(), op.value.as_deref()?)));
        let mut reopened = Replica::load([7; 32], stored).unwrap();
        assert_eq!(reopened.file_removals(), std::slice::from_ref(&closed));
        assert_eq!(reopened.file_removal_chunks(&closed, &[]), other.chunks);

        // And one that was closed on after the photo was kept: what a
        // photo uses is never removed, whatever a list says.
        replica.add_book_photo(&id, &other, JPEG, 3).unwrap();
        replica.end_upload(&closed, false);
        sync(&mut replica, &mut server);
        assert_eq!(replica.file_removals(), std::slice::from_ref(&closed));
        assert!(replica.file_removal_chunks(&closed, &[]).is_empty());
        assert_eq!(replica.photos_of(&id)[0].id, photo);
    }

    #[test]
    fn a_stopped_upload_is_removed_while_another_photo_waits_to_sync() {
        use crate::client::{Response, Session};
        let mut server = MemoryServer::default();
        let mut replica = Replica::new([7; 32]);
        let id = book(&mut replica, "Dune", 1);
        sync(&mut replica, &mut server);
        // One photo is kept and not sent yet: the server has its chunks, and not its entry.
        let first = taken(b"a page", "image/jpeg");
        let photo = replica.add_book_photo(&id, &first, JPEG, 2).unwrap();
        // The next upload stops after a chunk: the server is full.
        let second = taken(b"another page", "image/png");
        let stopped = replica.begin_upload().unwrap();
        replica.upload_sends(&stopped, &second.chunks[0]).unwrap();
        replica.end_upload(&stopped, false);

        // That chunk does not wait for the first photo to sync: it may be
        // what leaves the server no room to take the photo's entry.
        assert!(replica.unsent() > 0);
        assert_eq!(replica.file_removals(), std::slice::from_ref(&stopped));
        let session = Session {
            server: "https://s.example".into(),
            username: "me".into(),
            token: "t".into(),
            master_key: crate::crypto::encode(&[7; 32]),
        };
        let none = Response { status: 200, body: "{\"revisions\":[]}".into() };
        let requests = session.file_removal_requests(&mut replica, &stopped, &none).unwrap();
        assert_eq!(requests.len(), 1);
        let asked = requests[0].body.clone().unwrap_or_default();
        assert!(asked.contains(&second.chunks[0]) && !asked.contains(&first.chunks[0]));
        let done = Response { status: 204, body: String::new() };
        assert_eq!(session.finish_file_removal(&mut replica, &stopped, &[done]), Ok(true));
        assert!(replica.file_removals().is_empty());

        // A photo that is deleted for good while another is not sent yet
        // waits as before: only what an upload left behind goes ahead.
        sync(&mut replica, &mut server);
        let third = replica.add_book_photo(&id, &second, JPEG, 3).unwrap();
        replica.delete_book_photo(&photo, 4).unwrap();
        let gone = Response { status: 200, body: "{\"revisions\":[]}".into() };
        assert!(replica.file_removals().is_empty());
        assert!(session.file_removal_requests(&mut replica, &photo, &gone).unwrap().is_empty());
        sync(&mut replica, &mut server);
        assert_eq!(replica.file_removals(), std::slice::from_ref(&photo));
        assert_eq!(replica.photos_of(&id)[0].id, third);
    }

    fn sorted(chunks: &[String]) -> Vec<String> {
        let mut chunks = chunks.to_vec();
        chunks.sort();
        chunks
    }
}
