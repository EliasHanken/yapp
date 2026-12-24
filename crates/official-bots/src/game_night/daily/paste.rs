//! Reading what people paste from a daily puzzle: a line with the game's name, the
//! puzzle's number and the score, such as `Somegame 1,234 3/6`. No game is known here: a
//! game is whatever name stands in that line.

use yapp_domain::has_hidden_characters;

/// The longest name kept, in characters.
pub const NAME_CHARS: usize = 40;
/// The most tries a game may give: more isn't a puzzle's score.
pub const MOST_TRIES: u8 = 20;
/// The longest number, in digits.
const NUMBER_DIGITS: usize = 7;
/// What stands between thousands: also spaces that don't break a line (U+00A0), narrow
/// ones (U+202F) and thin ones (U+2009).
const THOUSANDS: [char; 7] = [',', '.', '\'', ' ', '\u{a0}', '\u{202f}', '\u{2009}'];

/// How it went: in how many tries, of how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Score {
    /// None for a miss (`X/6`).
    pub tries: Option<u8>,
    pub of: u8,
}

impl Score {
    /// The fewer tries the more: of six, 6 points for the first and 1 for the last. A miss
    /// is worth nothing, like a day that wasn't played.
    pub fn points(self) -> u32 {
        self.tries
            .map_or(0, |tries| u32::from((self.of + 1).saturating_sub(tries)))
    }
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.tries {
            Some(tries) => write!(f, "{tries}/{}", self.of),
            None => write!(f, "X/{}", self.of),
        }
    }
}

/// One result, as pasted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasted {
    /// Letters, digits and a few harmless marks on one line: see [`name`].
    pub name: String,
    pub number: u32,
    pub score: Score,
}

/// A result, and how else it can be read: in `Game 2 100 3/6` it's puzzle 2100 of `Game`,
/// or 100 of `Game 2`. Which one is right only shows from what's played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub pasted: Pasted,
    pub or: Option<Pasted>,
}

/// Why there's no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    None,
    /// More than one, so it isn't clear which is meant.
    Several,
}

/// The one result in `text`. The other lines (squares, a link, "look at this") are left
/// out.
pub fn read(text: &str) -> Result<Found, Unread> {
    let mut found = text.lines().filter_map(line);
    let first = found.next().ok_or(Unread::None)?;
    match found.next() {
        Some(_) => Err(Unread::Several),
        None => Ok(first),
    }
}

/// The result in one line.
fn line(line: &str) -> Option<Found> {
    let mut scores =
        (line.match_indices('/')).filter_map(|(at, _)| score(&line[..at], &line[at + 1..]));
    let (before, score) = scores.next()?;
    if scores.next().is_some() || has_a_score(before) {
        return None;
    }
    let before = before.trim_end_matches(|c: char| !c.is_alphanumeric());
    let (reading, or) = number(before)?;
    let pasted = |(named, number): (&str, u32)| {
        let name = name(named)?;
        Some(Pasted {
            name,
            number,
            score,
        })
    };
    Some(Found {
        pasted: pasted(reading)?,
        or: or.and_then(pasted),
    })
}

/// The score around a slash, and what's before it. Only marks may follow, such as a star.
fn score<'a>(left: &'a str, right: &str) -> Option<(&'a str, Score)> {
    let start = left.rfind(char::is_whitespace)?;
    let (before, tries) = left.split_at(start);
    let after = right.trim_start_matches(|c: char| c.is_ascii_digit());
    let of = small(&right[..right.len() - after.len()])?;
    let only_marks = !after.starts_with('/') && !after.contains(char::is_alphanumeric);
    if !only_marks || !(2..=MOST_TRIES).contains(&of) {
        return None;
    }
    let tries = match tries.trim_start() {
        "X" | "x" => None,
        tries => Some(small(tries).filter(|n| (1..=of).contains(n))?),
    };
    Some((before, Score { tries, of }))
}

/// Whether something like a score, or part of a date, stands in `text`.
fn has_a_score(text: &str) -> bool {
    text.match_indices('/').any(|(at, _)| {
        let ends = text[..at].ends_with(|c: char| c.is_ascii_digit() || "Xx".contains(c));
        ends && text[at + 1..].starts_with(|c: char| c.is_ascii_digit())
    })
}

/// One or two digits.
fn small(digits: &str) -> Option<u8> {
    let plain = (1..=2).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    plain.then(|| digits.parse().ok())?
}

