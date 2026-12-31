//! Goodreads library exports. Reading a file and previewing it never change the replica.

use super::{isbn13, isbn_of, one_line, Reading, Stars, Typed, BOOK};
use crate::import::{count, csv_rows, Summary};
use crate::merge::Fields;
use crate::tasks::is_day;
use crate::{Error, Replica, Result};
use std::collections::{HashMap, HashSet};

pub(super) const SOURCE: &str = "goodreadsId";

#[derive(Default)]
pub struct BookFile {
    books: Vec<Imported>,
    skipped: usize,
}

struct Imported {
    id: String,
    typed: Typed,
    added: Option<i64>,
    rounded: bool,
    reread_later: bool,
}

/// Goodreads wraps ISBNs as spreadsheet strings, even the empty ones.
fn isbn(cell: &str) -> Option<String> {
    let digits = cell.strip_prefix("=\"").and_then(|s| s.strip_suffix('"')).unwrap_or(cell);
    isbn_of(digits)
}

fn added(day: &str) -> Option<i64> {
    // Goodreads gives a day without a time zone. Use noon UTC for the added sort.
    let day = day.replace('/', "-");
    if !is_day(&day) {
        return None;
    }
    let date = time::Date::from_calendar_date(
        day[..4].parse().ok()?,
        time::Month::try_from(day[5..7].parse::<u8>().ok()?).ok()?,
        day[8..].parse().ok()?,
    )
    .ok()?;
    Some(date.with_hms(12, 0, 0).ok()?.assume_utc().unix_timestamp() * 1000)
}

