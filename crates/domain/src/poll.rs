//! Polls (#161): a question on a message, 2–10 options, one choice or many, and maybe
//! an end. The rules here are the ones the server enforces and the app checks before
//! sending, so both say the same thing.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::text::{LineError, single_line};

/// Fewest options a poll may have.
pub const MIN_POLL_OPTIONS: usize = 2;
/// Most options a poll may have.
pub const MAX_POLL_OPTIONS: usize = 10;
/// Longest question, in Unicode scalar values.
pub const MAX_POLL_QUESTION_CHARS: usize = 300;
/// Longest option, in Unicode scalar values.
pub const MAX_POLL_OPTION_CHARS: usize = 80;
/// Shortest time a poll may run for.
pub const MIN_POLL_DURATION: Duration = Duration::from_secs(60);
/// Longest time a poll may run for.
pub const MAX_POLL_DURATION: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Whether a person may pick one option or several.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PollChoice {
    /// One option: a new vote replaces the old one.
    #[default]
    One,
    /// Any number of options.
    Many,
    /// A kind a newer server knows: the poll is shown, and voting is left to the
    /// server's answer. Never stored or accepted.
    #[serde(other)]
    Unknown,
}

impl PollChoice {
    /// The stored form.
    pub fn as_str(self) -> &'static str {
        match self {
            PollChoice::One => "one",
            PollChoice::Many => "many",
            PollChoice::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<PollChoice> {
        match s {
            "one" => Some(PollChoice::One),
            "many" => Some(PollChoice::Many),
            _ => None,
        }
    }

    /// Your picks after voting for (`on`) or taking back `option`, given those you had:
    /// in one-choice mode a vote replaces the old one. Picks keep their order; a new one
    /// goes last.
    pub fn after_vote<T: PartialEq + Clone>(self, mine: &[T], option: &T, on: bool) -> Vec<T> {
        match (self, on) {
            (_, false) => mine.iter().filter(|o| *o != option).cloned().collect(),
            (PollChoice::One, true) => vec![option.clone()],
            (PollChoice::Many, true) if mine.contains(option) => mine.to_vec(),
            (PollChoice::Many, true) => {
                let mut now = mine.to_vec();
                now.push(option.clone());
                now
            }
            // No guess: the server's answer says what the vote did.
            (PollChoice::Unknown, true) => mine.to_vec(),
        }
    }
}

crate::known::known_unless_unknown!(PollChoice);

/// What's wrong with a poll.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PollError {
    #[error("a poll needs a question")]
    NoQuestion,
    #[error("a poll's question is at most {MAX_POLL_QUESTION_CHARS} characters")]
    QuestionTooLong,
    #[error("a poll's question must be a single line")]
    QuestionNotOneLine,
    #[error("a poll needs at least {MIN_POLL_OPTIONS} options")]
    TooFewOptions,
    #[error("a poll has at most {MAX_POLL_OPTIONS} options")]
    TooManyOptions,
    #[error("option {0} is empty")]
    EmptyOption(usize),
    #[error("option {0} is longer than {MAX_POLL_OPTION_CHARS} characters")]
    OptionTooLong(usize),
    #[error("option {0} must be a single line")]
    OptionNotOneLine(usize),
    #[error("option {0} is the same as another")]
    SameOption(usize),
    #[error("a poll runs for at least a minute and at most 30 days")]
    BadDuration,
}

/// A poll's question: one line, not blank, trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct PollQuestion(String);

