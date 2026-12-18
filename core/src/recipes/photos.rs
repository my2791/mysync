//! Photos of a recipe: the page it was read from, the dish as it came out.
//!
//! They are kept as a book's photos are ([`crate::books`]): the photo as
//! it was taken, sealed in chunks that the server keeps beside the items,
//! and an item that names the chunks and carries a small picture of the
//! photo for lists. A photo goes where its recipe goes: into the bin with
//! it, back out with it, and for good when the bin is emptied. Deleted on
//! its own it is gone at once.
//!
//! A photo says what it shows, a page or the dish: of a recipe's photos
//! the dish is what a list shows for it, unless the cook chose another.

use super::{Recipe, OF};
use crate::books::{picture, Cover, PHOTO_LIMIT, THUMB_LIMIT};
use crate::files::Manifest;
use crate::merge::Fields;
use crate::{Error, Replica, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) const PHOTO: &str = "recipephoto";
const THUMB: &str = "thumb";
const ROLE: &str = "role";

/// The kinds of picture a photo can be: pictures made of dots, as a book's are.
const KINDS: [&str; 7] =
    ["image/jpeg", "image/png", "image/webp", "image/gif", "image/heic", "image/heif", "image/avif"];

/// What a photo shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The dish, or anything else.
    #[default]
    Dish,
    /// The page or the card the recipe was read from.
    Page,
}

impl Role {
    pub fn named(name: &str) -> Role {
        if name == "page" {
            Role::Page
        } else {
            Role::Dish
        }
    }

    fn name(self) -> &'static str {
        match self {
            Role::Dish => "dish",
            Role::Page => "page",
        }
    }

    pub(super) fn of(fields: &Fields) -> Role {
        Role::named(fields.get(ROLE).and_then(Value::as_str).unwrap_or_default())
    }
}