fn book(columns: &HashMap<String, usize>, row: &[String]) -> Option<Imported> {
    let cell = |name: &str| columns.get(name).map_or("", |&i| row[i].trim());
    let mut authors = vec![cell("author").to_owned()];
    authors.extend(cell("additional authors").split(',').map(String::from));
    let mut notes: Vec<String> =
        [cell("my review"), cell("private notes")].into_iter().filter(|s| !s.is_empty()).map(String::from).collect();

    let stars = cell("my rating").parse::<f64>().ok().filter(|n| *n > 0.0 && *n <= 5.0);
    let rating = stars.map(|n| Stars::of(((n * 2.0).round() / 2.0).max(0.5)));
    let rounded = stars != rating.map(Stars::count);
    if rounded {
        notes.push(format!("Goodreads rating: {}/5", cell("my rating")));
    }

    let shelf = cell("exclusive shelf").to_lowercase();
    let tags: Vec<String> = cell("bookshelves")
        .split(',')
        .map(str::trim)
        .chain([shelf.as_str()])
        .filter(|s| !matches!(*s, "" | "read" | "currently-reading" | "to-read"))
        .map(String::from)
        .collect();
    let finish = cell("date read").replace('/', "-");
    let finish = if is_day(&finish) { finish } else { String::new() };
    let mut times = cell("read count").parse::<usize>().unwrap_or_default();
    if shelf == "read" || !finish.is_empty() {
        times = times.max(1);
    }
    // Status follows readings in Mybooks. Keep the explicit To read shelf
    // even for a book the reader plans to read again.
    let reread_later = shelf == "to-read" && times > 0;
    if reread_later {
        notes.push(format!("Goodreads read count: {times}"));
        if !finish.is_empty() {
            notes.push(format!("Last read: {finish}"));
        }
        times = 0;
    }
    // Never allocate an unbounded list based on a number in a file.
    if times > 1000 {
        return None;
    }
    let mut readings = vec![Reading { done: true, ..Reading::default() }; times];
    if let Some(last) = readings.last_mut() {
        last.finish = finish;
    }
    if shelf == "currently-reading" {
        readings.push(Reading::default());
    }

    let year = [cell("year published"), cell("original publication year")]
        .into_iter()
        .find(|s| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("");
    let typed = Typed {
        title: cell("title").into(),
        authors,
        publisher: cell("publisher").into(),
        year: year.into(),
        pages: cell("number of pages").parse().ok().filter(|n| *n <= 99_999),
        isbn: isbn(cell("isbn13")).or_else(|| isbn(cell("isbn"))).unwrap_or_default(),
        tags,
        rating,
        notes: notes.join("\n\n"),
        readings: Some(readings),
        ..Typed::default()
    }
    .tidy(&[])
    .ok()?;
    Some(Imported { id: cell("book id").into(), typed, added: added(cell("date added")), rounded, reread_later })
}

pub fn read_books(bytes: &[u8]) -> Result<BookFile> {
    let wrong = || Error::Import("Choose a Goodreads CSV export with Title and Author columns.".into());
    if bytes.len() > 16 << 20 {
        return Err(Error::Import("Choose a CSV file of 16 MB or less.".into()));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| wrong())?;
    let mut rows = csv_rows(text.trim_start_matches('\u{feff}'))?.into_iter();
    let header = rows.next().ok_or_else(wrong)?;
    let columns: HashMap<_, _> = header.iter().enumerate().map(|(i, s)| (s.trim().to_lowercase(), i)).collect();
    if !columns.contains_key("title") || !columns.contains_key("author") {
        return Err(wrong());
    }
    let mut file = BookFile::default();
    let mut readings = 0;
    for row in rows {
        if row.len() == header.len() {
            if let Some(book) = book(&columns, &row) {
                readings += book.typed.readings.as_ref().map_or(0, Vec::len);
                if file.books.len() >= 50_000 || readings > 100_000 {
                    return Err(Error::Import(
                        "Split this CSV into files of up to 50,000 books and 100,000 readings each.".into(),
                    ));
                }
                file.books.push(book);
                continue;
            }
        }
        file.skipped += 1;
    }
    if file.books.is_empty() {
        return Err(Error::Import("No books found. Check the CSV columns and make sure each book has a title.".into()));
    }
    Ok(file)
}

#[derive(Default)]
struct Seen {
    ids: HashSet<String>,
    isbns: HashSet<String>,
    // For a title and primary author, whether any copy has no ISBN.
    titles: HashMap<(String, String), bool>,
}

impl Seen {
    fn insert(&mut self, id: &str, title: &str, author: &str, isbn: &str) -> bool {
        let key = (one_line(title).to_lowercase(), one_line(author).to_lowercase());
        let isbn = isbn_of(isbn).map(|s| isbn13(&s));
        // Index every identity, even when two existing books share one.
        let known_id = !id.is_empty() && !self.ids.insert(id.into());
        let missing = isbn.is_none();
        let known_isbn = isbn.is_some_and(|s| !self.isbns.insert(s));
        let known_title = self.titles.get(&key).is_some_and(|without_isbn| *without_isbn || missing);
        *self.titles.entry(key).or_default() |= missing;
        !(known_id || known_isbn || known_title)
    }
}

impl Replica {
    fn fresh_books<'a>(&self, file: &'a BookFile) -> Vec<&'a Imported> {
        let mut seen = Seen::default();
        for (_, item, _) in self.live_items().filter(|(_, item, _)| item.kind == BOOK) {
            let text = |name: &str| item.fields.get(name).and_then(|v| v.as_str()).unwrap_or_default();
            let author = item.fields.get("authors").and_then(|v| v.get(0)?.as_str()).unwrap_or_default();
            seen.insert(text(SOURCE), text("title"), author, text("isbn"));
        }
        file.books
            .iter()
            .filter(|book| {
                let typed = &book.typed;
                seen.insert(&book.id, &typed.title, typed.authors.first().map_or("", String::as_str), &typed.isbn)
            })
            .collect()
    }

    pub fn book_import_summary(&self, file: &BookFile) -> Summary {
        let new = self.fresh_books(file);
        let fresh = new.len();
        let duplicates = file.books.len() - fresh;
        let rounded = new.iter().filter(|b| b.rounded).count();
        let rereads = new.iter().filter(|b| b.reread_later).count();
        let books = |n| count(n, "book", "books");
        let mut facts = Vec::new();
        if fresh > 0 {
            let mut want = 0;
            let mut reading = 0;
            for book in &new {
                match book.typed.readings.as_deref().and_then(|list| list.last()) {
                    None => want += 1,
                    Some(last) if !last.done => reading += 1,
                    _ => {}
                }
            }
            facts.push(format!("{want} to read · {reading} reading · {} read", fresh - want - reading));
        }
        if duplicates > 0 {
            facts.push(format!("Skipping {} already in the library, bin or file.", books(duplicates)));
        }
        if file.skipped > 0 {
            facts.push(format!("Skipping {}.", count(file.skipped, "invalid row", "invalid rows")));
        }
        if rounded > 0 {
            facts.push(format!(
                "Rounding {} to the nearest half star. Notes keep the exact values.",
                count(rounded, "rating", "ratings")
            ));
        }
        if rereads > 0 {
            facts.push(format!("Keeping {} on To read with previous read counts in notes.", books(rereads)));
        }
        Summary {
            headline: format!("{} in this file.", books(file.books.len())),
            facts,
            fresh,
            action: if fresh == 0 { "Nothing new to import".into() } else { format!("Import {}", books(fresh)) },
        }
    }

    pub fn import_books(&mut self, file: &BookFile, now: i64) -> Result<usize> {
        Ok(self.import_book_ids(file, now)?.len())
    }

    /// Only the books just added may be looked up by the import dialog.
    pub fn import_book_ids(&mut self, file: &BookFile, now: i64) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for book in self.fresh_books(file) {
            let mut fields = Fields::new();
            book.typed.write(&mut fields);
            // The presence of the key also marks imports from CSVs without a Book Id column.
            fields.insert(SOURCE.into(), book.id.clone().into());
            ids.push(self.create(BOOK, fields, book.added.unwrap_or(now))?);
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::books::Status;

    #[test]
    fn reads_goodreads_columns_and_keeps_details() {
        let csv = concat!(
            "\u{feff}Title,Author,Additional Authors,ISBN,ISBN13,My Rating,Publisher,Number of Pages,Year Published,",
            "Date Read,Date Added,Bookshelves,Exclusive Shelf,My Review,Private Notes,Read Count\r\n",
            "\"One, Two\",Jean,\"Sam, Lou\",\"=\"\"0123456789\"\"\",\"=\"\"9780123456786\"\"\",4.25,Press,230,1996,",
            "2024/02/29,2024/01/01,\"read, fiction, book club\",read,\"A \"\"quote\"\"\non two lines\",mine,2\r\n"
        );
        let file = read_books(csv.as_bytes()).unwrap();
        let mut replica = Replica::new([1; 32]);
        let summary = replica.book_import_summary(&file);
        assert_eq!(summary.action, "Import 1 book");
        assert_eq!(summary.facts[0], "0 to read · 0 reading · 1 read");
        assert!(replica.every_book().is_empty());
        replica.import_books(&file, 42).unwrap();
        let book = replica.every_book().pop().unwrap();
        assert_eq!(book.title, "One, Two");
        assert_eq!(book.authors, ["Jean", "Sam", "Lou"]);
        assert_eq!(book.isbn, "9780123456786");
        assert_eq!((book.publisher.as_str(), book.pages, book.year.as_str()), ("Press", Some(230), "1996"));
        assert_eq!(book.tags, ["fiction", "book-club"]);
        assert_eq!(book.rating.unwrap().count(), 4.5);
        assert_eq!(book.notes, "A \"quote\"\non two lines\n\nmine\n\nGoodreads rating: 4.25/5");
        assert_eq!((book.status, book.times_read, book.finished.as_deref()), (Status::Read, 2, Some("2024-02-29")));
        assert_eq!(book.created_at, 1_704_110_400_000);
    }

    #[test]
    fn respects_shelves_even_with_missing_dates_or_previous_readings() {
        let file = read_books(b"Author,Title,Exclusive Shelf,Read Count,My Rating\nA,B,currently-reading,1,3.5\nA,C,read,0,0\nA,D,to-read,2,\n").unwrap();
        let mut replica = Replica::new([1; 32]);
        assert_eq!(replica.import_books(&file, 42).unwrap(), 3);
        let reading = replica.books(Some(Status::Reading), "", "").pop().unwrap();
        assert_eq!((reading.times_read, reading.started, reading.rating), (1, None, Some(Stars::of(3.5))));
        let read = replica.books(Some(Status::Read), "", "").pop().unwrap();
        assert_eq!((read.times_read, read.finished, read.rating), (1, None, None));
        let want = replica.books(Some(Status::Want), "", "").pop().unwrap();
        assert_eq!(want.notes, "Goodreads read count: 2");
    }

    #[test]
    fn rechecks_the_library_including_the_bin_and_leaves_edits_alone() {
        let file = read_books(
            b"Book Id,Title,Author,ISBN\n1,Book,A,0802112463\n2,Other,B,9780802112460\n3,Title,C,\n4,TITLE,c,\n",
        )
        .unwrap();
        let mut replica = Replica::new([1; 32]);
        assert_eq!(replica.book_import_summary(&file).fresh, 2);
        replica
            .save_book(None, &Typed { title: "Existing".into(), isbn: "9780802112460".into(), ..Typed::default() }, 1)
            .unwrap();
        assert_eq!(replica.import_books(&file, 2).unwrap(), 1);
        let id = replica.books(None, "", "title").pop().unwrap().id;
        replica.save_book(Some(&id), &Typed { title: "Edited".into(), ..Typed::default() }, 3).unwrap();
        replica.trash_book(&id, 4).unwrap();
        let same = read_books(b"Book Id,Title,Author\n3,Title,C").unwrap();
        assert_eq!(replica.import_books(&same, 5).unwrap(), 0);
        assert_eq!(replica.book_bin()[0].title, "Edited");
    }

    #[test]
    fn reports_bad_files_and_skips_bad_rows() {
        for text in ["", "Title,Author\n", "Other,Stuff\nx,y", "Title,Author\n\"unfinished,y"] {
            assert!(read_books(text.as_bytes()).is_err());
        }
        let file = read_books("Title,Author,ISBN13\n,B,\nwrong,width\nC,D,12345678é".as_bytes()).unwrap();
        assert_eq!(file.skipped, 2);
        assert_eq!(file.books[0].typed.isbn, "");
    }
}
