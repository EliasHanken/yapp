//! A slash command's typed options (M3 slice 11): what kinds there are, their bounds,
//! how a typed line splits into one value per option, and how a value of each kind
//! reads. The manifest declares the options, the desktop fills them in, and the server
//! checks every value with these rules before the bot sees it.

use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};

use crate::when::{WhenError, parse_when};
use crate::{MAX_SCHEDULE_AHEAD, has_hidden_characters};

/// Options one command may take.
pub const MAX_OPTIONS: usize = 10;
/// Choices one `choice` option may list.
pub const MAX_CHOICES: usize = 25;
/// Characters in one choice.
pub const MAX_CHOICE_CHARS: usize = 32;
/// Characters in an option's hint ("such as 2d6").
pub const MAX_HINT_CHARS: usize = 60;
/// Characters in one value as typed.
pub const MAX_VALUE_CHARS: usize = 500;
/// Characters in a number as typed.
const MAX_NUMBER_CHARS: usize = 32;
/// The most words a time may take in a typed line ("next friday at 9").
const MAX_TIME_WORDS: usize = 4;

/// What one option takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    /// A line of text: the rest of the line when it's the last option, else one word.
    Text,
    /// A number, such as `3` or `2.5`.
    Number,
    /// A member of the workspace, `@name`.
    Person,
    /// A channel the person can see, `#name`.
    Channel,
    /// One of the choices the manifest lists.
    Choice,
    /// A time ahead: `tomorrow 9:00`, `in 2 hours`, or an RFC 3339 instant.
    Time,
}

impl OptionKind {
    pub const ALL: [OptionKind; 6] = [
        OptionKind::Text,
        OptionKind::Number,
        OptionKind::Person,
        OptionKind::Channel,
        OptionKind::Choice,
        OptionKind::Time,
    ];

    /// The kind a manifest names.
    pub fn parse(name: &str) -> Option<OptionKind> {
        OptionKind::ALL.into_iter().find(|k| k.as_str() == name)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            OptionKind::Text => "text",
            OptionKind::Number => "number",
            OptionKind::Person => "person",
            OptionKind::Channel => "channel",
            OptionKind::Choice => "choice",
            OptionKind::Time => "time",
        }
    }
}

/// An option as [`split_line`] needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub kind: OptionKind,
    pub required: bool,
}

/// In a line, an option left empty that has a filled one after it: `_ tomorrow 9:00
/// stretch` leaves out who.
pub const EMPTY_VALUE: &str = "_";

/// `text` (what follows a command's name) as one value per option of `slots`, in order:
/// a word each, a time as many words as read as one (at `now`, local), text before a time
/// every word up to it ([`text_then_time`]), and the last option the rest of the line
/// if it's text. Words left over go to the last value, so
/// a check of that value says what's wrong. Options nothing was typed for are empty.
pub fn split_line(slots: &[Slot], text: &str, now: PrimitiveDateTime) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut takes: Vec<usize> = Vec::with_capacity(slots.len());
    while let Some((slot, after)) = slots[takes.len()..].split_first() {
        let rest = &words[takes.iter().sum()..];
        match slot.kind {
            _ if rest.is_empty() => takes.push(0),
            OptionKind::Text if after.is_empty() => takes.push(rest.len()),
            OptionKind::Text if after[0].kind == OptionKind::Time => {
                takes.extend(text_then_time(rest, after[0], &after[1..], now));
            }
            OptionKind::Time => takes.push(time_words(rest, now)),
            _ => takes.push(1),
        }
    }
    let mut left = words.as_slice();
    let mut values: Vec<String> = Vec::with_capacity(takes.len());
    for n in takes {
        let (value, rest) = left.split_at(n);
        values.push(value.join(" "));
        left = rest;
    }
    if !left.is_empty()
        && let Some(last) = values.last_mut()
    {
        if !last.is_empty() {
            last.push(' ');
        }
        last.push_str(&left.join(" "));
    }
    values
}