/// A photo kept with a recipe. Its small picture and its chunks are asked
/// for by its id: a list of photos is asked for often.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Photo {
    pub id: String,
    /// The id of the recipe it belongs to.
    pub recipe: String,
    pub recipe_title: String,
    pub role: Role,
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
    /// Every photo, each with what its recipe is called; `shown` says
    /// whether a recipe's photos are wanted, given the recipe if it is there.
    fn recipe_photos_where(&self, shown: impl Fn(&str, Option<&Recipe>) -> bool) -> Vec<Photo> {
        let recipes: HashMap<String, Recipe> =
            self.every_recipe().into_iter().map(|recipe| (recipe.id.clone(), recipe)).collect();
        let mut photos = Vec::new();
        for (id, content, unsent) in self.live_items().filter(|(_, content, _)| content.kind == PHOTO) {
            let of = content.fields.get(OF).and_then(Value::as_str).unwrap_or_default();
            let recipe = recipes.get(of);
            let Some(data) = content.fields.get("data").filter(|_| shown(of, recipe)) else { continue };
            photos.push(Photo {
                id: id.into(),
                recipe: of.into(),
                recipe_title: recipe.map(|recipe| recipe.title.clone()).unwrap_or_default(),
                role: Role::of(&content.fields),
                mime: data.get("mime").and_then(Value::as_str).unwrap_or_default().into(),
                size: data.get("size").and_then(Value::as_u64).unwrap_or_default(),
                created_at: content.created_at,
                unsent,
            });
        }
        photos
    }

    /// The photos kept with a recipe, in the order they were added.
    pub fn recipe_photos_of(&self, recipe: &str) -> Vec<Photo> {
        let mut photos = self.recipe_photos_where(|of, _| of == recipe);
        photos.sort_by_cached_key(|photo| (photo.created_at, photo.id.clone()));
        photos
    }

    /// Every photo of a recipe that is not in the bin, the newest first.
    /// One whose recipe is gone shows nowhere: it goes once this device
    /// has seen the recipe's deletion ([`Replica::drop_lost_recipe_parts`]).
    pub fn recipe_photos(&self) -> Vec<Photo> {
        let mut photos = self.recipe_photos_where(|_, recipe| recipe.is_some_and(|recipe| recipe.trashed_at.is_none()));
        photos.sort_by_cached_key(|photo| (std::cmp::Reverse(photo.created_at), photo.id.clone()));
        photos
    }

    fn recipe_photo_fields(&self, id: &str) -> Result<&Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == PHOTO);
        item.map(|(_, content, _)| &content.fields).ok_or(Error::NotFound(id.into()))
    }

    /// The small picture of a photo.
    pub fn recipe_photo_thumb(&self, id: &str) -> Option<Cover> {
        let bytes = BASE64.decode(self.recipe_photo_fields(id).ok()?.get(THUMB).and_then(Value::as_str)?).ok()?;
        Some(Cover { mime: picture(&bytes)?, bytes })
    }

    /// Where the photo itself is: what [`crate::files::Manifest`] reads its
    /// chunks with. It holds the photo's key, and stays on the device.
    pub fn recipe_photo_manifest(&self, id: &str) -> Result<Value> {
        self.recipe_photo_fields(id)?.get("data").cloned().ok_or(Error::NotFound(id.into()))
    }

    /// Keeps a photo with a recipe. Its chunks are on the server already,
    /// as `manifest` names them; `thumb` is the small picture of it that
    /// the app made (`books::THUMB_SIDE`), a JPEG, PNG or WebP. Says which
    /// photo it is.
    pub fn add_recipe_photo(
        &mut self,
        recipe: &str,
        manifest: &Manifest,
        thumb: &[u8],
        role: Role,
        now: i64,
    ) -> Result<String> {
        self.recipe_fields(recipe)?;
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
        let fields = json!({ OF: recipe, "data": manifest, THUMB: BASE64.encode(thumb), ROLE: role.name() });
        self.create(PHOTO, fields.as_object().cloned().unwrap_or_default(), now)
    }

    /// Deletes a photo, for good: it does not go through the bin. What the
    /// server keeps of it goes once it has taken the deletion.
    pub fn delete_recipe_photo(&mut self, id: &str, now: i64) -> Result<()> {
        self.recipe_photo_fields(id)?;
        self.delete_for_good(id, now)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Typed;
    use super::*;
    use crate::replica::testing::MemoryServer;

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

    fn recipe(replica: &mut Replica, title: &str, now: i64) -> String {
        replica.save_recipe(None, &Typed { title: title.into(), ..Typed::default() }, now).unwrap()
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
    fn photos_are_kept_with_their_recipe() {
        let mut replica = Replica::new([7; 32]);
        let stew = recipe(&mut replica, "Stew", 1);
        let soup = recipe(&mut replica, "Soup", 2);
        let card = replica.add_recipe_photo(&stew, &taken(b"the card", "image/heic"), JPEG, Role::Page, 3).unwrap();
        let plate = replica.add_recipe_photo(&stew, &taken(b"the plate", "image/jpeg"), JPEG, Role::Dish, 4).unwrap();
        let bowl = replica.add_recipe_photo(&soup, &taken(b"a bowl", "image/png"), JPEG, Role::Dish, 5).unwrap();

        let ids = |photos: Vec<Photo>| photos.into_iter().map(|photo| photo.id).collect::<Vec<_>>();
        assert_eq!(ids(replica.recipe_photos_of(&stew)), [card.as_str(), plate.as_str()]);
        assert_eq!(ids(replica.recipe_photos()), [bowl.as_str(), plate.as_str(), card.as_str()]);
        let photo = &replica.recipe_photos_of(&stew)[0];
        assert_eq!((photo.mime.as_str(), photo.size, photo.role), ("image/heic", 8, Role::Page));
        assert_eq!(photo.recipe_title, "Stew");
        assert_eq!(replica.recipe_counts().photos, 3);

        // The dish is what is shown for a recipe, though the card came first.
        let shown = replica.recipe(&stew).unwrap();
        assert_eq!((shown.photos, shown.picture.as_str()), (2, plate.as_str()));
        // Unless another was chosen, and for as long as that one is there.
        replica.set_recipe_picture(&stew, &card, 6).unwrap();
        assert_eq!(replica.recipe(&stew).unwrap().picture, card);
        assert!(matches!(replica.set_recipe_picture(&stew, &bowl, 6), Err(Error::NotFound(_))));
        replica.delete_recipe_photo(&card, 7).unwrap();
        assert_eq!(replica.recipe(&stew).unwrap().picture, plate);

        // The small picture and the chunks are asked for by the photo's id.
        let thumb = replica.recipe_photo_thumb(&plate).unwrap();
        assert_eq!((thumb.mime, thumb.bytes.as_slice()), ("image/jpeg", JPEG));
        let manifest: Manifest = serde_json::from_value(replica.recipe_photo_manifest(&plate).unwrap()).unwrap();
        assert_eq!((manifest.size, manifest.chunks.len()), (9, 1));
        assert!(replica.recipe_photo_thumb(&stew).is_none());
        assert!(matches!(replica.recipe_photo_manifest("nothing"), Err(Error::NotFound(_))));

        // What is no photo is not kept, nor one of no recipe.
        let page = taken(b"a page", "image/jpeg");
        let svg = taken(b"<svg/>", "image/svg+xml");
        assert!(refused(replica.add_recipe_photo(&stew, &svg, JPEG, Role::Dish, 8)).contains("JPEG"));
        assert!(refused(replica.add_recipe_photo(&stew, &page, b"<svg/>", Role::Dish, 8)).contains("small picture"));
        assert!(matches!(replica.add_recipe_photo("nothing", &page, JPEG, Role::Dish, 8), Err(Error::NotFound(_))));
        // A book is no recipe, and its photos are not these.
        let book = replica.save_book(None, &crate::books::Typed { title: "Dune".into(), ..Default::default() }, 9);
        assert!(matches!(
            replica.add_recipe_photo(&book.unwrap(), &page, JPEG, Role::Dish, 9),
            Err(Error::NotFound(_))
        ));
        assert_eq!(replica.book_photos().len(), 0);
    }

    #[test]
    fn photos_go_where_their_recipe_goes() {
        let mut server = MemoryServer::default();
        let mut replica = Replica::new([7; 32]);
        let stew = recipe(&mut replica, "Stew", 1);
        let photo = replica.add_recipe_photo(&stew, &taken(b"the plate", "image/jpeg"), JPEG, Role::Dish, 2).unwrap();
        sync(&mut replica, &mut server);

        // In the bin with it, and back out with it.
        replica.trash_recipe(&stew, 3).unwrap();
        assert!(replica.recipe_photos().is_empty());
        assert_eq!(replica.recipe_photos_of(&stew).len(), 1);
        replica.restore_recipe(&stew, 4).unwrap();
        assert_eq!(replica.recipe_photos().len(), 1);

        // For good when the bin is emptied, and its chunks are then to be removed.
        replica.trash_recipe(&stew, 5).unwrap();
        assert_eq!(replica.empty_recipe_bin(6).unwrap(), 1);
        assert!(replica.recipe_photo_manifest(&photo).is_err());
        sync(&mut replica, &mut server);
        assert_eq!(replica.file_removals(), [photo]);
    }

    #[test]
    fn a_photo_added_to_a_recipe_deleted_elsewhere_goes_once_that_is_seen() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        let stew = recipe(&mut phone, "Stew", 1);
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);

        // The laptop empties the bin while the phone adds a photo.
        laptop.trash_recipe(&stew, 2).unwrap();
        laptop.empty_recipe_bin(3).unwrap();
        sync(&mut laptop, &mut server);
        let photo = phone.add_recipe_photo(&stew, &taken(b"the plate", "image/jpeg"), JPEG, Role::Dish, 4).unwrap();
        // Nothing is seen yet: the photo stays.
        assert_eq!(phone.drop_lost_recipe_parts(5).unwrap(), 0);
        sync(&mut phone, &mut server);
        assert!(phone.recipe(&stew).is_none());
        assert_eq!(phone.drop_lost_recipe_parts(6).unwrap(), 1);
        assert!(phone.recipe_photo_manifest(&photo).is_err());
    }
}
