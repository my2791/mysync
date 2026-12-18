//! Genres: what a reader calls the kind of book it is, and how the three
//! that say most about a book are picked out of what a library lists.
//!
//! Open Library gives a book its *subjects*: dozens of them, in several
//! languages, with people, places and "Large type books" among them. They
//! are no genres. So each subject is read for the genres it names, and the
//! genres that most subjects name are the book's.

/// How many genres a looked-up book is given.
pub const FOUND_GENRES: usize = 3;
/// How many genres a book may have, and how long one may be.
pub const GENRES_AT_MOST: usize = 10;
pub const GENRE_LENGTH: usize = 40;

/// Whether a genre is one of made-up stories, of what is so, or of either.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Stories,
    Facts,
    Either,
}

struct Genre {
    name: &'static str,
    of: Of,
    /// A subject names the genre when it has one of these, as whole words.
    words: &'static [&'static str],
    /// Unless it has one of these: "science" is no science in "science fiction".
    but: &'static [&'static str],
}

const fn genre(name: &'static str, of: Of, words: &'static [&'static str]) -> Genre {
    Genre { name, of, words, but: &[] }
}

/// The genres a subject can name. Where two fit as often, the earlier wins.
const GENRES: &[Genre] = &[
    genre(
        "Science fiction",
        Of::Stories,
        &["science fiction", "sci fi", "ciencia ficción", "fantascienza", "dystopias", "dystopian"],
    ),
    genre("Fantasy", Of::Stories, &["fantasy", "fantasy fiction"]),
    genre(
        "Mystery",
        Of::Stories,
        &["mystery", "mysteries", "detective", "misterio", "policier", "kriminalroman", "gialli"],
    ),
    genre("Thriller", Of::Stories, &["thriller", "thrillers", "suspense", "spy stories", "espionage"]),
    Genre { name: "Crime", of: Of::Stories, words: &["crime", "noir"], but: &["true crime"] },
    Genre {
        name: "Romance",
        of: Of::Stories,
        words: &["romance", "love stories", "love story"],
        but: &["romance languages"],
    },
    genre(
        "Historical fiction",
        Of::Stories,
        &["historical", "novela histórica", "roman historique", "romanzo storico"],
    ),
    genre("Horror", Of::Stories, &["horror", "ghost stories", "gothic"]),
    genre("Adventure", Of::Stories, &["adventure", "adventures", "sea stories"]),
    genre("Western", Of::Stories, &["western stories", "westerns"]),
    genre("Literary fiction", Of::Stories, &["literary fiction", "literary"]),
    genre("Classics", Of::Either, &["classics", "classic"]),
    genre("Humor", Of::Either, &["humor", "humour", "humorous", "satire", "comedy"]),
    genre("Poetry", Of::Either, &["poetry", "poems", "poesia", "poésie"]),
    genre("Drama", Of::Either, &["drama", "plays", "theatre", "theater"]),
    genre("Short stories", Of::Either, &["short stories", "short story"]),
    genre("Children's", Of::Either, &["juvenile", "children s", "childrens", "picture books"]),
    genre("Young adult", Of::Either, &["young adult"]),
    genre("Comics", Of::Either, &["comics", "comic books", "graphic novels", "graphic novel", "manga"]),
    genre("Fairy tales", Of::Either, &["fairy tales", "folklore", "fables"]),
    genre("Mythology", Of::Either, &["mythology", "myths"]),
    genre("Essays", Of::Either, &["essays", "essay"]),
    genre(
        "Biography",
        Of::Facts,
        &["biography", "biographies", "autobiography", "autobiographies", "memoir", "memoirs", "diaries"],
    ),
    genre("True crime", Of::Facts, &["true crime"]),
    Genre { name: "History", of: Of::Facts, words: &["history"], but: &["history and criticism", "natural history"] },
    genre("Philosophy", Of::Facts, &["philosophy", "philosophers", "ethics"]),
    genre(
        "Religion",
        Of::Facts,
        &["religion", "religious", "theology", "spirituality", "bible", "christianity", "buddhism", "islam", "judaism"],
    ),
    genre("Psychology", Of::Facts, &["psychology", "psychoanalysis"]),
    genre("Politics", Of::Facts, &["politics", "political science", "government"]),
    genre("Economics", Of::Facts, &["economics", "economic", "finance", "capitalism"]),
    genre("Business", Of::Facts, &["business", "management", "leadership", "entrepreneurship"]),
    genre("Self-help", Of::Facts, &["self help", "self improvement", "personal development"]),
    Genre {
        name: "Science",
        of: Of::Facts,
        words: &["science", "physics", "chemistry", "biology", "astronomy", "cosmology", "evolution"],
        but: &["science fiction", "political science", "computer science", "social sciences"],
    },
    genre("Mathematics", Of::Facts, &["mathematics", "math"]),
    genre(
        "Technology",
        Of::Facts,
        &["technology", "computers", "computer science", "programming", "software", "engineering"],
    ),
    genre("Nature", Of::Facts, &["nature", "natural history", "ecology", "environmental", "animals"]),
    genre("Health", Of::Facts, &["health", "medicine", "medical", "nutrition"]),
    genre("Travel", Of::Facts, &["travel", "voyages and travels", "guidebooks"]),
    genre("Art", Of::Facts, &["art", "painting", "photography", "architecture", "design"]),
    genre("Music", Of::Facts, &["music", "musicians"]),
    genre("Cooking", Of::Facts, &["cooking", "cookery", "cookbooks", "recipes"]),
    genre("Society", Of::Facts, &["sociology", "social sciences", "anthropology"]),
    genre("Language", Of::Facts, &["linguistics", "language and languages", "grammar", "semiotics"]),
    genre("Education", Of::Facts, &["education"]),
    genre("Law", Of::Facts, &["law"]),
    genre("Sports", Of::Facts, &["sports", "sport"]),
];

/// The words that say a book is a made-up story.
const STORIES: &[&str] =
    &["fiction", "novel", "novels", "stories", "novela", "novelas", "ficción", "roman", "romans", "romanzo", "romanzi"];
/// The words that say it is not, though one of the above is among them.
const NOT_STORIES: &[&str] = &["non fiction", "no ficción"];
/// What a story is called when no genre says more.
const FICTION: &str = "Fiction";

/// A subject as its words, in small letters: " fiction mystery detective ".
/// Spaces at both ends, so that whole words are found by looking for " word ".
fn words(subject: &str) -> String {
    let mut out = String::from(" ");
    for word in subject.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        out.push_str(&word.to_lowercase());
        out.push(' ');
    }
    out
}

