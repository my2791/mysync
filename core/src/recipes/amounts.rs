//! How much of an ingredient: an amount as it is written, and the same
//! amount for more or fewer people.
//!
//! An amount is kept in the words it was written in: "250", "1/2", "1 ½",
//! "2-3", "0,5". To cook for six what was written for four, every number
//! in it is made half as much again and the rest is left alone: "2-3" is
//! "3-4 ½". A number written with a point or a comma stays one; any other
//! comes out as a whole number and a quarter, a third or a half where
//! that is what it nearly is, since that is what a cook can measure.

/// The halves, thirds and quarters a kitchen measures in, each with how it is written.
const PARTS: [(f64, &str); 5] = [(0.25, "¼"), (1.0 / 3.0, "⅓"), (0.5, "½"), (2.0 / 3.0, "⅔"), (0.75, "¾")];
/// Every fraction that has a letter of its own, to read what was written.
const WRITTEN: [(char, f64); 15] = [
    ('¼', 0.25),
    ('½', 0.5),
    ('¾', 0.75),
    ('⅓', 1.0 / 3.0),
    ('⅔', 2.0 / 3.0),
    ('⅕', 0.2),
    ('⅖', 0.4),
    ('⅗', 0.6),
    ('⅘', 0.8),
    ('⅙', 1.0 / 6.0),
    ('⅚', 5.0 / 6.0),
    ('⅛', 0.125),
    ('⅜', 0.375),
    ('⅝', 0.625),
    ('⅞', 0.875),
];

/// How a number was written, which is how it is written again.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// With a point or a comma: "0.5", "1,5".
    Decimal(char),
    /// A whole number, or with a fraction: "3", "1/2", "1 ½".
    Plain,
}

fn written(c: char) -> Option<f64> {
    WRITTEN.iter().find(|(letter, _)| *letter == c).map(|(_, value)| *value)
}

/// The digits at the start of `text`, as a number, and how many bytes they take.
fn digits(text: &str) -> Option<(f64, usize)> {
    let length = text.bytes().take_while(u8::is_ascii_digit).count();
    // More digits than a number holds are no amount.
    (1..=9).contains(&length).then(|| (text[..length].parse::<f64>().unwrap_or(0.0), length))
}

/// A fraction at the start of `text`: "1/2", or one letter, "½".
fn fraction(text: &str) -> Option<(f64, usize)> {
    if let Some(value) = text.chars().next().and_then(written) {
        return Some((value, text.chars().next().map_or(0, char::len_utf8)));
    }
    let (over, length) = digits(text)?;
    let rest = text[length..].strip_prefix('/')?;
    let (under, more) = digits(rest)?;
    (under > 0.0).then(|| (over / under, length + 1 + more))
}

/// The number at the start of `text`, how it is written and how many bytes
/// it takes. `opening` says that no letter and no digit stands right before
/// it: only there is ".5" a half, and not the end of "ca.5".
fn number(text: &str, opening: bool) -> Option<(f64, Style, usize)> {
    if let Some((value, length)) = fraction(text) {
        return Some((value, Style::Plain, length));
    }
    // ".5" and ",5": a number may start at its point.
    if let Some(mark) = text.chars().next().filter(|c| opening && (*c == '.' || *c == ',')) {
        let (_, more) = digits(&text[1..])?;
        let value = format!("0.{}", &text[1..1 + more]).parse().ok()?;
        return Some((value, Style::Decimal(mark), 1 + more));
    }
    let (whole, length) = digits(text)?;
    let rest = &text[length..];
    // "1,5" and "1.5": a point or a comma with digits right after it.
    if let Some(mark) = rest.chars().next().filter(|c| *c == '.' || *c == ',') {
        if let Some((_, more)) = digits(&rest[1..]) {
            let value = format!("{}.{}", &text[..length], &rest[1..1 + more]).parse().unwrap_or(whole);
            return Some((value, Style::Decimal(mark), length + 1 + more));
        }
    }
    // "1 1/2", "1½", "1 ½": a whole number and a fraction.
    let gap = rest.len() - rest.trim_start_matches(' ').len();
    if gap <= 1 {
        if let Some((part, more)) = fraction(&rest[gap..]) {
            return Some((whole + part, Style::Plain, length + gap + more));
        }
    }
    Some((whole, Style::Plain, length))
}

