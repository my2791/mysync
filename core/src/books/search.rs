//! How books are put in order, searched and kept as views: the order a
//! reader chooses, a search made of conditions on what a book says, and a
//! search saved under a name.
//!
//! A search is the same tree the notes have (`notes::Query`), over what a
//! book has instead: a group joins its lines with AND or OR, and a line
//! looks at one field.

use super::{genres, one_line, Book, Status};
use crate::merge::Fields;
use crate::notes::{clean_tag, Cmp, Op};
use crate::{Error, Replica, Result};
use serde::Serialize;
use serde_json::Value;

/// A search saved under a name.
pub(super) const VIEW: &str = "bookview";
/// How deep a search goes at most: its outermost group is at 0, what is
/// in that at 1, and so on. A line this deep is the deepest there is, so a
/// group that is to hold one is at `QUERY_DEPTH - 1` at most.
pub const QUERY_DEPTH: usize = 8;
const NAME_LENGTH: usize = 60;

/// The order books are listed in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    /// As the shelf has them: what is being read by when it was started,
    /// what has been read by when it was finished, and so on.
    #[default]
    Shelf,
    Title,
    /// By the family name of the first author.
    Author,
    Year,
    Pages,
    Rating,
    /// By when the book was added.
    Added,
    /// By the day it was last finished.
    Finished,
}

impl Sort {
    /// The order of that name; the shelf's own for any other.
    pub fn named(name: &str) -> Sort {
        match name {
            "title" => Sort::Title,
            "author" => Sort::Author,
            "year" => Sort::Year,
            "pages" => Sort::Pages,
            "rating" => Sort::Rating,
            "added" => Sort::Added,
            "finished" => Sort::Finished,
            _ => Sort::Shelf,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Sort::Shelf => "shelf",
            Sort::Title => "title",
            Sort::Author => "author",
            Sort::Year => "year",
            Sort::Pages => "pages",
            Sort::Rating => "rating",
            Sort::Added => "added",
            Sort::Finished => "finished",
        }
    }
}

/// What a book is sorted by: a number, or words.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Number(i64),
    Words(String),
}

/// The family name first: "guin ursula k. le guin". Only a guess, as good
/// as "the last word is the family name" is.
fn by_family_name(author: &str) -> String {
    let name = author.to_lowercase();
    format!("{} {name}", name.split_whitespace().next_back().unwrap_or_default())
}

fn key(book: &Book, sort: Sort) -> Option<Key> {
    match sort {
        Sort::Shelf => None,
        Sort::Title => Some(Key::Words(book.title.to_lowercase())),
        Sort::Author => book.authors.first().map(|author| Key::Words(by_family_name(author))),
        Sort::Year => book.year.parse().ok().map(Key::Number),
        Sort::Pages => book.pages.map(|pages| Key::Number(pages.into())),
        Sort::Rating => book.rating.map(|stars| Key::Number(stars.halves().into())),
        Sort::Added => Some(Key::Number(book.created_at)),
        Sort::Finished => book.finished.clone().map(Key::Words),
    }
}

/// Books in the order asked for. Those that lack what they are sorted by,
/// a book without a year among books by year, come last whichever way
/// round, by title; so do books that are equal in it.
pub(super) fn sorted(books: Vec<Book>, shelf: Option<Status>, sort: Sort, descending: bool) -> Vec<Book> {
    if sort == Sort::Shelf {
        return super::in_order(books, shelf);
    }
    let title = |book: &Book| (book.title.to_lowercase(), book.id.clone());
    let (mut known, mut unknown): (Vec<(Key, Book)>, Vec<Book>) = (Vec::new(), Vec::new());
    for book in books {
        match key(&book, sort) {
            Some(key) => known.push((key, book)),
            None => unknown.push(book),
        }
    }
    known.sort_by(|(a, book_a), (b, book_b)| {
        let order = if descending { b.cmp(a) } else { a.cmp(b) };
        order.then_with(|| title(book_a).cmp(&title(book_b)))
    });
    unknown.sort_by_cached_key(title);
    known.into_iter().map(|(_, book)| book).chain(unknown).collect()
}

/// What a line of a search looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    /// Anything written about the book.
    Any,
    Title,
    Author,
    Publisher,
    Language,
    Genre,
    Tag,
    Notes,
    /// Where it stands: "want", "reading" or "read".
    Shelf,
    Year,
    Pages,
    /// Its stars. A book that is not rated has none, so no number fits it.
    Rating,
    /// How many times it was read to the end.
    TimesRead,
}

impl Field {
    fn named(name: Option<&str>) -> Field {
        match name {
            Some("title") => Field::Title,
            Some("author") => Field::Author,
            Some("publisher") => Field::Publisher,
            Some("language") => Field::Language,
            Some("genre") => Field::Genre,
            Some("tag") => Field::Tag,
            Some("notes") => Field::Notes,
            Some("shelf") => Field::Shelf,
            Some("year") => Field::Year,
            Some("pages") => Field::Pages,
            Some("rating") => Field::Rating,
            Some("timesread") => Field::TimesRead,
            _ => Field::Any,
        }
    }

