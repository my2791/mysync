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

/// The genres of a book with these subjects: the three that most subjects
/// name, the most named first. A story is not given the genres of books
/// about what is so, which its subjects name all the time ("History",
/// "Religion"), and is called "Fiction" where there is room left.
pub fn found(subjects: &[String]) -> Vec<String> {
    let subjects: Vec<String> = subjects.iter().map(|subject| words(subject)).collect();
    let story = subjects.iter().any(|subject| STORIES.iter().any(|word| has(subject, word)));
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

/// A genre as it is kept: on one line, without a "#", not too long, and
/// beginning with a capital, so that "fantasy" and "Fantasy" are one.
pub fn clean(text: &str) -> String {
    let text = super::one_line(text.trim().trim_start_matches('#'));
    let mut letters = text.chars();
    let genre: String = match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    };
    genre.chars().take(GENRE_LENGTH).collect::<String>().trim_end().to_string()
}

/// The genres of a book as they are kept: tidied, none twice whatever the
/// capitals, and no more than a book may have.
pub fn tidy(typed: &[String]) -> Vec<String> {
    let mut genres: Vec<String> = Vec::new();
    for genre in typed.iter().map(|genre| clean(genre)).filter(|genre| !genre.is_empty()) {
        if !genres.iter().any(|known| same(known, &genre)) && genres.len() < GENRES_AT_MOST {
            genres.push(genre);
        }
    }
    genres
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
        assert_eq!(of(&[]), Vec::<String>::new());
    }

    #[test]
    fn genres_are_tidied() {
        assert_eq!(clean("  #science   fiction "), "Science fiction");
        assert_eq!(clean("éssais"), "Éssais");
        assert_eq!(clean(&"x".repeat(60)).chars().count(), GENRE_LENGTH);
        let typed: Vec<String> = ["fantasy", " Fantasy", "", "Mystery"].iter().map(|genre| genre.to_string()).collect();
        assert_eq!(tidy(&typed), ["Fantasy", "Mystery"]);
        let many: Vec<String> = (0..20).map(|n| format!("g{n}")).collect();
        assert_eq!(tidy(&many).len(), GENRES_AT_MOST);
    }
}