/// A number with a point, to as many places as a kitchen can weigh.
fn decimal(value: f64, mark: char) -> String {
    let places = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    let mut text = format!("{value:.places$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    text.replace('.', &mark.to_string())
}

fn shown(value: f64, style: Style) -> String {
    let mark = match style {
        Style::Decimal(mark) => return decimal(value, mark),
        Style::Plain => '.',
    };
    // Nobody measures 333 ⅓ grams.
    if value >= 20.0 {
        return decimal(value, mark);
    }
    let whole = value.floor();
    let rest = value - whole;
    let near = |part: f64| (rest - part).abs() <= 0.04;
    if near(0.0) || near(1.0) {
        let whole = if near(1.0) { whole + 1.0 } else { whole };
        // A little of something is not none of it.
        return if whole == 0.0 { decimal(value, mark) } else { format!("{whole:.0}") };
    }
    match PARTS.iter().find(|(part, _)| near(*part)) {
        Some((_, letter)) if whole == 0.0 => (*letter).to_string(),
        Some((_, letter)) => format!("{whole:.0} {letter}"),
        None => decimal(value, mark),
    }
}

/// An amount written for `from` people as it is for `to`: every number in
/// it changed, the words around them kept. The same amount when nothing
/// is to change, and when it has no number in it ("a pinch").
pub fn scaled(amount: &str, from: u32, to: u32) -> String {
    if from == to || from == 0 || to == 0 {
        return amount.into();
    }
    let by = f64::from(to) / f64::from(from);
    let mut out = String::new();
    let mut rest = amount;
    // What stands right before the rest: nothing, at the start.
    let mut before: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let opening = !before.is_some_and(char::is_alphanumeric);
        before = Some(c);
        match number(rest, opening) {
            Some((value, style, length)) => {
                out.push_str(&shown(value * by, style));
                before = rest[..length].chars().next_back();
                rest = &rest[length..];
            }
            // Digits that are no amount are kept whole, not read in part.
            None if c.is_ascii_digit() => {
                let length = rest.bytes().take_while(u8::is_ascii_digit).count();
                out.push_str(&rest[..length]);
                rest = &rest[length..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_scaled_as_they_are_written() {
        // Whole numbers stay whole where they can, and take a fraction where they cannot.
        assert_eq!(scaled("250", 4, 6), "375");
        assert_eq!(scaled("3", 4, 6), "4 ½");
        assert_eq!(scaled("1", 3, 2), "⅔");
        assert_eq!(scaled("1", 4, 1), "¼");
        assert_eq!(scaled("2", 4, 8), "4");
        // Fractions are read however they are written.
        assert_eq!(scaled("1/2", 2, 4), "1");
        assert_eq!(scaled("1 1/2", 2, 4), "3");
        assert_eq!(scaled("1½", 2, 1), "¾");
        assert_eq!(scaled("1 ½", 2, 4), "3");
        assert_eq!(scaled("¼", 1, 2), "½");
        // A number with a point or a comma keeps it.
        assert_eq!(scaled("0.5", 2, 3), "0.75");
        assert_eq!(scaled("0,5", 2, 4), "1");
        assert_eq!(scaled("1,5", 2, 3), "2,25");
        // One that starts at its point or its comma is one number, not two.
        assert_eq!(scaled(".5", 1, 2), "1");
        assert_eq!(scaled(",5", 1, 2), "1");
        assert_eq!(scaled(".5", 2, 3), "0.75");
        assert_eq!(scaled(",25", 1, 3), "0,75");
        assert_eq!(scaled(".25 to .5", 1, 2), "0.5 to 1");
        assert_eq!(scaled("1-.5", 1, 4), "4-2");
        // A point after a word, or after a number, starts none.
        assert_eq!(scaled("ca.100", 4, 2), "ca.50");
        assert_eq!(scaled("1.5.5", 1, 2), "3.10");
        // Every number of a range, and the words around them.
        assert_eq!(scaled("2-3", 4, 6), "3-4 ½");
        assert_eq!(scaled("ca. 100", 4, 2), "ca. 50");
        assert_eq!(scaled("2 to 3", 1, 2), "4 to 6");
        // What a scale cannot weigh is rounded.
        assert_eq!(scaled("250", 3, 4), "333");
        assert_eq!(scaled("25", 2, 3), "37.5");
        assert_eq!(scaled("1", 7, 1), "0.14");
    }

    #[test]
    fn what_is_not_to_change_does_not() {
        assert_eq!(scaled("1 1/2", 4, 4), "1 1/2");
        assert_eq!(scaled("a pinch", 4, 8), "a pinch");
        assert_eq!(scaled("", 4, 8), "");
        assert_eq!(scaled("2", 0, 8), "2");
        assert_eq!(scaled("2", 4, 0), "2");
        // No number, however long it is, is one to stumble over.
        assert_eq!(scaled("12345678901234567890", 1, 2), "12345678901234567890");
        assert_eq!(scaled("1/0", 1, 2), "2/0");
    }
}