    /// Whether the line compares a number rather than looking for words.
    fn counts(self) -> bool {
        matches!(self, Field::Year | Field::Pages | Field::Rating | Field::TimesRead)
    }
}

fn shelf_named(value: &str) -> Option<Status> {
    match value.trim().to_lowercase().as_str() {
        "want" => Some(Status::Want),
        "reading" => Some(Status::Reading),
        "read" => Some(Status::Read),
        _ => None,
    }
}

fn shelf_name(shelf: Status) -> &'static str {
    match shelf {
        Status::Want => "To read",
        Status::Reading => "Reading",
        Status::Read => "Read",
    }
}

/// A search: a tree of conditions on what a book says.
///
/// Words match when the field contains them, whatever the case; a tag and
/// a genre match when the book carries exactly that one. Year, pages,
/// rating and times read are compared (`cmp`) with the number in the
/// value, a whole one but for the stars of a rating (`3.5`), and a book
/// that lacks the number fits no comparison. A line
/// without a value, and a group without any, is left out rather than
/// matching nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Query {
    Group {
        op: Op,
        not: bool,
        items: Vec<Query>,
    },
    Cond {
        field: Field,
        /// Set on the lines that compare a number, and only on those.
        #[serde(skip_serializing_if = "Option::is_none")]
        cmp: Option<Cmp>,
        not: bool,
        value: String,
    },
}

fn number(value: &str) -> Option<usize> {
    value.trim().parse().ok()
}

/// So many stars, as typed: `4`, `3.5`, and `3,5` where a half is written
/// so. In hundredths of a star, which is finer than a rating gets: more
/// than 3.7 stars is 4 and up.
fn stars(value: &str) -> Option<usize> {
    let stars: f64 = value.trim().replace(',', ".").parse().ok()?;
    (0.0..=1000.0).contains(&stars).then(|| (stars * 100.0).round() as usize)
}

/// The number a line compares with, if one is written in it.
fn wanted(field: Field, value: &str) -> Option<usize> {
    if field == Field::Rating {
        stars(value)
    } else {
        number(value)
    }
}

impl Query {
    /// A stored search, checked; `None` when it is not one. Parts that make
    /// no sense are dropped, and whatever is unknown reads as the default.
    /// A search that goes deeper than searches go is none: with the lines
    /// that are too deep left out it would find books it says it does not.
    pub fn parse(json: &str) -> Option<Query> {
        Query::of(&serde_json::from_str(json).ok()?)
    }

    /// The same, of JSON that is already read.
    pub fn of(value: &Value) -> Option<Query> {
        if Query::too_deep(value) {
            return None;
        }
        let query = Query::tidy(value)?;
        matches!(query, Query::Group { .. }).then_some(query)
    }

    /// Whether a search has something in it deeper than searches go.
    pub fn too_deep(value: &Value) -> bool {
        fn deepest(node: &Value, depth: usize) -> usize {
            let items = node.get("items").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            // No need to go on once it is too deep: what was sent may go any depth.
            if depth > QUERY_DEPTH {
                return depth;
            }
            items.iter().map(|item| deepest(item, depth + 1)).max().unwrap_or(depth)
        }
        deepest(value, 0) > QUERY_DEPTH
    }

    fn tidy(node: &Value) -> Option<Query> {
        let not = node.get("not").and_then(Value::as_bool).unwrap_or(false);
        match node.get("kind")?.as_str()? {
            "group" => Some(Query::Group {
                op: if node.get("op").and_then(Value::as_str) == Some("or") { Op::Or } else { Op::And },
                not,
                items: node.get("items")?.as_array()?.iter().filter_map(Query::tidy).collect(),
            }),
            "cond" => {
                let field = Field::named(node.get("field").and_then(Value::as_str));
                let cmp = field.counts().then(|| match node.get("cmp").and_then(Value::as_str) {
                    Some("lt") => Cmp::Lt,
                    Some("gt") => Cmp::Gt,
                    Some("le") => Cmp::Le,
                    Some("ge") => Cmp::Ge,
                    _ => Cmp::Eq,
                });
                Some(Query::Cond { field, cmp, not, value: node.get("value")?.as_str()?.into() })
            }
            _ => None,
        }
    }

    /// Whether the search has no line with a value yet.
    pub fn is_blank(&self) -> bool {
        match self {
            Query::Group { items, .. } => items.iter().all(Query::is_blank),
            Query::Cond { field, value, .. } if field.counts() => wanted(*field, value).is_none(),
            Query::Cond { field: Field::Shelf, value, .. } => shelf_named(value).is_none(),
            Query::Cond { value, .. } => value.trim().is_empty(),
        }
    }

    pub fn matches(&self, book: &Book) -> bool {
        self.evaluate(book) != Some(false)
    }