/// How many of `words` (at least one) are text and how many the `time` after it, with at
/// most a word for each option in `after` behind them: "Rocket League 21:00 5" is two and
/// one. Without a time it's all text, but for a number that ends the line, if a number
/// option may take it ("Valorant 5").
///
/// A number alone ("9") is a time only where one is required, or with text behind it;
/// "Portal 2" and "Valorant 5" don't start at two and at five.
fn text_then_time(
    words: &[&str],
    time: Slot,
    after: &[Slot],
    now: PrimitiveDateTime,
) -> [usize; 2] {
    let digits = |word: &str| word.chars().all(|c| c.is_ascii_digit());
    let numbered = after.first().is_some_and(|s| s.kind == OptionKind::Number);
    let time_from = |rest: &[&str]| {
        let len = match rest[0] {
            EMPTY_VALUE => 1,
            _ => time_prefix(rest, now)?,
        };
        let unsure = len == 1 && digits(rest[0]) && (numbered || rest.len() == 1);
        let left = &rest[len..];
        let fits = (after.iter().zip(left))
            .all(|(slot, word)| slot.kind != OptionKind::Number || number_of(word).is_ok());
        let last_is_text = after.last().is_some_and(|s| s.kind == OptionKind::Text);
        let ends = last_is_text || left.len() <= after.len();
        (fits && ends && (time.required || !unsure)).then_some(len)
    };
    if let Some(found) = (1..words.len()).find_map(|n| Some([n, time_from(&words[n..])?])) {
        return found;
    }
    let number = numbered
        && !time.required
        && after[1..].iter().all(|s| !s.required)
        && words.len() > 1
        && digits(words[words.len() - 1]);
    [words.len() - usize::from(number), 0]
}

/// How many of `words` (at least one) read as a time.
fn time_words(words: &[&str], now: PrimitiveDateTime) -> usize {
    time_prefix(words, now).unwrap_or(1)
}

/// How many of the first `words` read as a time, the most that do; `None` if none.
pub fn time_prefix(words: &[&str], now: PrimitiveDateTime) -> Option<usize> {
    (1..=words.len().min(MAX_TIME_WORDS)).rev().find(|&n| {
        let typed = words[..n].join(" ");
        OffsetDateTime::parse(&typed, &Rfc3339).is_ok()
            || matches!(parse_when(&typed, now), Ok(_) | Err(WhenError::Past))
    })
}

/// Words that may follow a time to say it more exactly ("tomorrow" "at" "9" "am").
const TIME_WORDS: [&str; 33] = [
    "am",
    "pm",
    "a.m.",
    "p.m.",
    "at",
    "in",
    "next",
    "m",
    "min",
    "mins",
    "minute",
    "minutes",
    "h",
    "hr",
    "hrs",
    "hour",
    "hours",
    "d",
    "day",
    "days",
    "week",
    "weeks",
    "today",
    "tomorrow",
    "tonight",
    "morning",
    "afternoon",
    "evening",
    "noon",
    "midnight",
    "tmr",
    "tmrw",
    "weekday",
];
/// The days of the week, which may follow a time word too ("next friday").
const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// Whether `word`, perhaps only begun, could still be part of a time: a number, or the
/// start of a word times use. While typing a time, a word that can't be is the next
/// option's.
pub fn may_continue_time(word: &str) -> bool {
    let word = word.to_lowercase();
    word.is_empty()
        || word.starts_with(|c: char| c.is_ascii_digit())
        || TIME_WORDS
            .iter()
            .chain(&WEEKDAYS)
            .any(|w| w.starts_with(&word))
}

/// Why a value can't be its option's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OptionError {
    #[error("is missing")]
    Missing,
    #[error("is longer than {max} characters")]
    TooLong { max: usize },
    #[error("must be one line without hidden characters")]
    Hidden,
    #[error("isn't a number")]
    NotNumber,
    #[error("must be one of {0}")]
    NotAChoice(String),
    #[error("isn't a time: say “tomorrow 9:00”, “in 2 hours” or a date")]
    NotTime,
    #[error("has passed")]
    Past,
    #[error("is more than a year ahead")]
    TooFar,
    #[error("isn't anyone in this workspace")]
    NoSuchPerson,
    #[error("isn't a channel you can see here")]
    NoSuchChannel,
}

/// A value as typed: trimmed, at most [`MAX_VALUE_CHARS`], one line, nothing hidden.
/// `None` when it's empty.
pub fn typed_value(text: &str) -> Result<Option<&str>, OptionError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MAX_VALUE_CHARS {
        return Err(OptionError::TooLong {
            max: MAX_VALUE_CHARS,
        });
    }
    if text.contains(['\n', '\r']) || has_hidden_characters(text) {
        return Err(OptionError::Hidden);
    }
    Ok(Some(text))
}

/// A number: finite, at most 32 characters.
pub fn number_of(text: &str) -> Result<f64, OptionError> {
    let text = text.trim();
    if text.len() > MAX_NUMBER_CHARS {
        return Err(OptionError::NotNumber);
    }
    text.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or(OptionError::NotNumber)
}

/// The choice `text` names (case aside), as the manifest writes it.
pub fn choice_of<'c>(text: &str, choices: &'c [String]) -> Result<&'c str, OptionError> {
    let text = text.trim();
    choices
        .iter()
        .find(|c| c.eq_ignore_ascii_case(text))
        .map(String::as_str)
        .ok_or_else(|| OptionError::NotAChoice(choices.join(", ")))
}

