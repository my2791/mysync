//! Books: what is to be read, what is being read and what has been read.
//!
//! A book, a quote out of one and a book's cover are encrypted items like a
//! note, each of its own kind, so the other apps never see one. What a book
//! is, where it stands and what two devices reading in it at once come to
//! are decided here, once.
//!
//! Where a book stands is not stored: it is worked out from its readings.
//! A book holds one reading for every time it was read, each with the day
//! it was started and the day it was finished. A book with a reading under
//! way is being read; one with a finished reading and none under way has
//! been read; any other is still to be read. Readings are a list, and lists
//! merge entry by entry: started on one device and tagged on another, a
//! book is both after a sync.
//!
//! A quote is an item of its own that names its book, so that one written
//! down on the phone and one on the laptop are both there. A cover is an
//! item of its own too: it is large beside a book, and a book that is
//! edited a hundred times should not be stored a hundred times with its
//! picture.
//!
//! A book can be looked up by its ISBN or its title: the core writes the
//! question for Open Library and reads the answer, and the app carries
//! both. Nothing is looked up unless the user asks, individually or for missing covers.
//!
//! A day is written `2026-03-31`. The core has no clock and no time zone:
//! the app says what today is where the user is.

use crate::client::{self, Request, Response};
use crate::merge::Fields;
use crate::notes::{clean_tag, TRASHED};
use crate::replica::Content;
use crate::repos::failure;
use crate::tasks::is_day;
use crate::{Error, Replica, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

pub mod genres;
mod goodreads;
mod import_covers;
mod photos;
mod search;

pub use goodreads::{read_books, BookFile};
pub use photos::{Photo, PHOTO_LIMIT, THUMB_LIMIT, THUMB_SIDE};
pub use search::{Field, GenreCount, Listing, Query, SavedView, Sort, TypedView, QUERY_DEPTH};

const BOOK: &str = "book";
const QUOTE: &str = "quote";
const COVER: &str = "cover";
const READINGS: &str = "readings";
/// The page a book that is being read has been read to.
const PAGE: &str = "page";
const LANGUAGE: &str = "language";
const GENRES: &str = "genres";
/// The longest a language's name may be.
const LANGUAGE_LENGTH: usize = 60;
/// On a quote and on a cover: the id of the book it belongs to.
const OF: &str = "book";

/// The most a cover may weigh. The apps make a picture small before they
/// hand it over: a cover is shown small, and every device of the account
/// keeps every cover.
pub const COVER_LIMIT: usize = 120 * 1024;
/// The longer side of a cover as the apps store it, in pixels.
pub const COVER_SIDE: u32 = 480;

/// Whether an item of this kind is the books app's.
pub(crate) fn is_theirs(kind: &str) -> bool {
    kind == BOOK || kind == QUOTE || kind == COVER || kind == photos::PHOTO || kind == search::VIEW
}

/// Whether an item of this kind keeps data in chunks on the server, as a
/// file does: a photo of a book.
pub(crate) fn holds_data(kind: &str) -> bool {
    kind == photos::PHOTO
}

/// The fields of which the later value is the right one when two devices
/// changed them at once: read to page 80 here and to page 120 there, the
/// book is at page 120.
pub(crate) fn later(kind: &str) -> &'static [&'static str] {
    if kind == BOOK {
        &[PAGE]
    } else {
        &[]
    }
}

/// Where a book stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Still to be read.
    Want,
    Reading,
    Read,
}

/// How a book was liked: half a star to five stars, in half stars.
///
/// Stored as the number of stars, `4` or `3.5`. Whether half stars can be
/// given is a setting of the account ([`crate::notes::Settings`]) that the
/// apps go by; a rating with a half in it is kept and shown either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stars(u8);

impl Stars {
    /// As typed or tapped: `3.5` is three and a half stars. Nothing is
    /// refused here: what is no rating at all (`7`, `2.3`) is found out
    /// when the book is saved.
    pub fn of(stars: f64) -> Stars {
        let halves = stars * 2.0;
        let sound = (0.0..=250.0).contains(&halves) && halves.fract() == 0.0;
        Stars(if sound { halves as u8 } else { u8::MAX })
    }

    fn stored(value: &Value) -> Option<Stars> {
        value.as_f64().map(Stars::of).filter(|stars| stars.given())
    }

    fn given(self) -> bool {
        (1..=10).contains(&self.0)
    }

    /// How many half stars: seven for three and a half.
    pub fn halves(self) -> u8 {
        self.0
    }

    /// How many stars: 3.5.
    pub fn count(self) -> f64 {
        f64::from(self.0) / 2.0
    }

    fn value(self) -> Value {
        if self.0.is_multiple_of(2) {
            (self.0 / 2).into()
        } else {
            self.count().into()
        }
    }
}

impl Serialize for Stars {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Stars {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Stars, D::Error> {
        f64::deserialize(deserializer).map(Stars::of)
    }
}

const STARS: &str = "a book is given half a star to five stars";

/// One time a book was read, or is being read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reading {
    /// Tells it from the book's other readings.
    pub id: String,
    /// The day it was started; empty when that is not known.
    pub start: String,
    /// The day it was finished; empty while it is under way, and when that
    /// is not known.
    pub finish: String,
    /// Read to the end. A reading that is not is the one under way.
    pub done: bool,
}

impl Reading {
    /// As it is stored: a day that is none is no day.
    fn sound(mut self) -> Reading {
        if !is_day(&self.start) {
            self.start.clear();
        }
        if !is_day(&self.finish) || !self.done {
            self.finish.clear();
        }
        self
    }

    /// The day it counts for: the day it was finished, else the day it was started.
    fn day(&self) -> &str {
        if self.finish.is_empty() {
            &self.start
        } else {
            &self.finish
        }
    }
}

/// The readings a book's fields hold, as they are shown: each once, one
/// under way at most, the earliest first and the one under way last.
///
/// Two devices can leave more than the list should hold: both finishing
/// the same reading on different days leaves it twice, and then it was
/// finished on the later day; both starting the book leaves two under way,
/// and then it was started on the earlier day.
fn readings_of(fields: &Fields) -> Vec<Reading> {
    let stored = fields.get(READINGS).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut readings: Vec<Reading> = Vec::new();
    for entry in stored.into_iter().filter_map(|entry| serde_json::from_value::<Reading>(entry).ok()) {
        let entry = entry.sound();
        match readings.iter_mut().find(|known| known.id == entry.id) {
            Some(known) => {
                if (entry.done, &entry.finish) > (known.done, &known.finish) {
                    *known = entry;
                }
            }
            None => readings.push(entry),
        }
    }
    // A day sorts before no day here: a reading with a day it started is
    // more of one than a reading without.
    let begun = |reading: &Reading| (reading.start.is_empty(), reading.start.clone(), reading.id.clone());
    if let Some(first) = readings.iter().filter(|reading| !reading.done).min_by_key(|reading| begun(reading)).cloned() {
        readings.retain(|reading| reading.done || *reading == first);
    }
    readings.sort_by_cached_key(|reading| (!reading.done, reading.day().to_string(), reading.id.clone()));
    readings
}