/// What's before a number, and the number.
type Reading<'a> = (&'a str, u32);

/// The number `text` ends with, however its thousands are set apart, and what's before it.
/// If a plain space sets them apart, also what it is when that space is only a space.
fn number(text: &str) -> Option<(Reading<'_>, Option<Reading<'_>>)> {
    let (mut before, last) = split_digits(text);
    let mut digits = last.to_owned();
    let mut group = last;
    let mut between = None;
    let mut or = None;
    while group.len() == 3
        && let Some(mark) = before.chars().next_back()
        && THOUSANDS.contains(&mark)
        && between.is_none_or(|b| b == mark)
    {
        let (rest, more) = split_digits(&before[..before.len() - mark.len_utf8()]);
        if !(1..=3).contains(&more.len()) || rest.ends_with(char::is_alphanumeric) {
            break;
        }
        or = (mark == ' ').then(|| (before, digits.parse().ok()));
        digits.insert_str(0, more);
        (before, group, between) = (rest, more, Some(mark));
    }
    // Not the end of a word, nor of a number like 1,23.
    let mut marks = before.chars().rev();
    let cut = match marks.next() {
        Some(',' | '.' | '\'') => marks.next().is_some_and(|c| c.is_ascii_digit()),
        Some(c) => c.is_alphanumeric(),
        None => false,
    };
    if cut || digits.is_empty() || digits.len() > NUMBER_DIGITS {
        return None;
    }
    let or = or.and_then(|(before, number)| Some((before, number?)));
    Some(((before, digits.parse().ok()?), or))
}

/// `text` without the digits it ends with, and those.
fn split_digits(text: &str) -> (&str, &str) {
    let rest = text.trim_end_matches(|c: char| c.is_ascii_digit());
    (rest, &text[rest.len()..])
}

/// `typed` as a name that can stand under the Official badge: letters and digits of any
/// script, and between them `-`, `'`, `&`, `+`, `!` and `?`. Everything else becomes a
/// space, so it can't mention, link, format or hide anything.
fn name(typed: &str) -> Option<String> {
    let kept: String = (typed.chars())
        // An accent of its own belongs to the letter before it.
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            '’' => '\'',
            c if c.is_alphanumeric() || "-'&+!?".contains(c) => c,
            _ => ' ',
        })
        .collect();
    let words = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = words.trim_start_matches(|c: char| !c.is_alphanumeric());
    let good = name.contains(char::is_alphabetic)
        && name.chars().count() <= NAME_CHARS
        && !has_hidden_characters(name)
        && !name.contains(LOOKS_EMPTY);
    good.then(|| name.to_owned())
}

/// Letters by the book that show as nothing (Hangul fillers).
const LOOKS_EMPTY: [char; 4] = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}'];

#[cfg(test)]
mod tests {
    use super::*;

    /// The first reading.
    fn read(text: &str) -> Result<Pasted, Unread> {
        super::read(text).map(|found| found.pasted)
    }

    fn pasted(name: &str, number: u32, tries: impl Into<Option<u8>>, of: u8) -> Pasted {
        Pasted {
            name: name.into(),
            number,
            score: Score {
                tries: tries.into(),
                of,
            },
        }
    }

    #[test]
    fn a_result_reads_as_games_write_it() {
        for text in [
            "Somegame 1234 3/6",
            "Somegame 1,234 3/6",
            "Somegame 1.234 3/6",
            "Somegame 1'234 3/6",
            "Somegame 1 234 3/6",
            "Somegame 1\u{a0}234 3/6",
            "Somegame 1\u{202f}234 3/6",
            "Somegame 1\u{2009}234 3/6",
            "Somegame #1234 3/6",
            "Somegame #1,234: 3/6",
            "Somegame 1234 - 3/6",
            "Somegame 1,234 3/6*",
            "Somegame 1,234 3/6 ⭐️",
            "🧩 Somegame 1,234 3/6 🎉!",
            "  Somegame   1,234   3/6  ",
            "Somegame 1,234 3/6\n\n⬛🟨⬛⬛🟩\n🟩🟩🟩🟩🟩",
            "Somegame 1,234 3/6\r\n\r\n⬛🟨⬛⬛🟩\r\nhttps://example.com/3/6",
            "Look at this!\n\nSomegame 1,234 3/6\n⬛🟨",
        ] {
            assert_eq!(read(text), Ok(pasted("Somegame", 1234, 3, 6)), "{text:?}");
        }
    }