fn has(subject: &str, phrase: &str) -> bool {
    subject.contains(&format!(" {phrase} "))
}

/// Whether a subject says the book is a made-up story. "Non-fiction" says
/// the opposite, whichever way it is written.
fn tells_a_story(subject: &str) -> bool {
    STORIES.iter().any(|word| has(subject, word)) && !NOT_STORIES.iter().any(|phrase| has(subject, phrase))
}

/// The genres of a book with these subjects: the three that most subjects
/// name, the most named first. A story is not given the genres of books
/// about what is so, which its subjects name all the time ("History",
/// "Religion"), and is called "Fiction" where there is room left.
pub fn found(subjects: &[String]) -> Vec<String> {
    let subjects: Vec<String> = subjects.iter().map(|subject| words(subject)).collect();
    let story = subjects.iter().any(|subject| tells_a_story(subject));
    let mut named: Vec<(usize, usize)> = GENRES
        .iter()
        .enumerate()
        .filter(|(_, genre)| !(story && genre.of == Of::Facts))
        .map(|(at, genre)| {
            let names = |subject: &&String| {
                genre.words.iter().any(|word| has(subject, word)) && !genre.but.iter().any(|but| has(subject, but))
            };
            (subjects.iter().filter(names).count(), at)
        })
        .filter(|(times, _)| *times > 0)
        .collect();
    named.sort_by_key(|(times, at)| (std::cmp::Reverse(*times), *at));
    let mut genres: Vec<String> = named.iter().take(FOUND_GENRES).map(|(_, at)| GENRES[*at].name.to_string()).collect();
    if story && genres.len() < FOUND_GENRES {
        genres.push(FICTION.into());
    }
    genres
}