/// The username in `@name` or `name`.
pub fn person_name(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('@').unwrap_or(text)
}

/// The channel name in `#name` or `name`.
pub fn channel_name(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('#').unwrap_or(text)
}

/// A time ahead, at most a year: an RFC 3339 instant, or words [`parse_when`] reads in
/// the person's time, `offset` from UTC.
pub fn time_of(
    text: &str,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> Result<OffsetDateTime, OptionError> {
    let text = text.trim();
    let at = match OffsetDateTime::parse(text, &Rfc3339) {
        Ok(at) => at,
        Err(_) => {
            let local = now.to_offset(offset);
            let here = PrimitiveDateTime::new(local.date(), local.time());
            match parse_when(text, here) {
                Ok(at) => at.assume_offset(offset),
                Err(WhenError::Past) => return Err(OptionError::Past),
                Err(WhenError::Unclear) => return Err(OptionError::NotTime),
            }
        }
    };
    if at <= now {
        return Err(OptionError::Past);
    }
    if at - now > MAX_SCHEDULE_AHEAD {
        return Err(OptionError::TooFar);
    }
    Ok(at.to_offset(UtcOffset::UTC))
}

#[cfg(test)]
mod tests {
    use time::macros::{datetime, offset};

    use super::*;
    use OptionKind::*;

    /// A Wednesday afternoon.
    const NOW: PrimitiveDateTime = datetime!(2026-12-16 14:10);

    /// Options of `kinds`, none required.
    fn free<const N: usize>(kinds: [OptionKind; N]) -> [Slot; N] {
        kinds.map(|kind| Slot {
            kind,
            required: false,
        })
    }

    /// The same, all required.
    fn needed<const N: usize>(kinds: [OptionKind; N]) -> [Slot; N] {
        kinds.map(|kind| Slot {
            kind,
            required: true,
        })
    }

    #[test]
    fn text_before_a_time_is_every_word_up_to_it() {
        let split = |line| split_line(&free([Text, Time, Number]), line, NOW);
        for (line, what, when, number) in [
            ("Valorant 21:00 5", "Valorant", "21:00", "5"),
            ("Rocket League 21:00 5", "Rocket League", "21:00", "5"),
            ("Raid tomorrow 21:00", "Raid", "tomorrow 21:00", ""),
            ("Minecraft at 20:00 4", "Minecraft", "at 20:00", "4"),
            (
                "Minecraft tonight at 20:00",
                "Minecraft",
                "tonight at 20:00",
                "",
            ),
            (
                "Left 4 Dead 2 in 2 hours 4",
                "Left 4 Dead 2",
                "in 2 hours",
                "4",
            ),
            ("Rocket League", "Rocket League", "", ""),
            ("Valorant", "Valorant", "", ""),
            ("5", "5", "", ""),
            // A number alone isn't an optional time: it's the number.
            ("Valorant 5", "Valorant", "", "5"),
            ("Rocket League 5", "Rocket League", "", "5"),
            ("Battlefield 6 4", "Battlefield 6", "", "4"),
            ("Civ 6 21:00", "Civ 6", "21:00", ""),
            // A pill left empty keeps its place.
            ("Portal 2 _ 4", "Portal 2", "_", "4"),
            // What it can't make sense of is all text, rather than a wrong time.
            (
                "Chess 21:00 with friends",
                "Chess 21:00 with friends",
                "",
                "",
            ),
        ] {
            assert_eq!(split(line), [what, when, number], "{line}");
        }
        // Text at the end still takes the rest.
        let bins = free([Text, Time, Text]);
        let split = split_line(&bins, "bins tomorrow 9:00 put them out", NOW);
        assert_eq!(split, ["bins", "tomorrow 9:00", "put them out"]);
        let split = split_line(&bins, "bins 9 put them out", NOW);
        assert_eq!(split, ["bins", "9", "put them out"]);
        let split = split_line(&free([Text, Time]), "Portal 2", NOW);
        assert_eq!(split, ["Portal 2", ""]);
    }

    #[test]
    fn a_number_alone_is_the_time_where_one_is_required() {
        let split = |line| split_line(&needed([Text, Time]), line, NOW);
        assert_eq!(split("bins 9"), ["bins", "9"]);
        assert_eq!(split("put the bins out 9"), ["put the bins out", "9"]);
        assert_eq!(split("put the bins out"), ["put the bins out", ""]);
        let split = split_line(&needed([Text, Time, Number]), "bins 9 5", NOW);
        assert_eq!(split, ["bins", "9", "5"]);
        let split = split_line(&needed([Text, Time, Number]), "bins 9", NOW);
        assert_eq!(split, ["bins", "9", ""]);
    }

    #[test]
    fn a_word_that_cant_go_on_a_time_ends_it() {
        let words = |t: &'static str| t.split_whitespace().collect::<Vec<_>>();
        assert_eq!(time_prefix(&words("tomorrow 9:00 water"), NOW), Some(2));
        assert_eq!(time_prefix(&words("in 2 hours"), NOW), Some(3));
        assert_eq!(time_prefix(&words("water"), NOW), None);
        for more in [
            "9", "9:3", "a", "am", "p", "at", "min", "hou", "w", "wed", "mor", "noon",
        ] {
            assert!(may_continue_time(more), "{more}");
        }
        for word in ["wa", "water", "stretch", "@bob", "#general", "plants"] {
            assert!(!may_continue_time(word), "{word}");
        }
    }

    #[test]
    fn a_kind_reads_from_its_name() {
        for kind in OptionKind::ALL {
            assert_eq!(OptionKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(OptionKind::parse("user"), None);
    }

    #[test]
    fn a_line_splits_a_word_each_a_time_as_long_as_it_reads_and_the_rest_to_text() {
        let remind = free([Person, Time, Text]);
        assert_eq!(
            split_line(&remind, "@bob tomorrow 9:00 water the plants", NOW),
            ["@bob", "tomorrow 9:00", "water the plants"]
        );
        assert_eq!(
            split_line(&remind, "@bob in 2 hours stretch", NOW),
            ["@bob", "in 2 hours", "stretch"]
        );
        assert_eq!(split_line(&remind, "@bob", NOW), ["@bob", "", ""]);
        assert_eq!(split_line(&remind, "", NOW), ["", "", ""]);
        assert_eq!(split_line(&free([Text]), "  2d6  ", NOW), ["2d6"]);
    }

    #[test]
    fn words_left_over_go_to_the_last_value() {
        assert_eq!(split_line(&free([Number]), "3 4", NOW), ["3 4"]);
        assert_eq!(
            split_line(&free([Text, Choice]), "a b c", NOW),
            ["a", "b c"]
        );
    }

    #[test]
    fn a_value_is_one_line_bounded_and_without_hidden_characters() {
        assert_eq!(typed_value("  hi "), Ok(Some("hi")));
        assert_eq!(typed_value("   "), Ok(None));
        assert_eq!(typed_value("a\nb"), Err(OptionError::Hidden));
        assert_eq!(typed_value("a\u{202e}b"), Err(OptionError::Hidden));
        let long = "x".repeat(MAX_VALUE_CHARS + 1);
        assert_eq!(
            typed_value(&long),
            Err(OptionError::TooLong {
                max: MAX_VALUE_CHARS
            })
        );
    }

    #[test]
    fn a_number_is_finite() {
        assert_eq!(number_of("2.5"), Ok(2.5));
        assert_eq!(number_of("-3"), Ok(-3.0));
        for bad in ["inf", "NaN", "two", "", "1e999"] {
            assert_eq!(number_of(bad), Err(OptionError::NotNumber), "{bad}");
        }
    }

    #[test]
    fn a_choice_is_one_of_the_listed_case_aside() {
        let choices = ["Small".to_owned(), "Large".to_owned()];
        assert_eq!(choice_of("large", &choices), Ok("Large"));
        assert_eq!(
            choice_of("huge", &choices),
            Err(OptionError::NotAChoice("Small, Large".to_owned()))
        );
    }

    #[test]
    fn a_time_reads_in_the_persons_zone_and_is_ahead_within_a_year() {
        let now = datetime!(2026-12-16 13:10 UTC);
        let cet = offset!(+1);
        // 09:00 in their zone is 08:00 UTC.
        assert_eq!(
            time_of("tomorrow 9:00", now, cet),
            Ok(datetime!(2026-12-17 8:00 UTC))
        );
        assert_eq!(
            time_of("in 2 hours", now, cet),
            Ok(datetime!(2026-12-16 15:10 UTC))
        );
        assert_eq!(
            time_of("2026-12-20T10:00:00Z", now, cet),
            Ok(datetime!(2026-12-20 10:00 UTC))
        );
        assert_eq!(
            time_of("2026-12-01T10:00:00Z", now, cet),
            Err(OptionError::Past)
        );
        assert_eq!(
            time_of("2028-12-01T10:00:00Z", now, cet),
            Err(OptionError::TooFar)
        );
        assert_eq!(time_of("someday", now, cet), Err(OptionError::NotTime));
    }

    #[test]
    fn a_name_may_come_with_its_sign() {
        assert_eq!(person_name(" @bob"), "bob");
        assert_eq!(person_name("bob"), "bob");
        assert_eq!(channel_name("#general"), "general");
    }
}