    /// `None` when this part says nothing.
    fn evaluate(&self, book: &Book) -> Option<bool> {
        let (result, not) = match self {
            Query::Group { op, not, items } => {
                let mut parts = items.iter().filter_map(|item| item.evaluate(book)).peekable();
                parts.peek()?;
                (if *op == Op::Or { parts.any(|part| part) } else { parts.all(|part| part) }, not)
            }
            Query::Cond { field, cmp, not, value } if field.counts() => {
                let wanted = wanted(*field, value)?;
                let have: Option<usize> = match field {
                    Field::Year => book.year.parse().ok(),
                    Field::Pages => book.pages.map(|pages| pages as usize),
                    Field::Rating => book.rating.map(|stars| usize::from(stars.halves()) * 50),
                    _ => Some(book.times_read),
                };
                (have.is_some_and(|have| cmp.unwrap_or(Cmp::Eq).holds(have, wanted)), not)
            }
            Query::Cond { field: Field::Shelf, not, value, .. } => (book.status == shelf_named(value)?, not),
            Query::Cond { field, not, value, .. } => {
                let value = value.trim().to_lowercase();
                if value.is_empty() {
                    return None;
                }
                let within = |text: &str| text.to_lowercase().contains(&value);
                let found = match field {
                    Field::Tag => book.tags.contains(&clean_tag(&value)),
                    Field::Genre => book.genres.iter().any(|genre| genres::same(genre, &genres::clean(&value))),
                    Field::Title => within(&book.title),
                    Field::Author => book.authors.iter().any(|author| within(author)),
                    Field::Publisher => within(&book.publisher),
                    Field::Language => within(&book.language),
                    Field::Notes => within(&book.notes),
                    _ => book.has(&[value]),
                };
                (found, not)
            }
        };
        Some(result != *not)
    }

    /// The search in words: genre: Fantasy AND NOT (pages > 500 OR shelf: Read).
    pub fn describe(&self) -> String {
        self.words(true)
    }

    fn words(&self, top: bool) -> String {
        if self.is_blank() {
            return String::new();
        }
        let (text, not) = match self {
            Query::Group { op, not, items } => {
                let parts: Vec<String> =
                    items.iter().map(|item| item.words(false)).filter(|part| !part.is_empty()).collect();
                let text = parts.join(if *op == Op::Or { " OR " } else { " AND " });
                (if parts.len() > 1 && (*not || !top) { format!("({text})") } else { text }, not)
            }
            Query::Cond { field, cmp, not, value } => {
                let value = value.trim();
                let sign = cmp.unwrap_or(Cmp::Eq).sign();
                let text = match field {
                    Field::Year => format!("year {sign} {value}"),
                    Field::Pages => format!("pages {sign} {value}"),
                    Field::Rating => format!("stars {sign} {value}"),
                    Field::TimesRead => format!("times read {sign} {value}"),
                    Field::Shelf => format!("shelf: {}", shelf_named(value).map(shelf_name).unwrap_or_default()),
                    Field::Tag => format!("tag: {}", clean_tag(value)),
                    Field::Genre => format!("genre: {}", genres::clean(value)),
                    Field::Any => format!("“{value}”"),
                    Field::Title => format!("title: “{value}”"),
                    Field::Author => format!("author: “{value}”"),
                    Field::Publisher => format!("publisher: “{value}”"),
                    Field::Language => format!("language: “{value}”"),
                    Field::Notes => format!("notes: “{value}”"),
                };
                (text, not)
            }
        };
        if *not {
            format!("NOT {text}")
        } else {
            text
        }
    }
}

/// Which books to list, and in which order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// Those of a shelf; all of them without one.
    pub shelf: Option<Status>,
    /// Those that carry this tag, where one is named.
    pub tag: String,
    /// Those of this genre, where one is named.
    pub genre: String,
    /// Those with every word of this somewhere in them.
    pub text: String,
    /// Those a search finds.
    pub query: Option<Query>,
    pub sort: Sort,
    /// The other way round: Z to A, the most pages first.
    pub descending: bool,
}