fn stored_readings(readings: &[Reading]) -> Value {
    // Plain structs of strings: there is nothing in them JSON cannot say.
    serde_json::to_value(readings).unwrap_or_else(|_| Value::Array(Vec::new()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Book {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    /// The year it came out; empty when not known.
    pub year: String,
    /// How many pages it has, if that is known.
    pub pages: Option<u32>,
    /// Thirteen digits, or the ten of an older book; empty for none.
    pub isbn: String,
    /// The language it is written in, as its reader names it: "Italian".
    /// Empty when not said.
    pub language: String,
    /// What kind of book it is, in the reader's words: "Fantasy", "History".
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    /// Where it stands, worked out from its readings.
    pub status: Status,
    /// Half a star to five stars, if it was rated.
    pub rating: Option<Stars>,
    pub notes: String,
    /// The page it has been read to, while it is being read.
    pub page: Option<u32>,
    /// Every time it was read, the earliest first; the reading under way last.
    pub readings: Vec<Reading>,
    /// The day the reading under way was started, if one is and the day is known.
    pub started: Option<String>,
    /// The day it was last finished, if it was and the day is known.
    pub finished: Option<String>,
    /// How many times it was read to the end.
    pub times_read: usize,
    /// Names its cover as it is now, empty when it has none: another cover
    /// has another name, so an app can keep the picture it has shown.
    pub cover: String,
    /// How many quotes are kept out of it.
    pub quotes: usize,
    /// How many photos are kept with it.
    pub photos: usize,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the book it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the book is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strings(fields: &Fields, name: &str) -> Vec<String> {
    let entries = fields.get(name).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    entries.iter().filter_map(Value::as_str).map(String::from).collect()
}

fn number(fields: &Fields, name: &str) -> Option<u32> {
    fields.get(name).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0)
}

impl Book {
    fn read(id: &str, content: &Content, unsent: bool, cover: String, quotes: usize, photos: usize) -> Book {
        let fields = &content.fields;
        let string = |name: &str| fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        let readings = readings_of(fields);
        let under_way = readings.iter().find(|reading| !reading.done);
        let times_read = readings.iter().filter(|reading| reading.done).count();
        let status = match (under_way, times_read) {
            (Some(_), _) => Status::Reading,
            (None, 0) => Status::Want,
            (None, _) => Status::Read,
        };
        Book {
            id: id.into(),
            title: string("title"),
            authors: strings(fields, "authors"),
            publisher: string("publisher"),
            year: string("year"),
            pages: number(fields, "pages"),
            isbn: string("isbn"),
            language: string(LANGUAGE),
            // Two devices may each have given it the same genre, with their own capitals.
            genres: genres::unique(strings(fields, GENRES)),
            tags: strings(fields, "tags"),
            status,
            rating: fields.get("rating").and_then(Stars::stored),
            notes: string("notes"),
            page: number(fields, PAGE).filter(|_| status == Status::Reading),
            started: under_way.map(|reading| reading.start.clone()).filter(|day| !day.is_empty()),
            finished: readings.iter().map(|reading| reading.finish.clone()).filter(|day| !day.is_empty()).max(),
            times_read,
            readings,
            cover,
            quotes,
            photos,
            created_at: content.created_at,
            updated_at: content.updated_at,
            conflict_of: content.conflict_of.clone(),
            unsent,
            trashed_at: fields.get(TRASHED).and_then(Value::as_i64),
        }
    }

    /// What was filled in for it.
    pub fn typed(&self) -> Typed {
        Typed {
            title: self.title.clone(),
            authors: self.authors.clone(),
            publisher: self.publisher.clone(),
            year: self.year.clone(),
            pages: self.pages,
            isbn: self.isbn.clone(),
            language: self.language.clone(),
            genres: self.genres.clone(),
            tags: self.tags.clone(),
            rating: self.rating,
            notes: self.notes.clone(),
            readings: Some(self.readings.clone()),
            untouched: Vec::new(),
        }
    }

    /// Whether every word of a search is somewhere in the book.
    fn has(&self, words: &[String]) -> bool {
        let mut all = vec![&self.title, &self.publisher, &self.year, &self.isbn, &self.language, &self.notes];
        all.extend(&self.authors);
        all.extend(&self.genres);
        all.extend(&self.tags);
        let all = all.into_iter().map(|text| text.to_lowercase()).collect::<Vec<_>>().join("\n");
        words.iter().all(|word| all.contains(word))
    }

    /// "Ursula K. Le Guin", "Neil Gaiman, Terry Pratchett".
    fn by(&self) -> String {
        self.authors.join(", ")
    }
}

/// What a person fills in for a book.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typed {
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    /// The year it came out, or empty.
    pub year: String,
    pub pages: Option<u32>,
    pub isbn: String,
    /// The language it is written in, in the reader's own words.
    pub language: String,
    /// What kind of book it is: any words, a few of them.
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    /// Half a star to five stars; none, or 0, for no rating.
    pub rating: Option<Stars>,
    pub notes: String,
    /// Every time it was read. Without them they stay as they are, so a
    /// form that does not show them does not lose them.
    pub readings: Option<Vec<Reading>>,
    /// The fields the form left as it found them, by name ("title",
    /// "genres"). In a book that is there already they stay as they are
    /// now, whatever the form holds: what another device changed while
    /// the form was open is not put back. A new book has no use for it.
    pub untouched: Vec<String>,
}

/// What a form of a book can leave untouched.
pub const TYPED_FIELDS: [&str; 11] =
    ["title", "authors", "publisher", "year", "pages", "isbn", "language", "genres", "tags", "rating", "notes"];

/// The digits of an ISBN as typed, hyphens and spaces left out: ten of
/// them, the last of which may be an X, or thirteen.
fn isbn_of(text: &str) -> Option<String> {
    let isbn: String = text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase();
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let shaped = isbn.is_ascii()
        && match isbn.len() {
            10 => digits(&isbn[..9]) && (digits(&isbn[9..]) || isbn.ends_with('X')),
            13 => digits(&isbn),
            _ => false,
        };
    shaped.then_some(isbn)
}

/// Whether the last digit of an ISBN is the one its other digits call for.
fn isbn_checks(isbn: &str) -> bool {
    let value = |b: u8| if b == b'X' { 10 } else { u32::from(b - b'0') };
    let bytes = isbn.as_bytes();
    if bytes.len() == 10 {
        bytes.iter().enumerate().map(|(at, b)| (10 - at as u32) * value(*b)).sum::<u32>() % 11 == 0
    } else {
        bytes.iter().enumerate().map(|(at, b)| if at % 2 == 0 { value(*b) } else { 3 * value(*b) }).sum::<u32>() % 10
            == 0
    }
}

/// An ISBN of ten digits as the thirteen it became.
fn isbn13(isbn: &str) -> String {
    if isbn.len() != 10 {
        return isbn.into();
    }
    let mut long = format!("978{}", &isbn[..9]);
    let sum: u32 = long.bytes().enumerate().map(|(at, b)| u32::from(b - b'0') * if at % 2 == 0 { 1 } else { 3 }).sum();
    long.push(char::from(b'0' + ((10 - sum % 10) % 10) as u8));
    long
}

/// The readings as typed, checked: every day a day, none finished before
/// it was started, one under way at most.
fn tidy_readings(typed: &[Reading]) -> Result<Vec<Reading>> {
    let mut readings: Vec<Reading> = Vec::new();
    for (at, reading) in typed.iter().enumerate() {
        let (start, finish) = (reading.start.trim(), reading.finish.trim());
        for day in [start, finish] {
            if !day.is_empty() && !is_day(day) {
                return Err(Error::Refused(format!("“{day}” is not a day; one is written like 2026-03-31")));
            }
        }
        if !reading.done && !finish.is_empty() {
            return Err(Error::Refused("a reading that is not finished has no day it was finished".into()));
        }
        if !start.is_empty() && !finish.is_empty() && finish < start {
            return Err(Error::Refused("a book cannot be finished before it was started".into()));
        }
        let mut id = one_line(&reading.id);
        if id.is_empty() || readings.iter().any(|known| known.id == id) {
            id = format!("r{at}-{}", readings.len());
        }
        readings.push(Reading { id, start: start.into(), finish: finish.into(), done: reading.done });
    }
    if readings.iter().filter(|reading| !reading.done).count() > 1 {
        return Err(Error::Refused(
            "a book is read one time at a time: finish one reading before starting another".into(),
        ));
    }
    Ok(readings)
}

impl Typed {
    /// Tidied, as it is stored: no spaces around, no empty entries, nothing
    /// twice. The fields named in `untouched` are not looked at: they are
    /// not written either.
    fn tidy(&self, untouched: &[String]) -> Result<Typed> {
        let touched = |name: &str| !untouched.iter().any(|field| field == name);
        let title = one_line(&self.title);
        if touched("title") && title.is_empty() {
            return Err(Error::Refused("a book needs a title".into()));
        }
        let mut authors: Vec<String> = Vec::new();
        for author in self.authors.iter().map(|author| one_line(author)).filter(|author| !author.is_empty()) {
            if !authors.contains(&author) {
                authors.push(author);
            }
        }
        let mut tags: Vec<String> = Vec::new();
        for tag in self.tags.iter().map(|tag| clean_tag(tag)).filter(|tag| !tag.is_empty()) {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        let year = self.year.trim();
        if touched("year") && !(year.len() <= 4 && year.bytes().all(|b| b.is_ascii_digit())) {
            return Err(Error::Refused("the year a book came out is written like 1998".into()));
        }
        let pages = self.pages.filter(|pages| *pages > 0);
        if touched("pages") && pages.is_some_and(|pages| pages > 99_999) {
            return Err(Error::Refused("a book has fewer than 100,000 pages".into()));
        }
        let isbn = if !touched("isbn") || self.isbn.trim().is_empty() {
            String::new()
        } else {
            isbn_of(&self.isbn).ok_or_else(|| Error::Refused("an ISBN has 10 or 13 digits".into()))?
        };
        let language = one_line(&self.language);
        if touched("language") && language.chars().count() > LANGUAGE_LENGTH {
            return Err(Error::Refused(format!("a language is named in {LANGUAGE_LENGTH} letters at most")));
        }
        let rating = self.rating.filter(|stars| stars.halves() > 0);
        if touched("rating") && rating.is_some_and(|stars| !stars.given()) {
            return Err(Error::Refused(STARS.into()));
        }
        Ok(Typed {
            title,
            authors,
            publisher: one_line(&self.publisher),
            year: year.into(),
            pages,
            isbn,
            language,
            genres: if touched("genres") { genres::typed(&self.genres)? } else { Vec::new() },
            tags,
            rating,
            notes: self.notes.trim_end().into(),
            readings: self.readings.as_deref().map(tidy_readings).transpose()?,
            untouched: untouched.to_vec(),
        })
    }

    /// Writes what was filled in over what the book holds, but for the
    /// fields that were left untouched.
    fn write(&self, fields: &mut Fields) {
        let touched = |name: &str| !self.untouched.iter().any(|field| field == name);
        for (name, value) in
            [("title", &self.title), ("publisher", &self.publisher), ("year", &self.year), ("isbn", &self.isbn)]
        {
            if touched(name) {
                fields.insert(name.into(), value.clone().into());
            }
        }
        // A book of before there were languages has none, and gets none
        // written until one is named: saving it changes nothing else.
        if touched("language") {
            if self.language.is_empty() {
                fields.remove(LANGUAGE);
            } else {
                fields.insert(LANGUAGE.into(), self.language.clone().into());
            }
        }
        // The same of genres: a list that is not there is not begun empty.
        if touched("genres") && (!self.genres.is_empty() || fields.contains_key(GENRES)) {
            fields.insert(GENRES.into(), self.genres.clone().into());
        }
        if touched("notes") {
            fields.insert("notes".into(), self.notes.clone().into());
        }
        // Once there, a list stays, empty or not: two devices changing it
        // at once then merge entry by entry.
        for (name, list) in [("authors", &self.authors), ("tags", &self.tags)] {
            if touched(name) {
                fields.insert(name.into(), list.clone().into());
            }
        }
        for (name, value) in [("pages", self.pages.map(Value::from)), ("rating", self.rating.map(Stars::value))] {
            if !touched(name) {
                continue;
            }
            match value {
                Some(value) => fields.insert(name.into(), value),
                None => fields.remove(name),
            };
        }
        if let Some(readings) = &self.readings {
            fields.insert(READINGS.into(), stored_readings(readings));
        }
    }
}

/// A passage kept out of a book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub id: String,
    /// The id of the book it is from.
    pub book: String,
    /// What that book is called; empty when the book is gone.
    pub book_title: String,
    /// Who wrote that book.
    pub book_by: String,
    pub text: String,
    /// Where in the book it is, as typed: "214", "xii", "ch. 3". Empty for nowhere.
    pub page: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the quote it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the quote is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

/// A book's cover: a small picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    /// "image/jpeg", "image/png" or "image/webp".
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

impl Cover {
    /// The picture as an address a page can show: `data:image/jpeg;base64,…`.
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, BASE64.encode(&self.bytes))
    }
}

/// What kind of picture the bytes are, by how they begin; none when they
/// are no picture a cover can be.
pub(crate) fn picture(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// How many books stand where, and what else there is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub want: usize,
    pub reading: usize,
    pub read: usize,
    /// The quotes that are not in the bin, whose book is not either.
    pub quotes: usize,
    /// The photos of the books that are not in the bin.
    pub photos: usize,
    /// The books in the bin, and the quotes that are there on their own.
    pub binned: usize,
}

/// A tag, and how many books carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagCount {
    pub tag: String,
    pub count: usize,
}

#[derive(Serialize)]
struct ExportedReading {
    start: Option<String>,
    finish: Option<String>,
    done: bool,
}

#[derive(Serialize)]
struct ExportedQuote {
    id: String,
    text: String,
    page: String,
    created: String,
    updated: String,
}

/// A book as a copy of all books holds it: what a person can read, and
/// what it takes to make the same book again.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedBook {
    id: String,
    title: String,
    authors: Vec<String>,
    publisher: String,
    year: String,
    pages: Option<u32>,
    isbn: String,
    language: String,
    genres: Vec<String>,
    tags: Vec<String>,
    status: Status,
    rating: Option<Stars>,
    notes: String,
    /// The page it has been read to, while it is being read.
    page: Option<u32>,
    readings: Vec<ExportedReading>,
    quotes: Vec<ExportedQuote>,
    created: String,
    updated: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Exported {
    format: &'static str,
    version: u32,
    books: Vec<ExportedBook>,
    /// Quotes out of books that are no longer there.
    quotes_without_book: Vec<ExportedQuote>,
    /// The saved searches.
    views: Vec<ExportedView>,
}

/// A saved search as a copy of all books holds it: in words for a person,
/// and as it is stored for whatever reads the copy back.
#[derive(Serialize)]
struct ExportedView {
    id: String,
    name: String,
    search: String,
    query: Option<Query>,
    sort: Sort,
    descending: bool,
}

fn exported_quote(quote: Quote) -> ExportedQuote {
    ExportedQuote {
        id: quote.id,
        text: quote.text,
        page: quote.page,
        created: crate::export::iso(quote.created_at),
        updated: crate::export::iso(quote.updated_at),
    }
}

/// The books of a shelf in the order they are looked at: what is being
/// read by the day it was started, the latest first; what is to be read
/// by when it was added, the latest first; what has been read by the day
/// it was finished, the latest first and those without a day last. All of
/// them together go by title.
fn in_order(mut books: Vec<Book>, shelf: Option<Status>) -> Vec<Book> {
    use std::cmp::Reverse;
    let title = |book: &Book| (book.title.to_lowercase(), book.id.clone());
    match shelf {
        Some(Status::Reading) => books.sort_by_cached_key(|book| (Reverse(book.started.clone()), title(book))),
        Some(Status::Want) => books.sort_by_cached_key(|book| (Reverse(book.created_at), title(book))),
        Some(Status::Read) => books.sort_by_cached_key(|book| (Reverse(book.finished.clone()), title(book))),
        None => books.sort_by_cached_key(title),
    }
    books
}

impl Replica {
    /// All of them, the bin's too, each with the name of its cover and how
    /// many quotes and photos are kept with it. The covers themselves are
    /// not read: they are large, and a list of books is asked for often.
    fn every_book(&self) -> Vec<Book> {
        let mut covers: HashMap<&str, (i64, &str, u64)> = HashMap::new();
        let mut quotes: HashMap<&str, usize> = HashMap::new();
        let mut photos: HashMap<&str, usize> = HashMap::new();
        for (id, content, _) in self.live_items() {
            let Some(book) = content.fields.get(OF).and_then(Value::as_str) else { continue };
            if content.kind == COVER {
                let cover = (content.updated_at, id, content.version);
                let known = covers.entry(book).or_insert(cover);
                if (cover.0, cover.1) > (known.0, known.1) {
                    *known = cover;
                }
            } else if content.kind == QUOTE && !content.fields.contains_key(TRASHED) {
                *quotes.entry(book).or_default() += 1;
            } else if content.kind == photos::PHOTO {
                *photos.entry(book).or_default() += 1;
            }
        }
        self.live_items()
            .filter(|(_, content, _)| content.kind == BOOK)
            .map(|(id, content, unsent)| {
                let cover = covers.get(id).map(|(_, cover, version)| format!("{cover}.{version}")).unwrap_or_default();
                let count = |counts: &HashMap<&str, usize>| counts.get(id).copied().unwrap_or(0);
                Book::read(id, content, unsent, cover, count(&quotes), count(&photos))
            })
            .collect()
    }