impl PollQuestion {
    pub fn parse(input: &str) -> Result<PollQuestion, PollError> {
        match single_line(input, MAX_POLL_QUESTION_CHARS) {
            Ok(q) => Ok(PollQuestion(q)),
            Err(LineError::Empty) => Err(PollError::NoQuestion),
            Err(LineError::Control) => Err(PollError::QuestionNotOneLine),
            Err(LineError::TooLong) => Err(PollError::QuestionTooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// A poll's options: 2–10, each one line, none blank, none the same as another
/// (ignoring case), each trimmed. Numbered from 1 in errors, as people count them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct PollOptions(Vec<String>);

impl PollOptions {
    pub fn parse<S: AsRef<str>>(options: &[S]) -> Result<PollOptions, PollError> {
        if options.len() < MIN_POLL_OPTIONS {
            return Err(PollError::TooFewOptions);
        }
        if options.len() > MAX_POLL_OPTIONS {
            return Err(PollError::TooManyOptions);
        }
        let mut out: Vec<String> = Vec::with_capacity(options.len());
        for (i, option) in options.iter().enumerate() {
            let n = i + 1;
            let text =
                single_line(option.as_ref(), MAX_POLL_OPTION_CHARS).map_err(|e| match e {
                    LineError::Empty => PollError::EmptyOption(n),
                    LineError::Control => PollError::OptionNotOneLine(n),
                    LineError::TooLong => PollError::OptionTooLong(n),
                })?;
            let folded = text.to_lowercase();
            if out.iter().any(|o| o.to_lowercase() == folded) {
                return Err(PollError::SameOption(n));
            }
            out.push(text);
        }
        Ok(PollOptions(out))
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<String> {
        self.0
    }
}

/// How long a poll runs, if it ends on its own: between [`MIN_POLL_DURATION`] and
/// [`MAX_POLL_DURATION`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollDuration(Duration);

impl PollDuration {
    pub fn from_secs(secs: u64) -> Result<PollDuration, PollError> {
        let d = Duration::from_secs(secs);
        if (MIN_POLL_DURATION..=MAX_POLL_DURATION).contains(&d) {
            Ok(PollDuration(d))
        } else {
            Err(PollError::BadDuration)
        }
    }

    pub fn get(self) -> Duration {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vote_in_a_poll_of_a_newer_kind_waits_for_the_server() {
        let (a, b) = (1, 2);
        assert_eq!(PollChoice::Unknown.after_vote(&[a], &b, true), vec![a]);
        assert_eq!(PollChoice::Unknown.after_vote(&[a, b], &b, false), vec![a]);
        assert_eq!(
            PollChoice::parse("unknown"),
            None,
            "never read from storage"
        );
    }

    #[test]
    fn a_question_is_one_trimmed_line() {
        assert_eq!(
            PollQuestion::parse("  Lunch?  ").unwrap().as_str(),
            "Lunch?"
        );
        assert_eq!(PollQuestion::parse(" "), Err(PollError::NoQuestion));
        assert_eq!(
            PollQuestion::parse("a\nb"),
            Err(PollError::QuestionNotOneLine)
        );
        let long = "x".repeat(MAX_POLL_QUESTION_CHARS + 1);
        assert_eq!(PollQuestion::parse(&long), Err(PollError::QuestionTooLong));
        assert!(PollQuestion::parse(&long[1..]).is_ok());
    }

    #[test]
    fn options_are_two_to_ten_distinct_lines() {
        let ok = PollOptions::parse(&[" Pizza ", "Sushi"]).unwrap();
        assert_eq!(ok.as_slice(), ["Pizza", "Sushi"]);
        assert_eq!(
            PollOptions::parse(&["Pizza"]),
            Err(PollError::TooFewOptions)
        );
        let eleven: Vec<String> = (0..11).map(|i| format!("o{i}")).collect();
        assert_eq!(PollOptions::parse(&eleven), Err(PollError::TooManyOptions));
        assert!(PollOptions::parse(&eleven[..10]).is_ok());
        assert_eq!(
            PollOptions::parse(&["Pizza", " "]),
            Err(PollError::EmptyOption(2))
        );
        assert_eq!(
            PollOptions::parse(&["Pizza", "pizza"]),
            Err(PollError::SameOption(2)),
            "case doesn't make it another option"
        );
        assert_eq!(
            PollOptions::parse(&["a\tb", "c"]),
            Err(PollError::OptionNotOneLine(1))
        );
        let long = "x".repeat(MAX_POLL_OPTION_CHARS + 1);
        assert_eq!(
            PollOptions::parse(&["a", long.as_str()]),
            Err(PollError::OptionTooLong(2))
        );
    }

    #[test]
    fn a_poll_runs_a_minute_to_thirty_days() {
        assert_eq!(PollDuration::from_secs(59), Err(PollError::BadDuration));
        assert!(PollDuration::from_secs(60).is_ok());
        assert!(PollDuration::from_secs(30 * 86_400).is_ok());
        assert_eq!(
            PollDuration::from_secs(30 * 86_400 + 1),
            Err(PollError::BadDuration)
        );
    }

    #[test]
    fn one_choice_replaces_and_many_adds() {
        let one = PollChoice::One;
        assert_eq!(one.after_vote(&[1], &2, true), [2]);
        assert_eq!(one.after_vote(&[2], &2, false), Vec::<i32>::new());
        assert_eq!(one.after_vote(&[], &2, true), [2]);
        let many = PollChoice::Many;
        assert_eq!(many.after_vote(&[1], &2, true), [1, 2]);
        assert_eq!(
            many.after_vote(&[1, 2], &2, true),
            [1, 2],
            "once per option"
        );
        assert_eq!(many.after_vote(&[1, 2], &1, false), [2]);
        assert_eq!(PollChoice::parse(one.as_str()), Some(one));
        assert_eq!(PollChoice::parse(many.as_str()), Some(many));
        assert_eq!(PollChoice::parse("all"), None);
    }
}