impl Listing {
    /// A listing as the browser asks for one: `{ shelf, tag, genre, text,
    /// query, sort, descending }`, all of it optional. A `query` that is
    /// no search is an error rather than every book.
    pub fn parse(json: &str) -> Result<Listing> {
        let asked: Value =
            serde_json::from_str(json).map_err(|_| Error::Refused("that is no list of books to ask for".into()))?;
        let text = |name: &str| asked.get(name).and_then(Value::as_str).unwrap_or_default();
        let query = match asked.get("query").filter(|query| !query.is_null()) {
            Some(query) => Some(Query::of(query).ok_or_else(|| Error::Refused("that is no search".into()))?),
            None => None,
        };
        Ok(Listing {
            shelf: shelf_named(text("shelf")),
            tag: text("tag").into(),
            genre: text("genre").into(),
            text: text("text").into(),
            query,
            sort: Sort::named(text("sort")),
            descending: asked.get("descending").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// A genre, and how many books are of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GenreCount {
    pub genre: String,
    pub count: usize,
}

/// What a form says of a view: its name, its search as JSON, and the order
/// its books are shown in. What is `None` the form left as it found it: in
/// a view that is there already it stays as it is now, whatever another
/// device made of it while the form was open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypedView {
    pub name: Option<String>,
    pub query: Option<String>,
    pub sort: Option<Sort>,
    pub descending: Option<bool>,
}

impl TypedView {
    /// A view with all of it said.
    pub fn whole(name: &str, query_json: &str, sort: Sort, descending: bool) -> TypedView {
        TypedView {
            name: Some(name.into()),
            query: Some(query_json.into()),
            sort: Some(sort),
            descending: Some(descending),
        }
    }

    /// A view as the browser writes one: `{ name, query, sort, descending }`,
    /// each of them left out when the form did not touch it.
    pub fn parse(json: &str) -> Result<TypedView> {
        let typed: Value = serde_json::from_str(json).map_err(|_| Error::Refused("that is no view".into()))?;
        Ok(TypedView {
            name: typed.get("name").and_then(Value::as_str).map(String::from),
            query: typed.get("query").filter(|query| !query.is_null()).map(Value::to_string),
            sort: typed.get("sort").and_then(Value::as_str).map(Sort::named),
            descending: typed.get("descending").and_then(Value::as_bool),
        })
    }
}

/// A saved search. `query` is `None` when what was stored cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    pub query: Option<Query>,
    /// The search in words.
    pub description: String,
    /// How many books it finds.
    pub count: usize,
    /// The order its books are shown in.
    pub sort: Sort,
    pub descending: bool,
}

impl Replica {
    /// The books that are not in the bin and fit the listing, in its order.
    pub fn list_books(&self, listing: &Listing) -> Vec<Book> {
        let tag = clean_tag(&listing.tag);
        let genre = genres::clean(&listing.genre);
        let words: Vec<String> = listing.text.split_whitespace().map(str::to_lowercase).collect();
        let fits = |book: &Book| {
            book.trashed_at.is_none()
                && listing.shelf.is_none_or(|shelf| book.status == shelf)
                && (tag.is_empty() || book.tags.contains(&tag))
                && (genre.is_empty() || book.genres.iter().any(|known| genres::same(known, &genre)))
                && book.has(&words)
                && listing.query.as_ref().is_none_or(|query| query.matches(book))
        };
        let books = self.every_book().into_iter().filter(fits).collect();
        sorted(books, listing.shelf, listing.sort, listing.descending)
    }

    /// The genres of the books that are not in the bin, by name, each with
    /// how many books are of it. A genre the books write with different
    /// capitals is one genre, written the way most of them write it, so
    /// that it is called the same on every device and from one day to the next.
    pub fn book_genres(&self) -> Vec<GenreCount> {
        // Of each genre, how many books write it each way.
        let mut written: Vec<Vec<(String, usize)>> = Vec::new();
        for book in self.every_book().into_iter().filter(|book| book.trashed_at.is_none()) {
            for genre in book.genres {
                match written.iter_mut().find(|ways| genres::same(&ways[0].0, &genre)) {
                    Some(ways) => match ways.iter_mut().find(|(way, _)| *way == genre) {
                        Some((_, times)) => *times += 1,
                        None => ways.push((genre, 1)),
                    },
                    None => written.push(vec![(genre, 1)]),
                }
            }
        }
        let mut counts: Vec<GenreCount> = written
            .into_iter()
            .map(|mut ways| {
                let count = ways.iter().map(|(_, times)| times).sum();
                // The way most books write it; of two as common, the first by its letters.
                ways.sort_by(|(a, times_a), (b, times_b)| times_b.cmp(times_a).then_with(|| a.cmp(b)));
                GenreCount { genre: ways.swap_remove(0).0, count }
            })
            .collect();
        counts.sort_by(|a, b| a.genre.to_lowercase().cmp(&b.genre.to_lowercase()).then_with(|| a.genre.cmp(&b.genre)));
        counts
    }

    /// A genre as the list of genres writes it, however it is written
    /// here: "science FICTION" is "Science fiction". `None` when no book
    /// outside the bin is of it.
    pub fn book_genre(&self, name: &str) -> Option<String> {
        let name = genres::clean(name);
        self.book_genres().into_iter().map(|known| known.genre).find(|known| genres::same(known, &name))
    }