    fn book_fields(&self, id: &str) -> Result<Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == BOOK);
        item.map(|(_, content, _)| content.fields.clone()).ok_or(Error::NotFound(id.into()))
    }

    pub fn book(&self, id: &str) -> Option<Book> {
        self.every_book().into_iter().find(|book| book.id == id)
    }

    /// The books that are not in the bin: those of a shelf, or all of them
    /// without one; with `tag`, those that carry it; with `text`, those
    /// with every word of it somewhere in them. In the order of the shelf.
    pub fn books(&self, shelf: Option<Status>, tag: &str, text: &str) -> Vec<Book> {
        self.list_books(&Listing { shelf, tag: tag.into(), text: text.into(), ..Listing::default() })
    }

    /// The books in the bin, the most recently binned first.
    pub fn book_bin(&self) -> Vec<Book> {
        let mut bin: Vec<Book> = self.every_book().into_iter().filter(|book| book.trashed_at.is_some()).collect();
        bin.sort_by_key(|book| std::cmp::Reverse(book.trashed_at));
        bin
    }

    /// How many books stand where, how many quotes there are and how much
    /// is in the bin.
    pub fn book_counts(&self) -> Counts {
        let mut counts = Counts::default();
        for book in self.every_book() {
            match (book.trashed_at, book.status) {
                (Some(_), _) => counts.binned += 1,
                (None, Status::Want) => counts.want += 1,
                (None, Status::Reading) => counts.reading += 1,
                (None, Status::Read) => counts.read += 1,
            }
        }
        counts.quotes = self.quotes("").len();
        counts.photos = self.book_photos().len();
        counts.binned += self.quote_bin().len();
        counts
    }

    /// The tags the books that are not in the bin carry, by name, each
    /// with how many carry it.
    pub fn book_tags(&self) -> Vec<TagCount> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for book in self.every_book().into_iter().filter(|book| book.trashed_at.is_none()) {
            for tag in book.tags {
                *counts.entry(tag).or_default() += 1;
            }
        }
        counts.into_iter().map(|(tag, count)| TagCount { tag, count }).collect()
    }

    /// Writes a book: a new one without `id`, else that one changed.
    /// Fields a later version of an app may have added are kept, and so
    /// are those the form says it left untouched (`Typed::untouched`):
    /// they are as they are now, not as they were when the form opened.
    /// Says which book it is.
    pub fn save_book(&mut self, id: Option<&str>, typed: &Typed, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => self.book_fields(id)?,
            None => Fields::new(),
        };
        // A new book has every field to write.
        let untouched: &[String] = if id.is_some() { &typed.untouched } else { &[] };
        typed.tidy(untouched)?.write(&mut fields);
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(BOOK, fields, now),
        }
    }

    /// Starts reading a book on `today`: it is being read from then on.
    /// One that is being read already stays as it is; one that was read
    /// before is read once more, and its earlier readings stay.
    pub fn start_reading(&mut self, id: &str, today: &str, now: i64) -> Result<()> {
        let today = a_day(today)?;
        let mut fields = self.book_fields(id)?;
        let mut readings = readings_of(&fields);
        if readings.iter().any(|reading| !reading.done) {
            return Ok(());
        }
        // Named after the moment it was started: two devices starting the
        // book name theirs apart, and are one reading all the same (`readings_of`).
        let mut name = format!("{now:x}");
        while readings.iter().any(|reading| reading.id == name) {
            name.push('+');
        }
        readings.push(Reading { id: name, start: today.into(), finish: String::new(), done: false });
        fields.insert(READINGS.into(), stored_readings(&readings));
        fields.remove(PAGE);
        self.update(id, fields, now).map(|_| ())
    }

    /// The book was read to the end on `day`, or some day nobody remembers
    /// when `day` is empty. The reading under way is the one finished; a
    /// book that was not being read gets a reading with that day alone.
    pub fn finish_reading(&mut self, id: &str, day: &str, now: i64) -> Result<()> {
        let day = if day.trim().is_empty() { "" } else { a_day(day)? };
        let mut fields = self.book_fields(id)?;
        let mut readings = readings_of(&fields);
        match readings.iter_mut().find(|reading| !reading.done) {
            Some(reading) => {
                reading.done = true;
                // Finished the day it was started at the earliest.
                reading.finish = if day.is_empty() { String::new() } else { day.max(reading.start.as_str()).into() };
            }
            None => {
                let mut name = format!("{now:x}");
                while readings.iter().any(|reading| reading.id == name) {
                    name.push('+');
                }
                readings.push(Reading { id: name, start: String::new(), finish: day.into(), done: true });
            }
        }
        fields.insert(READINGS.into(), stored_readings(&readings));
        fields.remove(PAGE);
        self.update(id, fields, now).map(|_| ())
    }

    /// Puts a book that is being read back: the reading under way is
    /// dropped, and the book is to be read again, or read, as it was before.
    pub fn stop_reading(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.book_fields(id)?;
        let mut readings = readings_of(&fields);
        readings.retain(|reading| reading.done);
        fields.insert(READINGS.into(), stored_readings(&readings));
        fields.remove(PAGE);
        self.update(id, fields, now).map(|_| ())
    }

    /// Makes a book's readings and the page it was read to what they were
    /// before: the way back from starting, finishing or putting back.
    pub fn restore_readings(&mut self, id: &str, readings: &[Reading], page: Option<u32>, now: i64) -> Result<()> {
        let mut fields = self.book_fields(id)?;
        fields.insert(READINGS.into(), stored_readings(&tidy_readings(readings)?));
        match page.filter(|page| *page > 0) {
            Some(page) => fields.insert(PAGE.into(), page.into()),
            None => fields.remove(PAGE),
        };
        self.update(id, fields, now).map(|_| ())
    }

    /// Says which page a book that is being read has been read to; none,
    /// or 0, for no page.
    pub fn set_book_page(&mut self, id: &str, page: Option<u32>, now: i64) -> Result<()> {
        let mut fields = self.book_fields(id)?;
        match page.filter(|page| *page > 0) {
            Some(page) => {
                if let Some(pages) = number(&fields, "pages").filter(|pages| page > *pages) {
                    return Err(Error::Refused(format!("the book has {pages} pages")));
                }
                if page > 99_999 {
                    return Err(Error::Refused("a book has fewer than 100,000 pages".into()));
                }
                fields.insert(PAGE.into(), page.into())
            }
            None => fields.remove(PAGE),
        };
        self.update(id, fields, now).map(|_| ())
    }

    /// Gives a book half a star to five stars; none, or 0, takes them away.
    pub fn rate_book(&mut self, id: &str, stars: Option<Stars>, now: i64) -> Result<()> {
        let mut fields = self.book_fields(id)?;
        match stars.filter(|stars| stars.halves() > 0) {
            Some(stars) if !stars.given() => return Err(Error::Refused(STARS.into())),
            Some(stars) => fields.insert("rating".into(), stars.value()),
            None => fields.remove("rating"),
        };
        self.update(id, fields, now).map(|_| ())
    }

    /// Deleting a book puts it in the bin, on every device; it stays there
    /// until it is restored or the bin is emptied. Its quotes and its cover
    /// go where it goes.
    pub fn trash_book(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.book_fields(id)?;
        fields.insert(TRASHED.into(), now.into());
        self.update(id, fields, now).map(|_| ())
    }

    /// Takes a book back out of the bin.
    pub fn restore_book(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.book_fields(id)?;
        fields.remove(TRASHED);
        self.update(id, fields, now).map(|_| ())
    }

    /// Puts several books in the bin. Gives back the ids of those that
    /// went, which are the ones to restore when this is taken back: one that
    /// is gone or in the bin already is passed over, and keeps the day it
    /// went there.
    pub fn trash_books(&mut self, ids: &[String], now: i64) -> Result<Vec<String>> {
        let mut moved = Vec::new();
        for id in ids {
            if self.book_fields(id).is_ok_and(|fields| !fields.contains_key(TRASHED)) {
                self.trash_book(id, now)?;
                moved.push(id.clone());
            }
        }
        Ok(moved)
    }

    /// Takes several books back out of the bin. Says how many came back:
    /// one that is gone or not in the bin is passed over.
    pub fn restore_books(&mut self, ids: &[String], now: i64) -> Result<usize> {
        let mut count = 0;
        for id in ids {
            if self.book_binned(id) {
                self.restore_book(id, now)?;
                count += 1;
            }
        }
        Ok(count)
    }

    /// The ids of the items of a kind that belong to a book.
    fn belonging(&self, kind: &str, book: &str) -> Vec<String> {
        let theirs =
            |content: &Content| content.kind == kind && content.fields.get(OF).and_then(Value::as_str) == Some(book);
        self.live_items().filter(|(_, content, _)| theirs(content)).map(|(id, _, _)| id.to_string()).collect()
    }

    /// Deletes for good what is in the bin: the books, with their quotes,
    /// covers and photos, and the quotes that are there on their own. Says
    /// how many books and quotes went. The other apps' bins are not touched.
    ///
    /// What the server keeps of the photos goes once it has taken the
    /// deletions: see [`Replica::file_removals`].
    pub fn empty_book_bin(&mut self, now: i64) -> Result<usize> {
        let (books, quotes) = (self.book_bin(), self.quote_bin());
        for book in &books {
            for kind in [QUOTE, COVER] {
                for id in self.belonging(kind, &book.id) {
                    self.delete(&id, now)?;
                }
            }
            for id in self.belonging(photos::PHOTO, &book.id) {
                self.delete_for_good(&id, now)?;
            }
            self.delete(&book.id, now)?;
        }
        for quote in &quotes {
            self.delete(&quote.id, now)?;
        }
        self.drop_lost_book_parts(now)?;
        Ok(books.len() + quotes.len())
    }

    /// Deletes for good the covers and photos of books that were deleted
    /// for good on another device while this one still added to them: they
    /// show nowhere, and a photo's chunks would stay on the server. Says
    /// how many went. Call it after a sync, and with the bin's emptying.
    ///
    /// Only what this device has seen counts: the book was here, and the
    /// server took or handed out its deletion ([`Replica::seen_deleted`]).
    /// A book that is merely not here is no reason. On a device that is
    /// still fetching, the photo of a book can be here before the book is,
    /// and it is the book's all the same.
    pub fn drop_lost_book_parts(&mut self, now: i64) -> Result<usize> {
        let lost: Vec<String> = self
            .live_items()
            .filter(|(_, content, _)| content.kind == COVER || content.kind == photos::PHOTO)
            .filter(|(_, content, _)| {
                content.fields.get(OF).and_then(Value::as_str).is_some_and(|book| self.seen_deleted(book))
            })
            .map(|(id, _, _)| id.to_string())
            .collect();
        for id in &lost {
            self.delete_for_good(id, now)?;
        }
        Ok(lost.len())
    }

    // ---- quotes ----

    /// All of them, the bin's too, each with what its book is called.
    fn every_quote(&self) -> Vec<Quote> {
        let books: HashMap<String, Book> = self.every_book().into_iter().map(|book| (book.id.clone(), book)).collect();
        self.live_items()
            .filter(|(_, content, _)| content.kind == QUOTE)
            .map(|(id, content, unsent)| {
                let string =
                    |name: &str| content.fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
                let book = books.get(&string(OF));
                Quote {
                    id: id.into(),
                    book: string(OF),
                    book_title: book.map(|book| book.title.clone()).unwrap_or_default(),
                    book_by: book.map(Book::by).unwrap_or_default(),
                    text: string("text"),
                    page: string("page"),
                    created_at: content.created_at,
                    updated_at: content.updated_at,
                    conflict_of: content.conflict_of.clone(),
                    unsent,
                    trashed_at: content.fields.get(TRASHED).and_then(Value::as_i64),
                }
            })
            .collect()
    }

    /// Whether a book is in the bin. One that is gone is not.
    fn book_binned(&self, id: &str) -> bool {
        self.book_fields(id).is_ok_and(|fields| fields.contains_key(TRASHED))
    }

    pub fn quote(&self, id: &str) -> Option<Quote> {
        self.every_quote().into_iter().find(|quote| quote.id == id)
    }

    /// The quotes kept out of a book, in the order they were written down.
    pub fn quotes_of(&self, book: &str) -> Vec<Quote> {
        let mut quotes: Vec<Quote> =
            self.every_quote().into_iter().filter(|quote| quote.book == book && quote.trashed_at.is_none()).collect();
        quotes.sort_by_cached_key(|quote| (quote.created_at, quote.id.clone()));
        quotes
    }

    /// Every quote that is not in the bin, and whose book is not either,
    /// the latest first; with `text`, those with every word of it in them
    /// or in what their book is called and who wrote it. A quote whose
    /// book is gone for good is still one.
    pub fn quotes(&self, text: &str) -> Vec<Quote> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let has = |quote: &Quote| {
            let all = format!("{}\n{}\n{}", quote.text, quote.book_title, quote.book_by).to_lowercase();
            words.iter().all(|word| all.contains(word))
        };
        let mut quotes: Vec<Quote> = self
            .every_quote()
            .into_iter()
            .filter(|quote| quote.trashed_at.is_none() && !self.book_binned(&quote.book) && has(quote))
            .collect();
        quotes.sort_by_cached_key(|quote| (std::cmp::Reverse(quote.created_at), quote.id.clone()));
        quotes
    }

    /// The quotes that are in the bin on their own, the most recently
    /// binned first. One whose book is in the bin is there with its book.
    pub fn quote_bin(&self) -> Vec<Quote> {
        let mut bin: Vec<Quote> = self
            .every_quote()
            .into_iter()
            .filter(|quote| quote.trashed_at.is_some() && !self.book_binned(&quote.book))
            .collect();
        bin.sort_by_key(|quote| std::cmp::Reverse(quote.trashed_at));
        bin
    }

    fn quote_fields(&self, id: &str) -> Result<Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == QUOTE);
        item.map(|(_, content, _)| content.fields.clone()).ok_or(Error::NotFound(id.into()))
    }

    /// Writes a quote: a new one out of `book` without `id`, else that one
    /// changed, which stays with the book it is from. `page` is where in
    /// the book it is, as typed. Says which quote it is.
    pub fn save_quote(&mut self, id: Option<&str>, book: &str, text: &str, page: &str, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => self.quote_fields(id)?,
            None => {
                self.book_fields(book)?;
                json!({ OF: book }).as_object().cloned().unwrap_or_default()
            }
        };
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::Refused("a quote needs some words".into()));
        }
        let page = one_line(page);
        if page.chars().count() > 20 {
            return Err(Error::Refused("where a quote is in its book takes 20 letters at most".into()));
        }
        fields.insert("text".into(), text.into());
        fields.insert("page".into(), page.into());
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(QUOTE, fields, now),
        }
    }

    /// Deleting a quote puts it in the bin, where it stays until it is
    /// restored or the bin is emptied.
    pub fn trash_quote(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.quote_fields(id)?;
        fields.insert(TRASHED.into(), now.into());
        self.update(id, fields, now).map(|_| ())
    }

    pub fn restore_quote(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.quote_fields(id)?;
        fields.remove(TRASHED);
        self.update(id, fields, now).map(|_| ())
    }

    // ---- covers ----

    /// The covers kept for a book, the one that counts first: the one set last.
    fn covers_of(&self, book: &str) -> Vec<String> {
        let theirs =
            |content: &Content| content.kind == COVER && content.fields.get(OF).and_then(Value::as_str) == Some(book);
        let mut covers: Vec<(i64, &str)> = self
            .live_items()
            .filter(|(_, content, _)| theirs(content))
            .map(|(id, content, _)| (content.updated_at, id))
            .collect();
        covers.sort_by(|a, b| b.cmp(a));
        covers.into_iter().map(|(_, id)| id.to_string()).collect()
    }

    /// A book's cover, if it has one.
    pub fn book_cover(&self, book: &str) -> Option<Cover> {
        let id = self.covers_of(book).into_iter().next()?;
        let (_, content, _) = self.live_items().find(|(other, _, _)| *other == id)?;
        let bytes = BASE64.decode(content.fields.get("data").and_then(Value::as_str)?).ok()?;
        Some(Cover { mime: picture(&bytes)?, bytes })
    }

    /// Gives a book a cover, in place of the one it had: a JPEG, PNG or
    /// WebP picture, which the app has made small (`COVER_SIDE`).
    pub fn set_book_cover(&mut self, book: &str, picture_bytes: &[u8], now: i64) -> Result<()> {
        self.book_fields(book)?;
        let mime =
            picture(picture_bytes).ok_or_else(|| Error::Refused("a cover is a JPEG, PNG or WebP picture".into()))?;
        if picture_bytes.len() > COVER_LIMIT {
            return Err(Error::Refused(format!("a cover takes {} KB at most", COVER_LIMIT / 1024)));
        }
        let mut covers = self.covers_of(book).into_iter();
        let data = BASE64.encode(picture_bytes);
        match covers.next() {
            Some(id) => {
                let (_, content, _) =
                    self.live_items().find(|(other, _, _)| *other == id).ok_or(Error::NotFound(id.clone()))?;
                let mut fields = content.fields.clone();
                fields.insert("mime".into(), mime.into());
                fields.insert("data".into(), data.into());
                self.update(&id, fields, now)?;
            }
            None => {
                let fields = json!({ OF: book, "mime": mime, "data": data });
                self.create(COVER, fields.as_object().cloned().unwrap_or_default(), now)?;
            }
        }
        // Two devices can each have given the book a cover: one is enough.
        for spare in covers {
            self.delete(&spare, now)?;
        }
        Ok(())
    }

    /// Takes a book's cover away.
    pub fn remove_book_cover(&mut self, book: &str, now: i64) -> Result<()> {
        self.book_fields(book)?;
        for id in self.covers_of(book) {
            self.delete(&id, now)?;
        }
        Ok(())
    }

    // ---- looking a book up ----

    /// Reads Open Library's answers to [`lookup_requests`], in the order of
    /// the questions: the books it found, the likeliest first; none when it
    /// knows of none. Each says whether a book like it is here already.
    pub fn read_book_lookup(&self, responses: &[Response]) -> client::Result<Vec<Found>> {
        let mut found = read_lookup(responses)?;
        let here: Vec<Book> = self.every_book().into_iter().filter(|book| book.trashed_at.is_none()).collect();
        for book in &mut found {
            let same = |known: &&Book| {
                let same_isbn = !book.isbn.is_empty() && isbn13(&known.isbn) == book.isbn;
                let same_name = known.title.to_lowercase() == book.title.to_lowercase()
                    && known.authors.first().map(|author| author.to_lowercase())
                        == book.authors.first().map(|author| author.to_lowercase());
                same_isbn || same_name
            };
            book.known = here.iter().find(same).map(|known| known.id.clone());
        }
        Ok(found)
    }

    // ---- a copy of everything, and what a sync did ----

    /// Every book that is not in the bin as JSON, by title, each with its
    /// readings and its quotes. Covers and photos are left out. Nothing in
    /// it is encrypted.
    pub fn export_books_json(&self) -> String {
        let quote_of = |book: &str| self.quotes_of(book).into_iter().map(exported_quote).collect();
        let day = |text: &String| Some(text.clone()).filter(|day| !day.is_empty());
        let books: Vec<ExportedBook> = self
            .books(None, "", "")
            .into_iter()
            .map(|book| ExportedBook {
                quotes: quote_of(&book.id),
                readings: book
                    .readings
                    .iter()
                    .map(|reading| ExportedReading {
                        start: day(&reading.start),
                        finish: day(&reading.finish),
                        done: reading.done,
                    })
                    .collect(),
                id: book.id,
                title: book.title,
                authors: book.authors,
                publisher: book.publisher,
                year: book.year,
                pages: book.pages,
                isbn: book.isbn,
                language: book.language,
                genres: book.genres,
                tags: book.tags,
                status: book.status,
                rating: book.rating,
                notes: book.notes,
                page: book.page,
                created: crate::export::iso(book.created_at),
                updated: crate::export::iso(book.updated_at),
            })
            .collect();
        let quotes_without_book =
            self.quotes("").into_iter().filter(|quote| quote.book_title.is_empty()).map(exported_quote).collect();
        let views = self
            .book_views()
            .into_iter()
            .map(|view| ExportedView {
                id: view.id,
                name: view.name,
                search: view.description,
                query: view.query,
                sort: view.sort,
                descending: view.descending,
            })
            .collect();
        let exported = Exported { format: "mybooks", version: 1, books, quotes_without_book, views };
        // Plain structs of strings and numbers: there is nothing in them JSON cannot say.
        serde_json::to_string_pretty(&exported).unwrap_or_default() + "\n"
    }

    /// What to tell the user of the books about a sync; empty when nothing.
    /// Only what touched a book or a quote is theirs to say. Two covers
    /// set at once are no news: the later one is the cover.
    pub fn book_sync_notice(&self, outcome: &crate::SyncOutcome) -> String {
        let kind =
            |id: &String| self.live_items().find(|(other, _, _)| other == id).map(|(_, content, _)| &content.kind);
        let shown = |id: &String| kind(id).is_some_and(|kind| kind == BOOK || kind == QUOTE);
        let ours = |id: &String| kind(id).is_some_and(|kind| is_theirs(kind));
        if outcome.conflicts.iter().any(|c| shown(&c.id) || shown(&c.copy_id)) {
            "A book or a quote was changed on two devices at once. Both versions were kept; look for “Conflict copy”."
                .into()
        } else if outcome.refused.iter().any(ours) {
            "The server offered a deletion or an older version of a book that did not come from your devices. Your version was kept.".into()
        } else {
            crate::notes::rolled_back_notice(outcome)
        }
    }
}

