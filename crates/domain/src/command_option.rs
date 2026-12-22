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

/// `text` (what follows a command's name) as one value per option of `kinds`, in order:
/// a word each, a time as many words as read as one (at `now`, local), text before a time
/// every word up to it ([`words_before_time`]), and the last option the rest of the line
/// if it's text. Words left over go to the last value, so
/// a check of that value says what's wrong. Options nothing was typed for are empty.
pub fn split_line(kinds: &[OptionKind], text: &str, now: PrimitiveDateTime) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut values = Vec::with_capacity(kinds.len());
    let mut at = 0;
    for (i, kind) in kinds.iter().enumerate() {
        let rest = &words[at.min(words.len())..];
        let last = i + 1 == kinds.len();
        let take = match kind {
            _ if rest.is_empty() => 0,
            OptionKind::Text if last => rest.len(),
            OptionKind::Text if kinds[i + 1] == OptionKind::Time => {
                words_before_time(rest, &kinds[i + 2..], now)
            }
            OptionKind::Time => time_words(rest, now),
            _ => 1,
        };
        values.push(rest[..take].join(" "));
        at += take;
    }
    if at < words.len()
        && let Some(last) = values.last_mut()
    {
        let extra = words[at..].join(" ");
        *last = if last.is_empty() {
            extra
        } else {
            format!("{last} {extra}")
        };
    }
    values
}

/// How many of `words` (at least one) come before the time that ends the line, with at
/// most a word for each kind in `after`: "Rocket League 21:00 5" is two. All of them if
/// it ends in none; a number alone at the end ("Portal 2") is part of the text.
fn words_before_time(words: &[&str], after: &[OptionKind], now: PrimitiveDateTime) -> usize {
    let ends_line = |rest: &[&str]| {
        let Some(time) = time_prefix(rest, now) else {
            return false;
        };
        let bare = rest.len() == 1 && rest[0].chars().all(|c| c.is_ascii_digit());
        let left = &rest[time..];
        let last_is_text = after.last() == Some(&OptionKind::Text);
        let fits = (after.iter().zip(left))
            .all(|(kind, word)| *kind != OptionKind::Number || number_of(word).is_ok());
        !bare && fits && (last_is_text || left.len() <= after.len())
    };
    (1..words.len())
        .find(|&n| ends_line(&words[n..]))
        .unwrap_or(words.len())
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

    #[test]
    fn text_before_a_time_is_every_word_up_to_it() {
        let split = |line| split_line(&[Text, Time, Number], line, NOW);
        for (line, what, when, number) in [
            ("Valorant 21:00 5", "Valorant", "21:00", "5"),
            ("Rocket League 21:00 5", "Rocket League", "21:00", "5"),
            (
                "Rocket League tomorrow 21:00",
                "Rocket League",
                "tomorrow 21:00",
                "",
            ),
            (
                "Left 4 Dead 2 in 2 hours 4",
                "Left 4 Dead 2",
                "in 2 hours",
                "4",
            ),
            ("Rocket League", "Rocket League", "", ""),
            ("Portal 2", "Portal 2", "", ""),
            ("Valorant", "Valorant", "", ""),
            // What it can't make sense of is all text, rather than a wrong time.
            (
                "Valorant 21:00 with friends",
                "Valorant 21:00 with friends",
                "",
                "",
            ),
        ] {
            assert_eq!(split(line), [what, when, number], "{line}");
        }
        // Text at the end still takes the rest.
        let split = split_line(&[Text, Time, Text], "bins tomorrow 9:00 put them out", NOW);
        assert_eq!(split, ["bins", "tomorrow 9:00", "put them out"]);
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
        let remind = [Person, Time, Text];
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
        assert_eq!(split_line(&[Text], "  2d6  ", NOW), ["2d6"]);
    }

    #[test]
    fn words_left_over_go_to_the_last_value() {
        assert_eq!(split_line(&[Number], "3 4", NOW), ["3 4"]);
        assert_eq!(split_line(&[Text, Choice], "a b c", NOW), ["a", "b c"]);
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
