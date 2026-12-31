//! Opt-in Open Library searches for imported books. The apps pace requests,
//! shrink the pictures and save each success through the usual sync path.

use super::{goodreads::SOURCE, isbn_checks, isbn_of, BOOK, COVER, COVERS, OF, OPEN_LIBRARY, TRASHED};
use crate::client::percent_encode;
use crate::{Error, Replica, Result};
use serde_json::Value;
use std::collections::HashSet;

struct Search {
    isbn: String,
    title: String,
    author: String,
}

fn words(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl Search {
    fn url(&self, by_title: bool) -> Option<String> {
        let query = if by_title {
            if self.title.is_empty() || self.author.is_empty() {
                return None;
            }
            format!("title={}&author={}", percent_encode(&self.title), percent_encode(&self.author))
        } else {
            let isbn = isbn_of(&self.isbn).filter(|s| isbn_checks(s))?;
            format!("q=isbn:{isbn}")
        };
        Some(format!(
            "{OPEN_LIBRARY}/search.json?{query}&limit=5&fields=key,title,author_name,cover_i,editions,editions.cover_i"
        ))
    }

    fn matches(&self, doc: &Value) -> bool {
        doc["title"].as_str().is_some_and(|title| words(title) == words(&self.title))
            && doc["author_name"].as_array().is_some_and(|names| {
                names.iter().filter_map(Value::as_str).any(|name| words(name) == words(&self.author))
            })
    }
}

impl Replica {
    /// Books marked by either version of the Goodreads importer.
    pub fn missing_imported_covers(&self) -> Vec<String> {
        let covered: HashSet<_> = self
            .live_items()
            .filter(|(_, c, _)| c.kind == COVER)
            .filter_map(|(_, c, _)| c.fields.get(OF)?.as_str())
            .collect();
        self.live_items()
            .filter(|(id, c, _)| {
                c.kind == BOOK
                    && c.fields.contains_key(SOURCE)
                    && !c.fields.contains_key(TRASHED)
                    && !covered.contains(id)
            })
            .map(|(id, _, _)| id.to_owned())
            .collect()
    }

    fn cover_search(&self, id: &str) -> Option<Search> {
        let fields = self.book_fields(id).ok()?;
        if !fields.contains_key(SOURCE) || fields.contains_key(TRASHED) || !self.covers_of(id).is_empty() {
            return None;
        }
        let title = fields.get("title")?.as_str()?;
        // Goodreads often appends a series and volume, e.g. "Emma (Classics, #1)".
        let title = title
            .rsplit_once(" (")
            .filter(|(_, suffix)| suffix.contains('#') && suffix.ends_with(')'))
            .map_or(title, |(name, _)| name);
        Some(Search {
            isbn: fields.get("isbn").and_then(Value::as_str).unwrap_or_default().into(),
            title: title.into(),
            author: fields.get("authors").and_then(|a| a.get(0)?.as_str()).unwrap_or_default().into(),
        })
    }

    /// Ask for the edition first. If it has no cover, try title and author.
    pub fn imported_cover_query(&self, id: &str, by_title: bool) -> Option<String> {
        self.cover_search(id)?.url(by_title)
    }

    /// Only a numeric cover ID is used, never a URL supplied by a search result.
    pub fn imported_cover_url(&self, id: &str, query: &str, body: &str) -> Result<Option<String>> {
        let Some(search) = self.cover_search(id) else { return Ok(None) };
        let by_title = search.url(true).as_deref() == Some(query);
        if !by_title && search.url(false).as_deref() != Some(query) {
            return Ok(None);
        }
        let unreadable = || Error::Refused("Open Library’s answer could not be read.".into());
        let response: Value = serde_json::from_str(body).map_err(|_| unreadable())?;
        let docs = response["docs"].as_array().ok_or_else(unreadable)?;
        for doc in docs {
            if by_title && !search.matches(doc) {
                continue;
            }
            let cover =
                doc.pointer("/editions/docs/0/cover_i").and_then(Value::as_u64).or_else(|| doc["cover_i"].as_u64());
            if let Some(cover) = cover.filter(|n| *n > 0) {
                return Ok(Some(format!("{COVERS}b/id/{cover}-L.jpg?default=false")));
            }
        }
        Ok(None)
    }

    /// The book may have been edited, deleted or given a cover while the request was in flight.
    pub fn save_imported_cover(&mut self, id: &str, query: &str, picture: &[u8], now: i64) -> Result<bool> {
        let Some(search) = self.cover_search(id) else { return Ok(false) };
        if ![false, true].iter().any(|&by_title| search.url(by_title).as_deref() == Some(query)) {
            return Ok(false);
        }
        self.set_book_cover(id, picture, now)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::books::{read_books, Typed};

    const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];

    #[test]
    fn old_imports_are_found_but_manual_books_and_the_bin_are_left_alone() {
        let mut replica = Replica::new([4; 32]);
        // The original importer wrote the Goodreads ID alongside the book fields.
        let fields = serde_json::json!({"title": "A & B (Series, #1)", "authors": ["A. Person"],
            "goodreadsId": "733", "notes": "Private", "isbn": "9780802112460"});
        let id = replica.create(BOOK, fields.as_object().unwrap().clone(), 1).unwrap();
        let manual = replica.save_book(None, &Typed { title: "Manual".into(), ..Typed::default() }, 2).unwrap();
        assert_eq!(replica.missing_imported_covers(), std::slice::from_ref(&id));
        assert!(replica.imported_cover_query(&manual, true).is_none());

        let isbn = replica.imported_cover_query(&id, false).unwrap();
        assert!(isbn.starts_with("https://openlibrary.org/search.json?q=isbn:9780802112460&"));
        let answer = r#"{"docs":[{"cover_i":5,"editions":{"docs":[{"cover_i":6}]}}]}"#;
        assert_eq!(
            replica.imported_cover_url(&id, &isbn, answer).unwrap().unwrap(),
            "https://covers.openlibrary.org/b/id/6-L.jpg?default=false"
        );
        assert!(replica.imported_cover_url(&id, &isbn, r#"{"docs":[]}"#).unwrap().is_none());
        let names = replica.imported_cover_query(&id, true).unwrap();
        assert!(names.contains("title=A%20%26%20B&author=A.%20Person&"));
        assert!(!names.contains("Private") && !names.contains("733"));
        let results = r#"{"docs":[{"title":"A & B","author_name":["Someone else"],"cover_i":1},
            {"title":"A & B","author_name":["A Person"],"cover_i":7}]}"#;
        assert_eq!(
            replica.imported_cover_url(&id, &names, results).unwrap().unwrap(),
            "https://covers.openlibrary.org/b/id/7-L.jpg?default=false"
        );
        assert!(replica.imported_cover_url(&id, &names, "invalid").is_err());
        replica.trash_book(&id, 3).unwrap();
        assert!(replica.missing_imported_covers().is_empty());
        assert!(!replica.save_imported_cover(&id, &isbn, JPEG, 4).unwrap());
    }

    #[test]
    fn only_fill_missing_covers_and_recheck_after_the_download() {
        let mut replica = Replica::new([4; 32]);
        let csv = read_books(b"Title,Author\nBook,Author").unwrap();
        let ids = replica.import_book_ids(&csv, 1).unwrap();
        assert_eq!(replica.missing_imported_covers(), ids);
        assert!(replica.import_book_ids(&csv, 2).unwrap().is_empty());
        let id = &ids[0];
        assert!(replica.imported_cover_query(id, false).is_none());
        let query = replica.imported_cover_query(id, true).unwrap();
        let mut edit = replica.book(id).unwrap().typed();
        edit.title = "Edited".into();
        replica.save_book(Some(id), &edit, 3).unwrap();
        assert!(!replica.save_imported_cover(id, &query, JPEG, 4).unwrap());
        let query = replica.imported_cover_query(id, true).unwrap();
        assert!(replica.save_imported_cover(id, &query, JPEG, 5).unwrap());
        assert!(replica.missing_imported_covers().is_empty());
        assert!(replica.imported_cover_query(id, true).is_none());
        assert!(!replica.save_imported_cover(id, &query, b"other", 6).unwrap());
        assert_eq!(replica.book_cover(id).unwrap().bytes, JPEG);
        assert_eq!(replica.book(id).unwrap().typed(), edit);
    }
}