fn a_day(text: &str) -> Result<&str> {
    let text = text.trim();
    if is_day(text) {
        Ok(text)
    } else {
        Err(Error::Refused(format!("“{text}” is not a day; one is written like 2026-03-31")))
    }
}

// ---- Open Library ----

const OPEN_LIBRARY: &str = "https://openlibrary.org";
const COVERS: &str = "https://covers.openlibrary.org/";
/// What a search by words asks of every book it finds, and of the edition
/// of it that fits the words best.
const SEARCHED: &str = "key,title,author_name,first_publish_year,number_of_pages_median,cover_i,editions,\
editions.title,editions.isbn,editions.publisher,editions.cover_i,editions.language,subject";
/// How many books a search by words brings.
const FOUND_AT_MOST: usize = 12;

/// A book as Open Library knows it: what a looked-up book is filled in from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    /// The year it came out; of a book found by its ISBN, the year that
    /// edition did.
    pub year: String,
    pub pages: Option<u32>,
    /// Thirteen digits, or empty.
    pub isbn: String,
    /// The language of that edition, by its English name: "Italian".
    /// Empty when Open Library does not say.
    pub language: String,
    /// The few genres that Open Library's subjects for it name most
    /// (`genres::found`); none when they name none.
    pub genres: Vec<String>,
    /// Where its cover is, on Open Library's own server; empty when it has none.
    pub cover_url: String,
    /// The id of a book here that is the same one: the same ISBN, or the
    /// same title by the same first author.
    pub known: Option<String>,
}

impl Found {
    /// The form of a new book, filled in.
    pub fn typed(&self) -> Typed {
        Typed {
            title: self.title.clone(),
            authors: self.authors.clone(),
            publisher: self.publisher.clone(),
            year: self.year.clone(),
            pages: self.pages,
            isbn: self.isbn.clone(),
            language: self.language.clone(),
            genres: self.genres.clone(),
            ..Typed::default()
        }
    }
}

/// The questions to send to Open Library for what was typed. Some words
/// search titles and authors: one question. An ISBN asks for that very
/// book, and a second question asks the search for the same ISBN, which is
/// where Open Library says what language the edition is in. Only what was
/// typed is in them; nothing says who asks.
pub fn lookup_requests(typed: &str) -> Result<Vec<Request>> {
    let typed = one_line(typed);
    if typed.is_empty() {
        return Err(Error::Refused("type an ISBN, or some words of the title".into()));
    }
    let urls = match isbn_of(&typed) {
        Some(isbn) if isbn_checks(&isbn) => vec![
            format!("{OPEN_LIBRARY}/api/books?bibkeys=ISBN:{isbn}&format=json&jscmd=data"),
            format!("{OPEN_LIBRARY}/search.json?q=isbn:{isbn}&limit=1&fields={SEARCHED}"),
        ],
        Some(_) => return Err(Error::Refused(format!("“{typed}” is no ISBN: one of its digits is wrong"))),
        None => vec![format!(
            "{OPEN_LIBRARY}/search.json?q={}&limit={FOUND_AT_MOST}&fields={SEARCHED}",
            client::percent_encode(&typed)
        )],
    };
    Ok(urls.into_iter().map(|url| Request { method: "GET", url, token: None, body: None }).collect())
}

/// The languages a library says a book is in, as Open Library writes them
/// ("ita", "eng": the codes of MARC), by their English names: "Italian".
/// A code this does not know stays as it is; "undetermined" says nothing.
fn languages_in(value: Option<&Value>) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("afr", "Afrikaans"),
        ("alb", "Albanian"),
        ("ara", "Arabic"),
        ("arm", "Armenian"),
        ("baq", "Basque"),
        ("ben", "Bengali"),
        ("bul", "Bulgarian"),
        ("cat", "Catalan"),
        ("chi", "Chinese"),
        ("cze", "Czech"),
        ("dan", "Danish"),
        ("dut", "Dutch"),
        ("eng", "English"),
        ("epo", "Esperanto"),
        ("est", "Estonian"),
        ("fin", "Finnish"),
        ("fre", "French"),
        ("geo", "Georgian"),
        ("ger", "German"),
        ("gle", "Irish"),
        ("glg", "Galician"),
        ("grc", "Ancient Greek"),
        ("gre", "Greek"),
        ("heb", "Hebrew"),
        ("hin", "Hindi"),
        ("hrv", "Croatian"),
        ("hun", "Hungarian"),
        ("ice", "Icelandic"),
        ("ind", "Indonesian"),
        ("ita", "Italian"),
        ("jpn", "Japanese"),
        ("kor", "Korean"),
        ("lat", "Latin"),
        ("lav", "Latvian"),
        ("lit", "Lithuanian"),
        ("may", "Malay"),
        ("mul", "Several languages"),
        ("nor", "Norwegian"),
        ("per", "Persian"),
        ("pol", "Polish"),
        ("por", "Portuguese"),
        ("roh", "Romansh"),
        ("rum", "Romanian"),
        ("rus", "Russian"),
        ("san", "Sanskrit"),
        ("slo", "Slovak"),
        ("slv", "Slovenian"),
        ("spa", "Spanish"),
        ("srp", "Serbian"),
        ("swa", "Swahili"),
        ("swe", "Swedish"),
        ("tam", "Tamil"),
        ("tha", "Thai"),
        ("tur", "Turkish"),
        ("ukr", "Ukrainian"),
        ("urd", "Urdu"),
        ("vie", "Vietnamese"),
        ("wel", "Welsh"),
        ("yid", "Yiddish"),
    ];
    let mut names: Vec<String> = Vec::new();
    for code in value.and_then(Value::as_array).into_iter().flatten().map(|code| text_in(Some(code))) {
        let name = match NAMES.iter().find(|(known, _)| *known == code) {
            Some((_, name)) => (*name).to_string(),
            None if code.is_empty() || code == "und" || code == "zxx" => continue,
            None => code,
        };
        // A library may name many; three say enough.
        if !names.contains(&name) && names.len() < 3 {
            names.push(name);
        }
    }
    names.join(", ")
}

/// The first run of four digits: the year in "March 1, 2003".
fn year_in(text: &str) -> String {
    let bytes = text.as_bytes();
    let found = (0..bytes.len().saturating_sub(3)).find(|at| {
        bytes[*at..*at + 4].iter().all(u8::is_ascii_digit)
            && !bytes.get(*at + 4).is_some_and(u8::is_ascii_digit)
            && (*at == 0 || !bytes[*at - 1].is_ascii_digit())
    });
    found.map(|at| text[at..at + 4].to_string()).unwrap_or_default()
}

fn pages_in(value: Option<&Value>) -> Option<u32> {
    value.and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|n| (1..=99_999).contains(n))
}

/// The ISBN of thirteen digits among those listed, else the first of ten as thirteen.
fn isbn_in(value: Option<&Value>) -> String {
    let listed: Vec<String> = value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(isbn_of)
        .filter(|isbn| isbn_checks(isbn))
        .collect();
    listed.iter().find(|isbn| isbn.len() == 13).or(listed.first()).map(|isbn| isbn13(isbn)).unwrap_or_default()
}