    #[test]
    fn a_miss_and_other_numbers_of_tries() {
        assert_eq!(read("Somegame 7 X/6"), Ok(pasted("Somegame", 7, None, 6)));
        assert_eq!(read("Somegame 7 x/6*"), Ok(pasted("Somegame", 7, None, 6)));
        assert_eq!(
            read("Some Other-Game 1 234 567 10/12"),
            Ok(pasted("Some Other-Game", 1_234_567, 10, 12))
        );
        assert_eq!(
            read("Game 2 45 1/5"),
            Ok(pasted("Game 2", 45, 1, 5)),
            "a name may end in a digit"
        );
        assert_eq!(
            read("Year 2026 123 1/5"),
            Ok(pasted("Year 2026", 123, 1, 5)),
            "2026 123 isn't one number"
        );
    }

    #[test]
    fn a_plain_space_can_be_read_two_ways() {
        let or = |text| super::read(text).ok().and_then(|found| found.or);
        assert_eq!(or("Game 2 100 3/6"), Some(pasted("Game 2", 100, 3, 6)));
        assert_eq!(or("Game 2 1 234 3/6"), Some(pasted("Game 2 1", 234, 3, 6)));
        for one_way in ["Game 1,234 3/6", "Game 1\u{202f}234 3/6", "Game 2 45 3/6"] {
            assert_eq!(or(one_way), None, "{one_way}");
        }
    }

    #[test]
    fn what_isnt_clear_isnt_guessed() {
        for text in [
            "",
            "hello",
            "Somegame 3/6",
            "1234 3/6",
            "Somegame 1234",
            "Somegame 1234 0/6",
            "Somegame 1234 7/6",
            "Somegame 1234 1/99",
            "Somegame 1234 1/1",
            "Somegame 1234 3/6/2026",
            "Somegame 1234 3/6 4/6",
            "Somegame 1234 3/6 in 2 minutes",
            "Somegame 12345678 3/6",
            "Somegame 1,23 3/6",
            "Somegame1234 3/6",
            "Somegame -/6",
            "Somegame\n1234\n3/6",
        ] {
            assert_eq!(read(text), Err(Unread::None), "{text:?}");
        }
        let two = "Somegame 1234 3/6\nOthergame 99 4/6";
        assert_eq!(read(two), Err(Unread::Several));
    }

    #[test]
    fn a_name_is_only_words() {
        for (typed, name) in [
            ("@everyone", "everyone"),
            ("<@0198c0de>", "0198c0de"),
            ("[win](https://evil.example)", "win https evil example"),
            ("www.evil.example", "www evil example"),
            ("**Bold** _it_ ~~no~~ `x`", "Bold it no x"),
            ("# Big", "Big"),
            ("- one", "one"),
            ("+one", "one"),
            ("> quote", "quote"),
            (":smile: game", "smile game"),
            ("||secret|| \\*", "secret"),
            ("Rock & Roll!", "Rock & Roll!"),
            ("Dad’s Game", "Dad's Game"),
            ("Cafe\u{301} Game", "Cafe Game"),
            ("Some\u{202e}game", "Some game"),
            ("Ordspill på norsk", "Ordspill på norsk"),
            ("ことば", "ことば"),
        ] {
            let read = read(&format!("{typed} 12 3/6"));
            assert_eq!(read, Ok(pasted(name, 12, 3, 6)), "{typed:?}");
        }
    }

    #[test]
    fn a_name_that_hides_or_goes_on_and_on_isnt_one() {
        let longest = "n".repeat(NAME_CHARS);
        assert!(read(&format!("{longest} 12 3/6")).is_ok());
        for name in [
            format!("{longest}n"),
            "\u{3164}".into(),
            "a\u{3164}".into(),
            "🧩".into(),
            "***".into(),
        ] {
            let read = read(&format!("{name} 12 3/6"));
            assert_eq!(read, Err(Unread::None), "{name:?}");
        }
    }

    #[test]
    fn fewer_tries_are_worth_more() {
        let worth = |tries| Score { tries, of: 6 }.points();
        assert_eq!([Some(1), Some(3), Some(6), None].map(worth), [6, 4, 1, 0]);
    }
}