/// A genre as it is written: on one line, without a "#", and beginning
/// with a capital, so that "fantasy" and "Fantasy" are one.
pub fn clean(text: &str) -> String {
    let text = super::one_line(text.trim().trim_start_matches('#'));
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// The genres a person typed for a book, as they are kept: none twice
/// whatever the capitals. Too many of them, or one that is too long, is
/// refused rather than cut: what was typed is kept whole or not at all.
pub fn typed(typed: &[String]) -> crate::Result<Vec<String>> {
    let genres = unique(typed.iter().map(|genre| clean(genre)).filter(|genre| !genre.is_empty()));
    if let Some(long) = genres.iter().find(|genre| genre.chars().count() > GENRE_LENGTH) {
        return Err(crate::Error::Refused(format!(
            "a genre is named in {GENRE_LENGTH} letters at most, and “{long}” has more"
        )));
    }
    if genres.len() > GENRES_AT_MOST {
        return Err(crate::Error::Refused(format!(
            "a book has {GENRES_AT_MOST} genres at most, and here are {}",
            genres.len()
        )));
    }
    Ok(genres)
}

/// Genres with none of them twice, whatever the capitals: the first way
/// each is written stays. Two devices that gave a book the same genre at
/// once, each with its own capitals, gave it one genre.
pub fn unique(genres: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut known: Vec<String> = Vec::new();
    for genre in genres {
        if !known.iter().any(|other| same(other, &genre)) {
            known.push(genre);
        }
    }
    known
}

/// Whether two genres are the same one, whatever their capitals.
pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(subjects: &[&str]) -> Vec<String> {
        found(&subjects.iter().map(|subject| subject.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_genres_most_subjects_name_are_the_books() {
        // What Open Library lists for "Pride and Prejudice", in part.
        let pride = [
            "Fiction, Romance, Historical, Regency",
            "British and Irish fiction (fictional works by one author)",
            "Brothers and sisters",
            "Courtship",
            "Drama",
            "English fiction",
            "English literature",
            "Families",
            "Fiction Classics",
            "History",
            "Literary Fiction",
            "Love stories",
            "Manners and customs",
            "Social life and customs",
            "Young women, fiction",
            "Roman anglais",
            "Romance fiction",
            "Classic Literature",
        ];
        assert_eq!(of(&pride), ["Romance", "Classics", "Historical fiction"]);
        // And for "Il nome della rosa": a story, so its "History" and its monks' religion are not its genres.
        let rose = [
            "Novela de misterio",
            "History",
            "Monasticismo y vida religiosa",
            "Novela histórica",
            "Monastic and religious life",
            "Church history",
            "Fiction",
            "Semiotics",
            "Translations into English",
            "Italian fiction",
            "William of Baskerville (Fictitious character)",
            "Mystery fiction",
            "Fiction, suspense",
            "Fiction, mystery & detective, historical",
            "Large type books",
            "Fiction, thrillers, suspense",
        ];
        assert_eq!(of(&rose), ["Mystery", "Thriller", "Historical fiction"]);
    }

    #[test]
    fn a_story_is_fiction_and_a_book_of_facts_is_what_it_is_about() {
        assert_eq!(of(&["Fiction", "Whales", "Sea stories"]), ["Adventure", "Fiction"]);
        assert_eq!(of(&["American fiction"]), ["Fiction"]);
        assert_eq!(of(&["Physics", "Popular science", "Cosmology", "Black holes", "History"]), ["Science", "History"]);
        // Whole words only, and not where the words mean something else.
        assert_eq!(of(&["Science fiction", "Martians"]), ["Science fiction", "Fiction"]);
        assert_eq!(of(&["Parties", "Bartholomew", "English literature, history and criticism"]), Vec::<String>::new());
        assert_eq!(of(&["Computer science", "Programming"]), ["Technology"]);
        // "Non-fiction" is no fiction, however it is written.
        assert_eq!(of(&["Non-fiction", "History", "Biography"]), ["Biography", "History"]);
        assert_eq!(of(&["Nonfiction", "History"]), ["History"]);
        assert_eq!(of(&["Juvenile Nonfiction", "Animals", "Fiction"]), ["Children's", "Fiction"]);
        assert_eq!(of(&[]), Vec::<String>::new());
    }

    #[test]
    fn genres_are_tidied() {
        let all = |genres: &[&str]| genres.iter().map(|genre| genre.to_string()).collect::<Vec<_>>();
        assert_eq!(clean("  #science   fiction "), "Science fiction");
        assert_eq!(clean("éssais"), "Éssais");
        assert_eq!(typed(&all(&["fantasy", " Fantasy", "", "Mystery"])).unwrap(), ["Fantasy", "Mystery"]);
        // What does not fit is refused, not cut: nothing typed goes missing unseen.
        let many: Vec<String> = (0..11).map(|n| format!("g{n}")).collect();
        assert_eq!(typed(&many).unwrap_err().to_string(), "a book has 10 genres at most, and here are 11");
        assert_eq!(typed(&many[..10]).unwrap().len(), 10);
        let long = "x".repeat(41);
        assert!(typed(&[long]).unwrap_err().to_string().starts_with("a genre is named in 40 letters at most"));
        assert_eq!(typed(&["y".repeat(40)]).unwrap().len(), 1);
        // Those two devices gave one book are one, in the first one's capitals; none is dropped for being many.
        assert_eq!(unique(all(&["Science fiction", "Science Fiction", "Essays"])), ["Science fiction", "Essays"]);
        assert_eq!(unique(many.clone()).len(), 11);
    }
}