/// The texts of a list, those that are texts.
fn strings_in(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

fn text_in(value: Option<&Value>) -> String {
    one_line(value.and_then(Value::as_str).unwrap_or_default())
}

/// A book Open Library gave for an ISBN.
fn found_by_isbn(asked: &str, said: &Value) -> Option<Found> {
    let names = |name: &str| -> Vec<String> {
        let listed = said.get(name).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        listed.iter().map(|entry| text_in(entry.get("name"))).filter(|name| !name.is_empty()).collect()
    };
    let mut title = text_in(said.get("title"));
    let subtitle = text_in(said.get("subtitle"));
    if !title.is_empty() && !subtitle.is_empty() {
        title = format!("{title}: {subtitle}");
    }
    let cover = said.pointer("/cover/large").and_then(Value::as_str).unwrap_or_default();
    (!title.is_empty()).then(|| Found {
        title,
        authors: names("authors"),
        publisher: names("publishers").into_iter().next().unwrap_or_default(),
        year: year_in(said.get("publish_date").and_then(Value::as_str).unwrap_or_default()),
        pages: pages_in(said.get("number_of_pages")),
        isbn: isbn_of(asked.trim_start_matches("ISBN:")).map(|isbn| isbn13(&isbn)).unwrap_or_default(),
        // This answer has no word on the language: the search says it (`read_lookup`).
        language: String::new(),
        genres: genres::found(&names("subjects")),
        // Only a picture on Open Library's own server is fetched.
        cover_url: Some(cover).filter(|cover| cover.starts_with(COVERS)).unwrap_or_default().to_string(),
        known: None,
    })
}

/// A book Open Library found for some words: the work, as the edition
/// that fits the words best names it.
fn found_by_words(doc: &Value) -> Option<Found> {
    let edition = doc.pointer("/editions/docs/0");
    let of_edition = |name: &str| edition.and_then(|edition| edition.get(name));
    let title =
        [text_in(of_edition("title")), text_in(doc.get("title"))].into_iter().find(|title| !title.is_empty())?;
    let authors = doc.get("author_name").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    for name in authors.iter().map(|name| text_in(Some(name))).filter(|name| !name.is_empty()) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let cover = of_edition("cover_i").and_then(Value::as_u64).or(doc.get("cover_i").and_then(Value::as_u64));
    Some(Found {
        title,
        authors: names,
        publisher: text_in(of_edition("publisher").and_then(|listed| listed.get(0))),
        year: doc.get("first_publish_year").and_then(Value::as_u64).map(|year| year.to_string()).unwrap_or_default(),
        pages: pages_in(doc.get("number_of_pages_median")),
        isbn: isbn_in(of_edition("isbn")),
        // Of that edition only: the work lists every language it was put into.
        language: languages_in(of_edition("language")),
        genres: genres::found(&strings_in(doc.get("subject"))),
        cover_url: cover.map(|cover| format!("{COVERS}b/id/{cover}-L.jpg")).unwrap_or_default(),
        known: None,
    })
}

/// Reads the answers to [`lookup_requests`], in their order. The first is
/// the one that counts: what it fails with is what failed. The second, where
/// an ISBN was asked of two places, adds the language, and is the book
/// itself when the first knows none; when it fails, the language stays open.
fn read_lookup(responses: &[Response]) -> client::Result<Vec<Found>> {
    let Some((first, more)) = responses.split_first() else {
        return Err(failure(0, "Open Library cannot be reached. Try again later, or type the book in.".into()));
    };
    let mut found = read_answer(first)?;
    if let Some(searched) =
        more.first().and_then(|second| read_answer(second).ok()).and_then(|books| books.into_iter().next())
    {
        match found.first_mut() {
            Some(book) => {
                if book.language.is_empty() {
                    book.language = searched.language;
                }
                if book.genres.is_empty() {
                    book.genres = searched.genres;
                }
            }
            None => found.push(searched),
        }
    }
    Ok(found)
}

fn read_answer(response: &Response) -> client::Result<Vec<Found>> {
    if response.status == 0 {
        return Err(failure(0, "Open Library cannot be reached. Try again later, or type the book in.".into()));
    }
    if !(200..300).contains(&response.status) {
        let message = format!("Open Library answered with an error ({}).", response.status);
        return Err(failure(response.status, message));
    }
    let unread = || failure(response.status, "Open Library’s answer could not be read.".into());
    let said: Value = serde_json::from_str(&response.body).map_err(|_| unread())?;
    let said = said.as_object().ok_or_else(unread)?;
    Ok(match said.get("docs") {
        Some(docs) => docs.as_array().ok_or_else(unread)?.iter().filter_map(found_by_words).collect(),
        None => said.iter().filter_map(|(asked, book)| found_by_isbn(asked, book)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto;
    use crate::replica::testing::MemoryServer;

    const KEY: crypto::Key = [7; 32];
    /// The smallest things that begin as a JPEG and as a PNG do.
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 9];

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

    fn typed(title: &str) -> Typed {
        Typed { title: title.into(), ..Typed::default() }
    }

    fn titles(books: &[Book]) -> Vec<&str> {
        books.iter().map(|book| book.title.as_str()).collect()
    }

    /// Syncs until nothing more is to send or to fetch; the outcome has the
    /// conflicts of every round.
    fn sync(replica: &mut Replica, server: &mut MemoryServer) -> crate::SyncOutcome {
        let mut conflicts = Vec::new();
        loop {
            let request = replica.begin_sync().unwrap();
            let mut outcome = replica.finish_sync(&server.sync(&request)).unwrap();
            conflicts.append(&mut outcome.conflicts);
            if !outcome.more {
                return crate::SyncOutcome { conflicts, ..outcome };
            }
        }
    }

    fn refused<T: std::fmt::Debug>(result: Result<T>) -> String {
        match result {
            Err(Error::Refused(why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_book_is_written_and_read() {
        let mut replica = replica();
        let filled = Typed {
            title: "  The   Dispossessed ".into(),
            authors: vec![" Ursula K.  Le Guin".into(), "".into(), "Ursula K. Le Guin".into()],
            publisher: " Harper & Row ".into(),
            year: " 1974 ".into(),
            pages: Some(341),
            isbn: "0-06-012563-2".into(),
            language: "  English ".into(),
            genres: vec!["science  fiction".into(), "Science fiction".into(), " utopia".into()],
            tags: vec!["#SciFi".into(), "scifi".into(), "to lend".into()],
            rating: Some(Stars::of(5.0)),
            notes: "Anarres and Urras.\n\n".into(),
            readings: None,
            untouched: Vec::new(),
        };
        let id = replica.save_book(None, &filled, 10).unwrap();
        let book = replica.book(&id).unwrap();
        assert_eq!(book.title, "The Dispossessed");
        assert_eq!(book.authors, ["Ursula K. Le Guin"]);
        assert_eq!((book.publisher.as_str(), book.year.as_str(), book.pages), ("Harper & Row", "1974", Some(341)));
        assert_eq!(book.isbn, "0060125632");
        assert_eq!(book.language, "English");
        assert_eq!(book.genres, ["Science fiction", "Utopia"]);
        assert_eq!(book.tags, ["scifi", "to-lend"]);
        assert_eq!((book.rating, book.notes.as_str()), (Some(Stars::of(5.0)), "Anarres and Urras."));
        assert_eq!((book.status, book.times_read, book.unsent), (Status::Want, 0, true));
        assert_eq!((book.created_at, book.updated_at, book.cover.as_str(), book.quotes), (10, 10, "", 0));

        // What is saved as it was read back changes nothing, and a field a
        // later version of an app added is kept.
        let mut fields = replica.book_fields(&id).unwrap();
        fields.insert("shelf".into(), "attic".into());
        replica.update(&id, fields, 11).unwrap();
        replica.save_book(Some(&id), &Typed { rating: None, pages: Some(0), ..book.typed() }, 12).unwrap();
        let book = replica.book(&id).unwrap();
        assert_eq!((book.rating, book.pages), (None, None));
        assert_eq!(replica.book_fields(&id).unwrap()["shelf"], "attic");

        assert_eq!(refused(replica.save_book(None, &typed("  "), 1)), "a book needs a title");
        let wordy = Typed { language: "x".repeat(61), ..typed("T") };
        assert_eq!(refused(replica.save_book(None, &wordy, 1)), "a language is named in 60 letters at most");
        for (wrong, why) in [
            (Typed { year: "74 AD".into(), ..typed("x") }, "the year a book came out is written like 1998"),
            (Typed { isbn: "12345".into(), ..typed("x") }, "an ISBN has 10 or 13 digits"),
            (Typed { rating: Some(Stars::of(6.0)), ..typed("x") }, "a book is given half a star to five stars"),
            (Typed { pages: Some(100_000), ..typed("x") }, "a book has fewer than 100,000 pages"),
        ] {
            assert_eq!(refused(replica.save_book(None, &wrong, 1)), why);
        }
        assert!(matches!(replica.save_book(Some("nothing"), &typed("x"), 1), Err(Error::NotFound(_))));
    }

    #[test]
    fn where_a_book_stands_follows_its_readings() {
        let mut replica = replica();
        let id = replica.save_book(None, &Typed { pages: Some(300), ..typed("Middlemarch") }, 1).unwrap();
        assert_eq!(replica.book(&id).unwrap().status, Status::Want);

        replica.start_reading(&id, "2026-03-01", 2).unwrap();
        let book = replica.book(&id).unwrap();
        assert_eq!(
            (book.status, book.started.as_deref(), book.finished.as_deref()),
            (Status::Reading, Some("2026-03-01"), None)
        );
        // Starting what is being read starts nothing more.
        replica.start_reading(&id, "2026-03-05", 3).unwrap();
        assert_eq!(replica.book(&id).unwrap().readings.len(), 1);

        replica.set_book_page(&id, Some(120), 4).unwrap();
        assert_eq!(replica.book(&id).unwrap().page, Some(120));
        assert_eq!(refused(replica.set_book_page(&id, Some(301), 5)), "the book has 300 pages");

        replica.finish_reading(&id, "2026-03-20", 6).unwrap();
        let book = replica.book(&id).unwrap();
        assert_eq!((book.status, book.times_read, book.page), (Status::Read, 1, None));
        assert_eq!((book.started.as_deref(), book.finished.as_deref()), (None, Some("2026-03-20")));
        assert_eq!(
            book.readings[0],
            Reading { id: "2".into(), start: "2026-03-01".into(), finish: "2026-03-20".into(), done: true }
        );

        // Read again: the first time stays.
        replica.start_reading(&id, "2027-01-02", 7).unwrap();
        let book = replica.book(&id).unwrap();
        assert_eq!((book.status, book.times_read, book.readings.len()), (Status::Reading, 1, 2));
        assert_eq!((book.started.as_deref(), book.finished.as_deref()), (Some("2027-01-02"), Some("2026-03-20")));
        // Put back: it is read, as before.
        replica.set_book_page(&id, Some(10), 8).unwrap();
        replica.stop_reading(&id, 9).unwrap();
        let book = replica.book(&id).unwrap();
        assert_eq!((book.status, book.times_read, book.readings.len(), book.page), (Status::Read, 1, 1, None));

        // Read some day nobody remembers, without ever being started.
        let old = replica.save_book(None, &typed("Emma"), 10).unwrap();
        replica.finish_reading(&old, "", 11).unwrap();
        let book = replica.book(&old).unwrap();
        assert_eq!((book.status, book.times_read, book.finished.as_deref()), (Status::Read, 1, None));
        // A reading cannot end before it began: it ends the day it began.
        replica.start_reading(&old, "2026-05-05", 12).unwrap();
        replica.finish_reading(&old, "2026-05-01", 13).unwrap();
        assert_eq!(replica.book(&old).unwrap().finished.as_deref(), Some("2026-05-05"));

        // The way back from any of these.
        let before = replica.book(&id).unwrap();
        replica.start_reading(&id, "2027-02-02", 14).unwrap();
        replica.restore_readings(&id, &before.readings, before.page, 15).unwrap();
        assert_eq!(replica.book(&id).unwrap().readings, before.readings);

        assert!(refused(replica.start_reading(&id, "tomorrow", 16)).contains("is not a day"));
        assert!(matches!(replica.start_reading("nothing", "2026-01-01", 16), Err(Error::NotFound(_))));
    }

    #[test]
    fn readings_are_changed_in_the_form_and_checked() {
        let mut replica = replica();
        let id = replica.save_book(None, &typed("Ulysses"), 1).unwrap();
        let reading = |id: &str, start: &str, finish: &str, done: bool| Reading {
            id: id.into(),
            start: start.into(),
            finish: finish.into(),
            done,
        };
        let with = |readings: Vec<Reading>| Typed { readings: Some(readings), ..typed("Ulysses") };
        replica
            .save_book(
                Some(&id),
                &with(vec![
                    reading("", "2020-06-16", "", false),
                    reading("", "", "", true),
                    reading("b", "2010-01-01", "2010-02-01", true),
                ]),
                2,
            )
            .unwrap();
        let book = replica.book(&id).unwrap();
        // The one without a day first, the one under way last.
        let days: Vec<(&str, &str, bool)> =
            book.readings.iter().map(|r| (r.start.as_str(), r.finish.as_str(), r.done)).collect();
        assert_eq!(days, [("", "", true), ("2010-01-01", "2010-02-01", true), ("2020-06-16", "", false)]);
        assert_eq!((book.status, book.times_read), (Status::Reading, 2));
        let mut ids: Vec<&str> = book.readings.iter().map(|r| r.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), 3, "each has a name of its own");

        // Without readings in the form they stay as they are.
        replica.save_book(Some(&id), &Typed { notes: "yes".into(), ..typed("Ulysses") }, 3).unwrap();
        assert_eq!(replica.book(&id).unwrap().readings.len(), 3);

        for (wrong, why) in [
            (vec![reading("", "2020-02-30", "", false)], "“2020-02-30” is not a day; one is written like 2026-03-31"),
            (vec![reading("", "", "2020-01-01", false)], "a reading that is not finished has no day it was finished"),
            (vec![reading("", "2020-02-02", "2020-02-01", true)], "a book cannot be finished before it was started"),
            (
                vec![reading("", "2020-02-02", "", false), reading("", "", "", false)],
                "a book is read one time at a time: finish one reading before starting another",
            ),
        ] {
            assert_eq!(refused(replica.save_book(Some(&id), &with(wrong), 4)), why);
        }
    }

    #[test]
    fn books_are_shown_by_shelf_tag_and_search() {
        let mut replica = replica();
        let book = |title: &str, author: &str, tags: &[&str]| Typed {
            authors: vec![author.into()],
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            ..typed(title)
        };
        let emma = replica.save_book(None, &book("Emma", "Jane Austen", &["classic"]), 1).unwrap();
        let dune = replica.save_book(None, &book("Dune", "Frank Herbert", &["scifi", "classic"]), 2).unwrap();
        let solaris = replica.save_book(None, &book("Solaris", "Stanisław Lem", &["scifi"]), 3).unwrap();
        let ubik = replica.save_book(None, &book("Ubik", "Philip K. Dick", &["scifi"]), 4).unwrap();
        let bleak = replica.save_book(None, &book("Bleak House", "Charles Dickens", &[]), 5).unwrap();
        replica.start_reading(&emma, "2026-02-01", 6).unwrap();
        replica.start_reading(&dune, "2026-03-01", 6).unwrap();
        replica.finish_reading(&solaris, "2025-12-24", 6).unwrap();
        replica.finish_reading(&ubik, "", 6).unwrap();

        // The latest started first; the latest added first; the latest
        // finished first, and what has no day last.
        assert_eq!(titles(&replica.books(Some(Status::Reading), "", "")), ["Dune", "Emma"]);
        assert_eq!(titles(&replica.books(Some(Status::Want), "", "")), ["Bleak House"]);
        assert_eq!(titles(&replica.books(Some(Status::Read), "", "")), ["Solaris", "Ubik"]);
        assert_eq!(titles(&replica.books(None, "", "")), ["Bleak House", "Dune", "Emma", "Solaris", "Ubik"]);

        assert_eq!(titles(&replica.books(None, "#SciFi", "")), ["Dune", "Solaris", "Ubik"]);
        assert_eq!(titles(&replica.books(Some(Status::Reading), "classic", "")), ["Dune", "Emma"]);
        assert_eq!(titles(&replica.books(None, "", "dick")), ["Bleak House", "Ubik"]);
        assert_eq!(titles(&replica.books(None, "", "LEM solar")), ["Solaris"]);
        // The language a book is in finds it too.
        let polish = Typed { language: "Polish".into(), ..replica.book(&solaris).unwrap().typed() };
        replica.save_book(Some(&solaris), &polish, 6).unwrap();
        assert_eq!(titles(&replica.books(None, "", "polish")), ["Solaris"]);
        assert_eq!(titles(&replica.books(None, "scifi", "herbert")), ["Dune"]);
        let tags: Vec<(String, usize)> = replica.book_tags().into_iter().map(|t| (t.tag, t.count)).collect();
        assert_eq!(tags, [("classic".to_string(), 2), ("scifi".to_string(), 3)]);
        assert_eq!(replica.book_counts(), Counts { want: 1, reading: 2, read: 2, quotes: 0, photos: 0, binned: 0 });

        // The bin: out of every shelf, tag and count, and back again.
        replica.trash_book(&dune, 7).unwrap();
        replica.trash_book(&bleak, 8).unwrap();
        assert_eq!(titles(&replica.books(None, "", "")), ["Emma", "Solaris", "Ubik"]);
        assert_eq!(titles(&replica.book_bin()), ["Bleak House", "Dune"]);
        assert_eq!(replica.book_counts(), Counts { want: 0, reading: 1, read: 2, quotes: 0, photos: 0, binned: 2 });
        assert_eq!(replica.book_tags().len(), 2);
        replica.restore_book(&dune, 9).unwrap();
        assert_eq!(titles(&replica.books(Some(Status::Reading), "", "")), ["Dune", "Emma"]);
        assert_eq!(replica.empty_book_bin(10).unwrap(), 1);
        assert!(replica.book(&bleak).is_none() && replica.book_bin().is_empty());

        // Several at once: what is gone, no book or there already is passed over.
        let note = replica.create_note("", "a note", &[], 11).unwrap();
        replica.trash_book(&dune, 11).unwrap();
        let some = [dune.clone(), emma.clone(), solaris.clone(), emma.clone(), bleak.clone(), note];
        let moved = replica.trash_books(&some, 12).unwrap();
        assert_eq!(moved, [emma.clone(), solaris.clone()]);
        assert_eq!(titles(&replica.books(None, "", "")), ["Ubik"]);
        assert_eq!(replica.book(&dune).unwrap().trashed_at, Some(11), "the day it went there stays");
        // Taken back, only what went comes back: what was there before stays, with its day.
        assert_eq!(replica.restore_books(&moved, 13).unwrap(), 2);
        assert_eq!(titles(&replica.books(None, "", "")), ["Emma", "Solaris", "Ubik"]);
        assert_eq!(replica.book(&dune).unwrap().trashed_at, Some(11));
        assert_eq!(replica.restore_books(&some, 14).unwrap(), 1);
        assert_eq!(titles(&replica.books(None, "", "")), ["Dune", "Emma", "Solaris", "Ubik"]);
        assert_eq!(replica.restore_books(&some, 15).unwrap(), 0);
        assert!(replica.trash_books(&[], 15).unwrap().is_empty());

        replica.rate_book(&emma, Some(Stars::of(4.0)), 11).unwrap();
        assert_eq!(replica.book(&emma).unwrap().rating, Some(Stars::of(4.0)));
        // Half a star more or less: stored as the number of stars, and read back.
        replica.rate_book(&emma, Some(Stars::of(3.5)), 11).unwrap();
        let rated = replica.book(&emma).unwrap();
        assert_eq!((rated.rating.unwrap().halves(), rated.rating.unwrap().count()), (7, 3.5));
        assert_eq!(replica.book_fields(&emma).unwrap()["rating"], 3.5);
        assert_eq!(serde_json::to_value(&rated).unwrap()["rating"], 3.5);
        replica.save_book(Some(&emma), &Typed { rating: Some(Stars::of(0.5)), ..rated.typed() }, 11).unwrap();
        assert_eq!(replica.book_fields(&emma).unwrap()["rating"], 0.5);
        replica.rate_book(&emma, Some(Stars::of(4.0)), 11).unwrap();
        assert_eq!(replica.book_fields(&emma).unwrap()["rating"].to_string(), "4", "a whole number as before");
        let typed: Typed = serde_json::from_str(r#"{"title": "x", "rating": 2.5}"#).unwrap();
        assert_eq!(typed.rating, Some(Stars::of(2.5)));
        for stars in [5.5, 2.3, -1.0, 9.0] {
            assert_eq!(refused(replica.rate_book(&emma, Some(Stars::of(stars)), 13)), STARS);
            assert_eq!(
                refused(replica.save_book(None, &Typed { rating: Some(Stars::of(stars)), ..typed.clone() }, 13)),
                STARS
            );
        }
        replica.rate_book(&emma, Some(Stars::of(0.0)), 12).unwrap();
        assert_eq!(replica.book(&emma).unwrap().rating, None);
        assert_eq!(refused(replica.rate_book(&emma, Some(Stars::of(9.0)), 13)), STARS);
    }

    #[test]
    fn quotes_are_kept_with_their_book() {
        let mut replica = replica();
        let book = replica
            .save_book(None, &Typed { authors: vec!["Italo Calvino".into()], ..typed("Invisible Cities") }, 1)
            .unwrap();
        let other = replica.save_book(None, &typed("Other"), 1).unwrap();
        let first = replica
            .save_quote(None, &book, "  Cities, like dreams,\nare made of desires and fears. ", " 44 ", 2)
            .unwrap();
        let second = replica.save_quote(None, &book, "Memory is redundant.", "", 3).unwrap();
        let third = replica.save_quote(None, &other, "Something else.", "ch. 2", 4).unwrap();

        let quote = replica.quote(&first).unwrap();
        assert_eq!(
            (quote.text.as_str(), quote.page.as_str()),
            ("Cities, like dreams,\nare made of desires and fears.", "44")
        );
        assert_eq!(
            (quote.book.as_str(), quote.book_title.as_str(), quote.book_by.as_str()),
            (book.as_str(), "Invisible Cities", "Italo Calvino")
        );
        let ids = |quotes: Vec<Quote>| quotes.into_iter().map(|quote| quote.id).collect::<Vec<_>>();
        assert_eq!(ids(replica.quotes_of(&book)), [first.as_str(), second.as_str()]);
        assert_eq!(ids(replica.quotes("")), [third.as_str(), second.as_str(), first.as_str()]);
        assert_eq!(ids(replica.quotes("calvino DREAMS")), [first.as_str()]);
        assert_eq!((replica.book(&book).unwrap().quotes, replica.book_counts().quotes), (2, 3));

        // A quote stays with its book whatever is said when it is changed.
        replica.save_quote(Some(&second), &other, "Memory is redundant: it repeats signs.", "19", 5).unwrap();
        assert_eq!(replica.quote(&second).unwrap().book, book);
        assert_eq!(refused(replica.save_quote(None, &book, " \n", "", 6)), "a quote needs some words");
        assert!(
            refused(replica.save_quote(None, &book, "x", "somewhere in the middle of it", 6)).contains("20 letters")
        );
        assert!(matches!(replica.save_quote(None, "nothing", "x", "", 6), Err(Error::NotFound(_))));
        assert!(matches!(replica.save_quote(None, &first, "x", "", 6), Err(Error::NotFound(_))));

        // A quote in the bin on its own, and one that is there with its book.
        replica.trash_quote(&first, 7).unwrap();
        assert_eq!(ids(replica.quotes_of(&book)), [second.as_str()]);
        assert_eq!(ids(replica.quote_bin()), [first.as_str()]);
        replica.restore_quote(&first, 8).unwrap();
        assert_eq!(replica.quotes_of(&book).len(), 2);
        replica.trash_quote(&first, 9).unwrap();
        replica.trash_book(&other, 10).unwrap();
        assert_eq!(ids(replica.quotes("")), [second.as_str()]);
        assert_eq!(ids(replica.quote_bin()), [first.as_str()]);
        assert_eq!(replica.book_counts(), Counts { want: 1, reading: 0, read: 0, quotes: 1, photos: 0, binned: 2 });

        // Emptying the bin takes the book with its quote, and the lone quote.
        assert_eq!(replica.empty_book_bin(11).unwrap(), 2);
        assert!(replica.quote(&third).is_none() && replica.quote(&first).is_none() && replica.book(&other).is_none());
        assert_eq!(ids(replica.quotes("")), [second.as_str()]);
    }

    #[test]
    fn a_cover_is_a_small_picture_of_its_own() {
        let mut replica = replica();
        let id = replica.save_book(None, &typed("Dune"), 1).unwrap();
        assert!(replica.book_cover(&id).is_none());
        replica.set_book_cover(&id, JPEG, 2).unwrap();
        let first = replica.book(&id).unwrap().cover;
        assert!(!first.is_empty());
        let cover = replica.book_cover(&id).unwrap();
        assert_eq!((cover.mime, cover.bytes.as_slice()), ("image/jpeg", JPEG));
        assert_eq!(cover.data_url(), format!("data:image/jpeg;base64,{}", BASE64.encode(JPEG)));

        // Another cover takes its place, under another name; the book is not touched.
        let before = replica.book(&id).unwrap().updated_at;
        replica.set_book_cover(&id, PNG, 3).unwrap();
        let book = replica.book(&id).unwrap();
        assert!(book.cover != first && book.updated_at == before);
        assert_eq!(replica.book_cover(&id).unwrap().mime, "image/png");
        assert_eq!(replica.belonging(COVER, &id).len(), 1);

        assert_eq!(refused(replica.set_book_cover(&id, b"<svg/>", 4)), "a cover is a JPEG, PNG or WebP picture");
        let mut heavy = JPEG.to_vec();
        heavy.resize(COVER_LIMIT + 1, 0);
        assert_eq!(refused(replica.set_book_cover(&id, &heavy, 4)), "a cover takes 120 KB at most");
        assert!(matches!(replica.set_book_cover("nothing", JPEG, 4), Err(Error::NotFound(_))));

        replica.remove_book_cover(&id, 5).unwrap();
        assert!(replica.book_cover(&id).is_none() && replica.book(&id).unwrap().cover.is_empty());

        // A cover goes with its book when the bin is emptied, and not before.
        replica.set_book_cover(&id, JPEG, 6).unwrap();
        replica.trash_book(&id, 7).unwrap();
        assert!(replica.book_cover(&id).is_some());
        replica.empty_book_bin(8).unwrap();
        assert!(replica.live_items().next().is_none());
    }

    #[test]
    fn a_form_left_open_does_not_undo_what_synced_meanwhile() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let first = Typed { genres: vec!["Essays".into()], notes: "Woods.".into(), ..typed("Walden") };
        let id = a.save_book(None, &first, 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // A form opens here, and holds the book as it is now.
        let form = Typed { readings: None, ..a.book(&id).unwrap().typed() };
        // Meanwhile the other device gives the book a genre and a publisher, and this one hears of it.
        let there =
            Typed { genres: vec!["Essays".into(), "Nature".into()], publisher: "Ticknor".into(), ..form.clone() };
        b.save_book(Some(&id), &there, 10).unwrap();
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        // The form changed the notes and says it left the rest alone: the rest is as it is now.
        let untouched: Vec<String> =
            TYPED_FIELDS.iter().filter(|field| **field != "notes").map(|f| f.to_string()).collect();
        a.save_book(Some(&id), &Typed { notes: "Simplify.".into(), untouched: untouched.clone(), ..form.clone() }, 20)
            .unwrap();
        sync(&mut a, &mut server);
        let outcome = sync(&mut b, &mut server);
        assert!(outcome.conflicts.is_empty());
        for replica in [&a, &b] {
            let book = replica.book(&id).unwrap();
            assert_eq!(book.genres, ["Essays", "Nature"]);
            assert_eq!(
                (book.publisher.as_str(), book.notes.as_str(), book.title.as_str()),
                ("Ticknor", "Simplify.", "Walden")
            );
        }
        // What is left alone is not looked at: only what was typed can be refused.
        let odd =
            Typed { title: String::new(), year: "long ago".into(), notes: "Still.".into(), untouched, ..form.clone() };
        a.save_book(Some(&id), &odd, 21).unwrap();
        assert_eq!((a.book(&id).unwrap().title.as_str(), a.book(&id).unwrap().notes.as_str()), ("Walden", "Still."));
        // A form that says nothing of it writes all it holds, and a new book has nothing to leave alone.
        a.save_book(Some(&id), &form, 22).unwrap();
        assert_eq!(
            (a.book(&id).unwrap().genres, a.book(&id).unwrap().publisher),
            (vec!["Essays".to_string()], String::new())
        );
        let new = Typed { untouched: vec!["title".into()], ..typed("Civil Disobedience") };
        let other = a.save_book(None, &new, 23).unwrap();
        assert_eq!(a.book(&other).unwrap().title, "Civil Disobedience");
    }

    #[test]
    fn a_genre_two_devices_gave_a_book_at_once_is_one_genre() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.save_book(None, &typed("Dune"), 1).unwrap();
        for other in ["Solaris", "Foundation"] {
            a.save_book(None, &Typed { genres: vec!["science fiction".into()], ..typed(other) }, 1).unwrap();
        }
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        let genre = |name: &str| Typed { genres: vec![name.into()], readings: None, ..typed("Dune") };
        a.save_book(Some(&id), &genre("Science fiction"), 10).unwrap();
        b.save_book(Some(&id), &genre("Science Fiction"), 11).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        for replica in [&a, &b] {
            // Both spellings are stored; the book is of one genre, and counts once in it.
            assert_eq!(replica.book(&id).unwrap().genres.len(), 1);
            let genres: Vec<(String, usize)> = replica.book_genres().into_iter().map(|g| (g.genre, g.count)).collect();
            // It is written the way most books write it, whichever way this one does.
            assert_eq!(genres, [("Science fiction".to_string(), 3)]);
            let listing = Listing { genre: "SCIENCE FICTION".into(), ..Listing::default() };
            assert_eq!(replica.list_books(&listing).len(), 3);
            // However a genre is written, it is the one the list of genres has.
            assert_eq!(replica.book_genre("science FICTION").as_deref(), Some("Science fiction"));
            assert_eq!(replica.book_genre("Science"), None);
        }
        // More genres than a book may have, or one too long, are refused: nothing typed goes missing unseen.
        let many = Typed { genres: (0..11).map(|n| format!("Genre {n}")).collect(), readings: None, ..typed("Dune") };
        assert!(
            matches!(a.save_book(Some(&id), &many, 20), Err(Error::Refused(why)) if why.starts_with("a book has 10 genres at most"))
        );
        let long = Typed { genres: vec!["x".repeat(41)], readings: None, ..typed("Dune") };
        assert!(
            matches!(a.save_book(Some(&id), &long, 20), Err(Error::Refused(why)) if why.starts_with("a genre is named in 40 letters at most"))
        );
        assert_eq!(a.book(&id).unwrap().genres.len(), 1);
    }

    #[test]
    fn two_devices_reading_in_a_book_at_once_merge() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.save_book(None, &Typed { pages: Some(500), ..typed("Anna Karenina") }, 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);

        // Started on both, a day apart, tagged here and noted there.
        a.start_reading(&id, "2026-03-02", 10).unwrap();
        b.start_reading(&id, "2026-03-01", 11).unwrap();
        a.save_book(
            Some(&id),
            &Typed { tags: vec!["russian".into()], readings: None, ..a.book(&id).unwrap().typed() },
            12,
        )
        .unwrap();
        b.save_book(
            Some(&id),
            &Typed { notes: "Happy families.".into(), readings: None, ..b.book(&id).unwrap().typed() },
            13,
        )
        .unwrap();
        sync(&mut a, &mut server);
        let outcome = sync(&mut b, &mut server);
        assert!(outcome.conflicts.is_empty() && b.book_sync_notice(&outcome).is_empty());
        sync(&mut a, &mut server);
        for replica in [&a, &b] {
            let book = replica.book(&id).unwrap();
            assert_eq!(
                (book.status, book.readings.len()),
                (Status::Reading, 1),
                "one reading, begun on the earlier day"
            );
            assert_eq!(book.started.as_deref(), Some("2026-03-01"));
            assert_eq!(
                (book.tags.as_slice(), book.notes.as_str()),
                (["russian".to_string()].as_slice(), "Happy families.")
            );
        }

        // Read on in both: the page is the later one.
        a.set_book_page(&id, Some(80), 20).unwrap();
        b.set_book_page(&id, Some(120), 21).unwrap();
        sync(&mut a, &mut server);
        assert!(sync(&mut b, &mut server).conflicts.is_empty());
        sync(&mut a, &mut server);
        assert_eq!((a.book(&id).unwrap().page, b.book(&id).unwrap().page), (Some(120), Some(120)));

        // Finished on both, a day apart: read once, on the later day.
        a.finish_reading(&id, "2026-04-01", 30).unwrap();
        b.finish_reading(&id, "2026-04-02", 31).unwrap();
        sync(&mut a, &mut server);
        assert!(sync(&mut b, &mut server).conflicts.is_empty());
        sync(&mut a, &mut server);
        for replica in [&a, &b] {
            let book = replica.book(&id).unwrap();
            assert_eq!((book.status, book.times_read, book.finished.as_deref()), (Status::Read, 1, Some("2026-04-02")));
        }

        // A quote on each, and a cover on each: both quotes, one cover.
        a.save_quote(None, &id, "All happy families are alike.", "1", 40).unwrap();
        b.save_quote(None, &id, "Vengeance is mine.", "", 41).unwrap();
        a.set_book_cover(&id, JPEG, 42).unwrap();
        b.set_book_cover(&id, PNG, 43).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        for replica in [&a, &b] {
            assert_eq!(replica.quotes_of(&id).len(), 2);
            assert_eq!(replica.book_cover(&id).unwrap().mime, "image/png", "the one set last");
        }
        assert_eq!(a.book(&id).unwrap().cover, b.book(&id).unwrap().cover);
        // Setting it once more leaves one item.
        a.set_book_cover(&id, JPEG, 50).unwrap();
        assert_eq!(a.belonging(COVER, &id).len(), 1);

        // Rated differently on both: that takes choosing, so both are kept.
        a.rate_book(&id, Some(Stars::of(5.0)), 60).unwrap();
        b.rate_book(&id, Some(Stars::of(3.0)), 61).unwrap();
        sync(&mut a, &mut server);
        let outcome = sync(&mut b, &mut server);
        assert_eq!(outcome.conflicts.len(), 1);
        assert!(b.book_sync_notice(&outcome).starts_with("A book or a quote was changed on two devices"));
        assert_eq!(b.books(None, "", "").len(), 2);
    }

    #[test]
    fn a_book_deleted_elsewhere_leaves_what_was_added_meanwhile() {
        let (mut server, mut a, mut b) = (MemoryServer::default(), Replica::new(KEY), Replica::new(KEY));
        let id = a.save_book(None, &typed("Lost"), 1).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        a.trash_book(&id, 2).unwrap();
        a.empty_book_bin(3).unwrap();
        let quote = b.save_quote(None, &id, "Kept all the same.", "", 4).unwrap();
        b.set_book_cover(&id, JPEG, 5).unwrap();
        sync(&mut a, &mut server);
        sync(&mut b, &mut server);
        sync(&mut a, &mut server);
        for replica in [&a, &b] {
            assert!(replica.book(&id).is_none());
            // The quote is still a quote, of a book that is gone.
            let kept = replica.quotes("");
            assert_eq!((kept.len(), kept[0].id.as_str(), kept[0].book_title.as_str()), (1, quote.as_str(), ""));
        }
        assert!(a.export_books_json().contains("\"quotesWithoutBook\": [\n    {"));
        // The cover shows nowhere. The device that set it was handed the
        // book's deletion, and drops it; so does the one that deleted the book.
        assert_eq!(b.drop_lost_book_parts(6).unwrap(), 1);
        a.empty_book_bin(6).unwrap();
        assert!(a.live_items().all(|(_, content, _)| content.kind != COVER));
        assert_eq!(a.quotes("").len(), 1);
    }

    #[test]
    fn a_book_is_looked_up_by_isbn_or_by_words() {
        // An ISBN is asked of two places: the book itself, and the search, for its language.
        let requests = lookup_requests(" 978-0-14-044913-6 ").unwrap();
        assert_eq!(requests.len(), 2);
        let request = &requests[0];
        assert_eq!(
            (request.method, request.url.as_str(), &request.token, &request.body),
            (
                "GET",
                "https://openlibrary.org/api/books?bibkeys=ISBN:9780140449136&format=json&jscmd=data",
                &None,
                &None
            )
        );
        assert!(requests[1]
            .url
            .starts_with("https://openlibrary.org/search.json?q=isbn:9780140449136&limit=1&fields="));
        assert!(requests[1].url.ends_with(",editions.language,subject"));
        assert!(lookup_requests("0-14-044913-2").unwrap()[0].url.contains("ISBN:0140449132&"));
        assert!(lookup_requests("080442957x").unwrap()[0].url.contains("ISBN:080442957X&"));
        assert_eq!(refused(lookup_requests("9780140449137")), "“9780140449137” is no ISBN: one of its digits is wrong");
        let requests = lookup_requests("  crime &  punishment ").unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0]
            .url
            .starts_with("https://openlibrary.org/search.json?q=crime%20%26%20punishment&limit=12&fields=key,title,"));
        assert_eq!(refused(lookup_requests("  ")), "type an ISBN, or some words of the title");

        let mut replica = replica();
        let answer = |body: &str| [Response { status: 200, body: body.into() }];
        let by_isbn = r#"{"ISBN:0140449132": {"title": "Crime and punishment", "subtitle": " a novel ",
            "authors": [{"url": "x", "name": "Fyodor Dostoyevsky"}, {"name": " David  McDuff"}],
            "number_of_pages": 671, "publishers": [{"name": "Penguin"}, {"name": "Other"}],
            "publish_date": "March 1, 2003",
            "subjects": [{"name": "Crime", "url": "u"}, {"name": "Russian fiction"}, {"name": "Murder"},
                         {"name": "Classic Literature"}, {"name": "Saint Petersburg (Russia)"}],
            "cover": {"small": "https://covers.openlibrary.org/b/id/1-S.jpg", "large": "https://covers.openlibrary.org/b/id/1-L.jpg"}}}"#;
        let found = replica.read_book_lookup(&answer(by_isbn)).unwrap();
        assert_eq!(
            found,
            [Found {
                title: "Crime and punishment: a novel".into(),
                authors: vec!["Fyodor Dostoyevsky".into(), "David McDuff".into()],
                publisher: "Penguin".into(),
                year: "2003".into(),
                pages: Some(671),
                isbn: "9780140449136".into(),
                language: String::new(),
                genres: vec!["Crime".into(), "Classics".into(), "Fiction".into()],
                cover_url: "https://covers.openlibrary.org/b/id/1-L.jpg".into(),
                known: None,
            }]
        );
        // The search says which language that edition is in; where it does
        // not answer, the book is found all the same.
        let searched = |language: &str| Response {
            status: 200,
            body: format!(
                r#"{{"docs": [{{"title": "Преступление и наказание", "language": ["rus", "eng", "ita"],
                    "subject": ["Psychological suspense", "Russian fiction"],
                    "editions": {{"docs": [{{"title": "Crime and Punishment", "language": {language}}}]}}}}]}}"#
            ),
        };
        let both = |second: Response| replica.read_book_lookup(&[answer(by_isbn)[0].clone(), second]).unwrap();
        let with_language = both(searched(r#"["eng"]"#));
        assert_eq!((with_language.len(), with_language[0].language.as_str()), (1, "English"));
        assert_eq!(with_language[0].title, "Crime and punishment: a novel");
        assert_eq!(both(searched(r#"["ita", "ger", "ita", "und", "xyz", "fre"]"#))[0].language, "Italian, German, xyz");
        assert_eq!(both(searched("[]"))[0].language, "");
        assert_eq!(both(Response { status: 503, body: String::new() })[0].language, "");
        assert_eq!(both(Response { status: 0, body: String::new() })[0].title, "Crime and punishment: a novel");
        // A book only the search knows is the one it found.
        let only_searched = replica.read_book_lookup(&[answer("{}")[0].clone(), searched(r#"["rus"]"#)]).unwrap();
        assert_eq!(
            (only_searched.len(), only_searched[0].title.as_str(), only_searched[0].language.as_str()),
            (1, "Crime and Punishment", "Russian")
        );
        assert_eq!(found[0].typed().language, "");
        assert_eq!(with_language[0].typed().language, "English");
        // The genres are those its own answer names; the search's only where it names none.
        assert_eq!(with_language[0].typed().genres, ["Crime", "Classics", "Fiction"]);
        assert_eq!(only_searched[0].genres, ["Thriller", "Fiction"]);
        let bare = r#"{"ISBN:9780140449136": {"title": "T"}}"#;
        let filled = replica.read_book_lookup(&[answer(bare)[0].clone(), searched(r#"["rus"]"#)]).unwrap();
        assert_eq!(
            (filled[0].title.as_str(), filled[0].genres.as_slice()),
            ("T", ["Thriller".to_string(), "Fiction".to_string()].as_slice())
        );
        // What it found fills in the form of a new book, and is known from then on.
        let id = replica.save_book(None, &found[0].typed(), 1).unwrap();
        assert_eq!(replica.book(&id).unwrap().isbn, "9780140449136");
        assert_eq!(replica.read_book_lookup(&answer(by_isbn)).unwrap()[0].known.as_deref(), Some(id.as_str()));
        // A cover anywhere else is not fetched, and a book nobody knows is no book.
        let elsewhere = r#"{"ISBN:9780140449136": {"title": "T", "cover": {"large": "https://example.org/x.jpg"}, "number_of_pages": 0}}"#;
        let found = replica.read_book_lookup(&answer(elsewhere)).unwrap();
        assert_eq!((found[0].cover_url.as_str(), found[0].pages, found[0].year.as_str()), ("", None, ""));
        assert!(replica.read_book_lookup(&answer("{}")).unwrap().is_empty());

        let by_words = r#"{"numFound": 2, "docs": [
            {"author_name": ["Фёдор Достоевский", "Фёдор Достоевский"], "cover_i": 9411873, "first_publish_year": 1866,
             "key": "/works/OL166894W", "number_of_pages_median": 520, "title": "Преступление и наказание",
             "editions": {"numFound": 1181, "docs": [{"title": "Crime and Punishment", "cover_i": 12622046,
               "publisher": ["Standard Ebooks"], "isbn": ["0140449132", "9780140449136", "nonsense"],
               "language": ["eng"]}]}, "language": ["rus", "eng", "fre"],
             "subject": ["Crime", "Fiction, psychological", "Detective and mystery stories", "Mystery fiction"]},
            {"title": "Crime and Punishment Notes", "author_name": ["James L. Roberts"]},
            {"author_name": ["Nobody"]}]}"#;
        let found = replica.read_book_lookup(&answer(by_words)).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].title.as_str(), found[0].authors.as_slice()),
            ("Crime and Punishment", ["Фёдор Достоевский".to_string()].as_slice())
        );
        assert_eq!(
            (found[0].publisher.as_str(), found[0].year.as_str(), found[0].pages),
            ("Standard Ebooks", "1866", Some(520))
        );
        assert_eq!(
            (found[0].isbn.as_str(), found[0].cover_url.as_str()),
            ("9780140449136", "https://covers.openlibrary.org/b/id/12622046-L.jpg")
        );
        assert_eq!(found[0].known.as_deref(), Some(id.as_str()), "the same ISBN");
        assert_eq!(found[0].language, "English", "the edition's, not every language of the work");
        assert_eq!(found[0].genres, ["Mystery", "Crime", "Fiction"]);
        assert_eq!(
            found[1],
            Found {
                title: "Crime and Punishment Notes".into(),
                authors: vec!["James L. Roberts".into()],
                ..Found::default()
            }
        );
        // The same title by the same author is known too, but not from the bin.
        let notes = replica
            .save_book(
                None,
                &Typed { authors: vec!["james l. roberts".into()], ..typed("crime and punishment notes") },
                2,
            )
            .unwrap();
        assert_eq!(replica.read_book_lookup(&answer(by_words)).unwrap()[1].known.as_deref(), Some(notes.as_str()));
        replica.trash_book(&notes, 3).unwrap();
        assert_eq!(replica.read_book_lookup(&answer(by_words)).unwrap()[1].known, None);

        let failed =
            |status: u16, body: &str| replica.read_book_lookup(&[Response { status, body: body.into() }]).unwrap_err();
        let offline = failed(0, "");
        assert!(offline.unreachable && offline.message.starts_with("Open Library cannot be reached."));
        assert_eq!(failed(503, "").message, "Open Library answered with an error (503).");
        assert_eq!(failed(200, "<html>").message, "Open Library’s answer could not be read.");
        assert_eq!(failed(200, "[]").message, "Open Library’s answer could not be read.");
        assert!(replica.read_book_lookup(&[]).unwrap_err().unreachable);
    }

    #[test]
    fn isbns_are_checked_and_made_long() {
        assert_eq!(isbn_of("0-306-40615-2").as_deref(), Some("0306406152"));
        assert_eq!(isbn_of(" 978 0 306 40615 7").as_deref(), Some("9780306406157"));
        assert_eq!(isbn_of("080442957x").as_deref(), Some("080442957X"));
        assert!(isbn_of("X234567890").is_none() && isbn_of("12345678901").is_none() && isbn_of("crime").is_none());
        assert!(isbn_checks("0306406152") && isbn_checks("9780306406157") && isbn_checks("080442957X"));
        assert!(!isbn_checks("0306406153") && !isbn_checks("9780306406158"));
        assert_eq!(isbn13("0306406152"), "9780306406157");
        assert_eq!(isbn13("080442957X"), "9780804429573");
        assert_eq!(isbn13("9780306406157"), "9780306406157");
        assert_eq!(
            (year_in("March 1, 2003"), year_in("1866"), year_in("c1999."), year_in("12345"), year_in("")),
            ("2003".into(), "1866".into(), "1999".into(), String::new(), String::new())
        );
    }

    #[test]
    fn all_books_are_exported_as_json_but_for_the_bin_and_the_covers() {
        let mut replica = replica();
        assert_eq!(
            serde_json::from_str::<Value>(&replica.export_books_json()).unwrap(),
            json!({ "format": "mybooks", "version": 1, "books": [], "quotesWithoutBook": [], "views": [] })
        );
        let filled = Typed {
            authors: vec!["Frank Herbert".into()],
            publisher: "Chilton".into(),
            year: "1965".into(),
            pages: Some(412),
            isbn: "9780441172719".into(),
            language: "English".into(),
            genres: vec!["Science fiction".into()],
            tags: vec!["scifi".into()],
            rating: Some(Stars::of(4.0)),
            notes: "Spice.".into(),
            ..typed("Dune")
        };
        let dune = replica.save_book(None, &filled, 1_700_000_000_000).unwrap();
        replica.finish_reading(&dune, "", 1_700_000_000_001).unwrap();
        replica.start_reading(&dune, "2026-01-02", 1_700_000_000_002).unwrap();
        replica.set_book_page(&dune, Some(40), 1_700_000_000_003).unwrap();
        replica.set_book_cover(&dune, JPEG, 1_700_000_000_004).unwrap();
        let quote = replica.save_quote(None, &dune, "Fear is the mind-killer.", "8", 1_700_000_000_005).unwrap();
        let binned = replica.save_book(None, &typed("Binned"), 1_700_000_000_006).unwrap();
        replica.trash_book(&binned, 1_700_000_000_007).unwrap();
        let long = r#"{"kind":"group","op":"and","not":false,"items":[{"kind":"cond","field":"pages","cmp":"gt","not":false,"value":"400"}]}"#;
        let view = replica
            .save_book_view(None, &TypedView::whole("Long ones", long, Sort::Pages, true), 1_700_000_000_008)
            .unwrap();

        let text = replica.export_books_json();
        assert!(text.starts_with("{\n  \"format\": \"mybooks\",\n  \"version\": 1,\n  \"books\": ["));
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({
                "format": "mybooks",
                "version": 1,
                "books": [{
                    "id": dune,
                    "title": "Dune",
                    "authors": ["Frank Herbert"],
                    "publisher": "Chilton",
                    "year": "1965",
                    "pages": 412,
                    "isbn": "9780441172719",
                    "language": "English",
                    "genres": ["Science fiction"],
                    "tags": ["scifi"],
                    "status": "reading",
                    "rating": 4,
                    "notes": "Spice.",
                    "page": 40,
                    "readings": [
                        { "start": null, "finish": null, "done": true },
                        { "start": "2026-01-02", "finish": null, "done": false },
                    ],
                    "quotes": [{
                        "id": quote,
                        "text": "Fear is the mind-killer.",
                        "page": "8",
                        "created": "2023-11-14T22:13:20.005Z",
                        "updated": "2023-11-14T22:13:20.005Z",
                    }],
                    "created": "2023-11-14T22:13:20.000Z",
                    "updated": "2023-11-14T22:13:20.003Z",
                }],
                "quotesWithoutBook": [],
                "views": [{
                    "id": view,
                    "name": "Long ones",
                    "search": "pages > 400",
                    "query": serde_json::from_str::<Value>(long).unwrap(),
                    "sort": "pages",
                    "descending": true,
                }],
            })
        );
    }

    #[test]
    fn books_and_the_other_apps_do_not_see_each_other() {
        use crate::replica::Conflict;
        let mut replica = replica();
        let note = replica.create_note("A note", "x", &[], 1).unwrap();
        let task =
            replica.save_task(None, &crate::tasks::Typed { title: "A task".into(), ..Default::default() }, 1).unwrap();
        let book = replica.save_book(None, &typed("A book"), 1).unwrap();
        let quote = replica.save_quote(None, &book, "A quote", "", 1).unwrap();
        replica.set_book_cover(&book, JPEG, 1).unwrap();
        let cover = replica.belonging(COVER, &book).remove(0);
        assert_eq!((replica.notes().len(), replica.every_book().len(), replica.every_quote().len()), (1, 1, 1));
        assert!(replica.logins().is_empty() && replica.contacts().is_empty());
        assert!(replica.book(&note).is_none() && replica.book(&quote).is_none() && replica.quote(&book).is_none());
        assert!(replica.task(&book).is_none() && replica.note(&book).is_none());
        assert!(replica.trash_book(&task, 2).is_err() && replica.trash_quote(&book, 2).is_err());
        assert!(
            replica.set_book_cover(&note, JPEG, 2).is_err() && replica.save_quote(None, &note, "x", "", 2).is_err()
        );

        // Each bin is emptied on its own.
        replica.trash(&note, 3).unwrap();
        replica.trash_task(&task, 3).unwrap();
        replica.trash_book(&book, 3).unwrap();
        assert_eq!(replica.empty_bin(4).unwrap(), 1);
        assert_eq!((replica.task_bin().len(), replica.book_bin().len()), (1, 1));
        assert_eq!(replica.empty_task_bin(5).unwrap(), 1);
        assert_eq!(replica.book_bin().len(), 1);
        replica.restore_book(&book, 6).unwrap();

        // And each app says only what is its own about a sync.
        let conflict = |id: &String| crate::SyncOutcome {
            conflicts: vec![Conflict { id: id.clone(), copy_id: id.clone() }],
            ..Default::default()
        };
        let said = |outcome: crate::SyncOutcome| {
            (
                replica.note_sync_notice(&outcome),
                replica.login_sync_notice(&outcome),
                replica.task_sync_notice(&outcome),
                replica.contact_sync_notice(&outcome),
                replica.book_sync_notice(&outcome),
            )
        };
        for id in [&book, &quote] {
            let (notes, logins, tasks, contacts, books) = said(conflict(id));
            assert!(notes.is_empty() && logins.is_empty() && tasks.is_empty() && contacts.is_empty());
            assert!(books.starts_with("A book or a quote was changed on two devices"));
        }
        // Two covers at once are nobody's news.
        let (notes, logins, tasks, contacts, books) = said(conflict(&cover));
        assert!(notes.is_empty() && logins.is_empty() && tasks.is_empty() && contacts.is_empty() && books.is_empty());
        let (notes, _, tasks, _, books) =
            said(crate::SyncOutcome { refused: vec![cover.clone()], ..Default::default() });
        assert!(notes.is_empty() && tasks.is_empty() && books.contains("of a book that"));
        let (notes, _, _, _, books) = said(conflict(&note));
        assert!(books.is_empty() && notes.starts_with("A note was changed"));
        let (notes, _, _, _, books) = said(crate::SyncOutcome { server_rolled_back: true, ..Default::default() });
        assert!(notes == books && books.starts_with("The server had lost recent changes"));
    }
}