    fn view_fields(&self, id: &str) -> Option<Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == VIEW);
        item.map(|(_, content, _)| content.fields.clone())
    }

    /// The saved searches, by name, each with how many books it finds.
    pub fn book_views(&self) -> Vec<SavedView> {
        let books: Vec<Book> = self.every_book().into_iter().filter(|book| book.trashed_at.is_none()).collect();
        let mut views: Vec<SavedView> = self
            .live_items()
            .filter(|(_, content, _)| content.kind == VIEW)
            .map(|(id, content, _)| {
                let string = |name: &str| content.fields.get(name).and_then(Value::as_str).unwrap_or_default();
                let query = Query::parse(string("query"));
                SavedView {
                    id: id.into(),
                    name: string("name").into(),
                    description: query.as_ref().map(Query::describe).unwrap_or_default(),
                    count: query.as_ref().map_or(0, |query| books.iter().filter(|book| query.matches(book)).count()),
                    query,
                    sort: Sort::named(string("sort")),
                    descending: content.fields.get("descending").and_then(Value::as_bool).unwrap_or(false),
                }
            })
            .collect();
        views.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        views
    }

    /// Saves a search under a name, with the order its books are shown in;
    /// `id` names the view to change, and of that view only what `typed`
    /// says is written: the rest stays as it is now, and so does what a
    /// later version stored in it. A new view needs a name and a search.
    /// Gives back the view's id.
    pub fn save_book_view(&mut self, id: Option<&str>, typed: &TypedView, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => self.view_fields(id).ok_or(Error::NotFound(id.into()))?,
            None => Fields::new(),
        };
        if id.is_none() || typed.name.is_some() {
            let name: String = one_line(typed.name.as_deref().unwrap_or_default()).chars().take(NAME_LENGTH).collect();
            if name.is_empty() {
                return Err(Error::Refused("a view needs a name".into()));
            }
            fields.insert("name".into(), name.into());
        }
        if id.is_none() || typed.query.is_some() {
            let read: Option<Value> = typed.query.as_deref().and_then(|json| serde_json::from_str(json).ok());
            if read.as_ref().is_some_and(Query::too_deep) {
                return Err(Error::Refused(format!("a search goes {QUERY_DEPTH} groups deep at most")));
            }
            let query = read.as_ref().and_then(Query::of).filter(|query| !query.is_blank());
            let query = query.ok_or_else(|| Error::Refused("a view needs a search that says something".into()))?;
            // As it was read, without what made no sense in it.
            fields.insert("query".into(), serde_json::to_string(&query).unwrap_or_default().into());
        }
        if id.is_none() || typed.sort.is_some() {
            fields.insert("sort".into(), typed.sort.unwrap_or_default().name().into());
        }
        if id.is_none() || typed.descending.is_some() {
            fields.insert("descending".into(), typed.descending.unwrap_or(false).into());
        }
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(VIEW, fields, now),
        }
    }

    /// Deletes a view for good. Only a view: the books it shows are not touched.
    pub fn delete_book_view(&mut self, id: &str, now: i64) -> Result<()> {
        self.view_fields(id).ok_or(Error::NotFound(id.into()))?;
        self.delete(id, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::books::{Stars, Typed};
    use crate::crypto;
    use serde_json::json;

    fn replica() -> Replica {
        Replica::load(crypto::generate_key().unwrap(), std::iter::empty()).unwrap()
    }

    fn titles(books: &[Book]) -> Vec<&str> {
        books.iter().map(|book| book.title.as_str()).collect()
    }

    /// A shelf of five: what each test below sorts and searches.
    fn shelf() -> (Replica, Vec<String>) {
        let mut replica = replica();
        let mut book = |title: &str, author: &str, year: &str, pages: Option<u32>, genres: &[&str], language: &str| {
            let typed = Typed {
                title: title.into(),
                authors: vec![author.into()],
                year: year.into(),
                pages,
                genres: genres.iter().map(|genre| genre.to_string()).collect(),
                language: language.into(),
                ..Typed::default()
            };
            replica.save_book(None, &typed, 0).unwrap()
        };
        let ids = vec![
            book("Emma", "Jane Austen", "1815", Some(474), &["Romance", "Classics"], "English"),
            book("Dune", "Frank Herbert", "1965", Some(412), &["Science fiction"], "English"),
            book("Solaris", "Stanisław Lem", "1961", Some(204), &["Science fiction", "Classics"], "Polish"),
            book("Il nome della rosa", "Umberto Eco", "1980", None, &["Mystery"], "Italian"),
            book("Zibaldone", "Giacomo Leopardi", "", Some(4526), &[], "Italian"),
        ];
        replica.rate_book(&ids[0], Some(Stars::of(4.0)), 1).unwrap();
        replica.rate_book(&ids[1], Some(Stars::of(5.0)), 1).unwrap();
        replica.rate_book(&ids[2], Some(Stars::of(5.0)), 1).unwrap();
        replica.finish_reading(&ids[0], "2026-01-05", 2).unwrap();
        replica.finish_reading(&ids[1], "2025-07-01", 2).unwrap();
        replica.finish_reading(&ids[1], "2026-03-01", 3).unwrap();
        replica.start_reading(&ids[2], "2026-04-01", 4).unwrap();
        (replica, ids)
    }

    fn query(json: Value) -> Query {
        Query::of(&json).unwrap()
    }

    fn whole(name: &str, query_json: &str, sort: Sort, descending: bool) -> TypedView {
        TypedView::whole(name, query_json, sort, descending)
    }

    fn cond(field: &str, value: &str) -> Value {
        json!({ "kind": "cond", "field": field, "not": false, "value": value })
    }

    fn counted(field: &str, cmp: &str, value: &str) -> Value {
        json!({ "kind": "cond", "field": field, "cmp": cmp, "not": false, "value": value })
    }

    fn all(items: Value) -> Value {
        json!({ "kind": "group", "op": "and", "not": false, "items": items })
    }

    fn found(replica: &Replica, query: Value) -> Vec<String> {
        let listing = Listing { query: Some(self::query(query)), sort: Sort::Title, ..Listing::default() };
        replica.list_books(&listing).into_iter().map(|book| book.title).collect()
    }

    #[test]
    fn books_are_sorted_as_asked_and_what_lacks_the_number_comes_last() {
        let (replica, _) = shelf();
        let by = |sort: Sort, descending: bool| {
            let books = replica.list_books(&Listing { sort, descending, ..Listing::default() });
            books.into_iter().map(|book| book.title).collect::<Vec<_>>()
        };
        assert_eq!(by(Sort::Shelf, false), ["Dune", "Emma", "Il nome della rosa", "Solaris", "Zibaldone"]);
        assert_eq!(by(Sort::Title, true), ["Zibaldone", "Solaris", "Il nome della rosa", "Emma", "Dune"]);
        // By family name: Austen, Eco, Herbert, Lem, Leopardi.
        assert_eq!(by(Sort::Author, false), ["Emma", "Il nome della rosa", "Dune", "Solaris", "Zibaldone"]);
        // The book without a year is last, oldest first or newest first.
        assert_eq!(by(Sort::Year, false), ["Emma", "Solaris", "Dune", "Il nome della rosa", "Zibaldone"]);
        assert_eq!(by(Sort::Year, true), ["Il nome della rosa", "Dune", "Solaris", "Emma", "Zibaldone"]);
        assert_eq!(by(Sort::Pages, false), ["Solaris", "Dune", "Emma", "Zibaldone", "Il nome della rosa"]);
        assert_eq!(by(Sort::Pages, true), ["Zibaldone", "Emma", "Dune", "Solaris", "Il nome della rosa"]);
        // Equal stars go by title; the unrated by title after them.
        assert_eq!(by(Sort::Rating, true), ["Dune", "Solaris", "Emma", "Il nome della rosa", "Zibaldone"]);
        assert_eq!(by(Sort::Finished, true), ["Dune", "Emma", "Il nome della rosa", "Solaris", "Zibaldone"]);
        assert_eq!(by(Sort::Added, false).len(), 5);
        // A shelf, a genre and some words narrow what is sorted.
        let listing = Listing { genre: "classics".into(), sort: Sort::Year, descending: true, ..Listing::default() };
        assert_eq!(titles(&replica.list_books(&listing)), ["Solaris", "Emma"]);
        let listing = Listing { shelf: Some(Status::Read), sort: Sort::Pages, ..Listing::default() };
        assert_eq!(titles(&replica.list_books(&listing)), ["Dune", "Emma"]);
        let listing = Listing { text: "italian".into(), sort: Sort::Title, ..Listing::default() };
        assert_eq!(titles(&replica.list_books(&listing)), ["Il nome della rosa", "Zibaldone"]);
        assert_eq!(Sort::named("pages"), Sort::Pages);
        assert_eq!(Sort::named("nonsense"), Sort::Shelf);
    }

    #[test]
    fn a_search_looks_at_what_a_book_says() {
        let (mut replica, _) = shelf();
        assert_eq!(found(&replica, all(json!([cond("genre", "science FICTION")]))), ["Dune", "Solaris"]);
        assert_eq!(
            found(&replica, all(json!([cond("genre", "Science")]))),
            Vec::<String>::new(),
            "a genre, not a part of one"
        );
        assert_eq!(found(&replica, all(json!([cond("language", "ital")]))), ["Il nome della rosa", "Zibaldone"]);
        assert_eq!(found(&replica, all(json!([cond("author", "LEM")]))), ["Solaris"]);
        assert_eq!(found(&replica, all(json!([cond("title", "nome")]))), ["Il nome della rosa"]);
        assert_eq!(found(&replica, all(json!([cond("any", "polish")]))), ["Solaris"]);
        assert_eq!(found(&replica, all(json!([cond("shelf", "read")]))), ["Dune", "Emma"]);
        assert_eq!(found(&replica, all(json!([cond("shelf", "Reading")]))), ["Solaris"]);
        // Numbers are compared, and a book without the number fits none.
        assert_eq!(found(&replica, all(json!([counted("pages", "lt", "450")]))), ["Dune", "Solaris"]);
        assert_eq!(found(&replica, all(json!([counted("year", "ge", "1965")]))), ["Dune", "Il nome della rosa"]);
        assert_eq!(found(&replica, all(json!([counted("rating", "eq", "5")]))), ["Dune", "Solaris"]);
        assert_eq!(found(&replica, all(json!([counted("timesread", "gt", "1")]))), ["Dune"]);
        // Stars go by halves: Emma's four become three and a half for a moment.
        let emma = replica.books(None, "", "emma")[0].id.clone();
        replica.rate_book(&emma, Some(Stars::of(3.5)), 2).unwrap();
        assert_eq!(found(&replica, all(json!([counted("rating", "eq", "3.5")]))), ["Emma"]);
        assert_eq!(found(&replica, all(json!([counted("rating", "eq", " 3,5 ")]))), ["Emma"]);
        assert_eq!(found(&replica, all(json!([counted("rating", "lt", "4")]))), ["Emma"]);
        assert_eq!(found(&replica, all(json!([counted("rating", "gt", "3.7")]))), ["Dune", "Solaris"]);
        assert_eq!(found(&replica, all(json!([counted("rating", "ge", "3")]))), ["Dune", "Emma", "Solaris"]);
        assert_eq!(query(all(json!([counted("rating", "ge", "3.5")]))).describe(), "stars ≥ 3.5");
        assert!(query(all(json!([counted("rating", "ge", "many")]))).is_blank());
        let rated = replica.list_books(&Listing { sort: Sort::Rating, ..Listing::default() });
        assert_eq!(titles(&rated)[..3], ["Emma", "Dune", "Solaris"]);
        replica.rate_book(&emma, Some(Stars::of(4.0)), 3).unwrap();
        let unrated = json!({ "kind": "cond", "field": "rating", "cmp": "ge", "not": true, "value": "1" });
        assert_eq!(found(&replica, all(json!([unrated]))), ["Il nome della rosa", "Zibaldone"]);
        // Lines combine, and a line that says nothing is left out.
        let both = all(json!([cond("genre", "Classics"), counted("pages", "lt", "300"), cond("title", " ")]));
        assert_eq!(found(&replica, both.clone()), ["Solaris"]);
        let either = json!({ "kind": "group", "op": "or", "not": false, "items": [cond("genre", "Mystery"), cond("language", "polish")] });
        assert_eq!(found(&replica, all(json!([either.clone()]))), ["Il nome della rosa", "Solaris"]);
        let neither = json!({ "kind": "group", "op": "or", "not": true, "items": [cond("genre", "Mystery"), cond("language", "english")] });
        assert_eq!(found(&replica, all(json!([neither.clone()]))), ["Solaris", "Zibaldone"]);
        assert_eq!(found(&replica, all(json!([cond("shelf", "attic"), counted("pages", "lt", "many")]))).len(), 5);

        assert_eq!(query(both).describe(), "genre: Classics AND pages < 300");
        assert_eq!(
            query(all(json!([neither, cond("shelf", "want"), counted("rating", "ge", "4"), cond("author", "eco")])))
                .describe(),
            "NOT (genre: Mystery OR language: “english”) AND shelf: To read AND stars ≥ 4 AND author: “eco”"
        );
        assert!(query(all(json!([cond("shelf", "attic"), cond("tag", " ")]))).is_blank());
        assert!(Query::parse("[]").is_none() && Query::parse(r#"{"kind":"cond","field":"any","value":"x"}"#).is_none());
        // What the browser asks for is read, and nonsense in it is refused.
        let listing = Listing::parse(r#"{"shelf":"read","genre":"Romance","sort":"year","descending":true}"#).unwrap();
        assert_eq!((listing.shelf, listing.sort, listing.descending), (Some(Status::Read), Sort::Year, true));
        assert_eq!(titles(&replica.list_books(&listing)), ["Emma"]);
        assert_eq!(Listing::parse("{}").unwrap(), Listing::default());
        assert!(Listing::parse(r#"{"query":{"kind":"cond"}}"#).is_err() && Listing::parse("nonsense").is_err());
    }

    #[test]
    fn genres_are_counted_and_searches_are_saved_as_views() {
        let (mut replica, ids) = shelf();
        let genres: Vec<(String, usize)> = replica.book_genres().into_iter().map(|g| (g.genre, g.count)).collect();
        assert_eq!(
            genres,
            [("Classics".into(), 2), ("Mystery".into(), 1), ("Romance".into(), 1), ("Science fiction".into(), 2)]
        );

        let search = all(json!([cond("genre", "science fiction"), cond("nonsense", "")])).to_string();
        let view =
            replica.save_book_view(None, &whole("  Sci-fi,  best  first ", &search, Sort::Rating, true), 10).unwrap();
        let views = replica.book_views();
        assert_eq!(views.len(), 1);
        assert_eq!((views[0].name.as_str(), views[0].count), ("Sci-fi, best first", 2));
        assert_eq!(
            (views[0].description.as_str(), views[0].sort, views[0].descending),
            ("genre: Science fiction", Sort::Rating, true)
        );
        let listing =
            Listing { query: views[0].query.clone(), sort: views[0].sort, descending: true, ..Listing::default() };
        assert_eq!(titles(&replica.list_books(&listing)), ["Dune", "Solaris"]);
        // A view follows the books: one binned is not counted.
        replica.trash_book(&ids[1], 11).unwrap();
        assert_eq!(replica.book_views()[0].count, 1);
        // Changed, it is the same view; what a later version stored in it stays.
        let mut fields = replica.view_fields(&view).unwrap();
        fields.insert("colour".into(), "green".into());
        replica.update(&view, fields, 12).unwrap();
        let by_year = all(json!([counted("year", "lt", "1900")])).to_string();
        assert_eq!(replica.save_book_view(Some(&view), &whole("Old", &by_year, Sort::Year, false), 13).unwrap(), view);
        let views = replica.book_views();
        assert_eq!((views.len(), views[0].name.as_str(), views[0].description.as_str()), (1, "Old", "year < 1900"));
        assert_eq!(replica.view_fields(&view).unwrap()["colour"], "green");
        // Of a view that is there, only what the form says is written. One that was
        // renamed keeps the search it has now, which another device may just have given it;
        // one put in another order keeps its name and its search.
        let renamed = TypedView { name: Some("Older".into()), ..TypedView::default() };
        replica.save_book_view(Some(&view), &renamed, 13).unwrap();
        let ordered = TypedView { sort: Some(Sort::Pages), descending: Some(true), ..TypedView::default() };
        replica.save_book_view(Some(&view), &ordered, 13).unwrap();
        let views = replica.book_views();
        assert_eq!(
            (views[0].name.as_str(), views[0].description.as_str(), views[0].sort, views[0].descending),
            ("Older", "year < 1900", Sort::Pages, true)
        );
        let unnamed = TypedView { name: Some(" ".into()), ..TypedView::default() };
        assert!(replica.save_book_view(Some(&view), &unnamed, 13).is_err());
        assert_eq!(
            TypedView::parse(r#"{"name":"N","query":{"kind":"group"},"sort":"year"}"#).unwrap(),
            TypedView {
                name: Some("N".into()),
                query: Some(r#"{"kind":"group"}"#.into()),
                sort: Some(Sort::Year),
                descending: None
            }
        );
        assert_eq!(TypedView::parse("{}").unwrap(), TypedView::default());

        let refused = |result: Result<String>| match result {
            Err(Error::Refused(why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(
            refused(replica.save_book_view(None, &whole("  ", &by_year, Sort::Shelf, false), 14)),
            "a view needs a name"
        );
        let blank = all(json!([cond("title", " ")])).to_string();
        for nothing in [blank.as_str(), "nonsense"] {
            assert_eq!(
                refused(replica.save_book_view(None, &whole("Blank", nothing, Sort::Shelf, false), 14)),
                "a view needs a search that says something"
            );
        }
        assert!(replica.save_book_view(Some("nobody"), &whole("Old", &by_year, Sort::Year, false), 14).is_err());
        // A new view has all of it said: one without a name or a search is none.
        assert_eq!(refused(replica.save_book_view(None, &TypedView::default(), 14)), "a view needs a name");
        let nameless = TypedView { name: Some("Named".into()), ..TypedView::default() };
        assert_eq!(refused(replica.save_book_view(None, &nameless, 14)), "a view needs a search that says something");
        // The notes have views of their own, and neither app sees the other's.
        let of_notes =
            replica.save_view(None, "Notes", r#"{"kind":"group","op":"and","not":false,"items":[]}"#, 15).unwrap();
        assert_eq!(replica.book_views().len(), 1);
        assert!(replica.views().iter().all(|view| view.id == of_notes));
        assert!(replica.delete_book_view(&of_notes, 16).is_err());
        replica.delete_book_view(&view, 16).unwrap();
        assert!(replica.book_views().is_empty());
        assert_eq!(replica.books(None, "", "").len(), 4);
    }

    #[test]
    fn a_search_that_goes_too_deep_is_none_rather_than_cut_short() {
        let (mut replica, _) = shelf();
        // Books by Herbert or Lem that have five stars, the stars `groups` groups down.
        let deep = |groups: usize| {
            let mut inner = counted("rating", "eq", "4");
            for _ in 0..groups {
                inner = all(json!([inner]));
            }
            all(json!([cond("language", "english"), inner]))
        };
        // The deepest a line can be: it counts.
        assert_eq!(found(&replica, deep(QUERY_DEPTH - 1)), ["Emma"]);
        // One deeper, and the search is no search: without that line it would find Dune too.
        let too_deep = deep(QUERY_DEPTH);
        assert!(Query::too_deep(&too_deep) && Query::of(&too_deep).is_none());
        assert!(Listing::parse(&json!({ "query": too_deep }).to_string()).is_err());
        let saved = replica.save_book_view(None, &whole("Deep", &too_deep.to_string(), Sort::Shelf, false), 1);
        assert!(matches!(saved, Err(Error::Refused(why)) if why == "a search goes 8 groups deep at most"));
        assert!(replica.book_views().is_empty());
        let saved =
            replica.save_book_view(None, &whole("Deep", &deep(QUERY_DEPTH - 1).to_string(), Sort::Shelf, false), 1);
        assert_eq!(replica.book_views()[0].id, saved.unwrap());
    }
}
