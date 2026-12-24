//! A workspace's welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md): what
//! the workspace is, its rules, which newcomers agree to before they post, and where to
//! start. Both texts are plain text shown to every member, so nothing in them may pass for
//! other text.

use serde::Serialize;

use crate::text::{LineError, has_hidden_characters, single_line};

/// Longest description, in Unicode scalar values.
pub const MAX_DESCRIPTION_CHARS: usize = 500;
/// Most lines a description may have.
pub const MAX_DESCRIPTION_LINES: usize = 6;
/// Longest rules, in Unicode scalar values.
pub const MAX_RULES_CHARS: usize = 4000;
/// Most lines the rules may have.
pub const MAX_RULES_LINES: usize = 50;
/// Most channels a welcome page suggests.
pub const MAX_SUGGESTED_CHANNELS: usize = 5;
/// Longest line about what to do in one of them, in Unicode scalar values.
pub const MAX_TO_DO_CHARS: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WelcomeTextError {
    #[error("{what} is at most {max} characters")]
    TooLong { what: &'static str, max: usize },
    #[error("{what} is at most {max} lines")]
    TooManyLines { what: &'static str, max: usize },
    #[error("{what} can't contain hidden characters (on line {line})")]
    Hidden { what: &'static str, line: usize },
}

/// What to do first in a suggested channel, like "Tell us your favourite game": one line of
/// at most [`MAX_TO_DO_CHARS`] characters, or empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct ToDo(String);

impl ToDo {
    pub fn parse(input: &str) -> Result<ToDo, WelcomeTextError> {
        let what = "what to do in a channel";
        match single_line(input, MAX_TO_DO_CHARS) {
            Ok(line) => Ok(ToDo(line)),
            Err(LineError::Empty) => Ok(ToDo::default()),
            Err(LineError::Control) => Err(WelcomeTextError::Hidden { what, line: 1 }),
            Err(LineError::TooLong) => Err(WelcomeTextError::TooLong {
                what,
                max: MAX_TO_DO_CHARS,
            }),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a workspace is, in a few lines: may be empty, at most
/// [`MAX_DESCRIPTION_CHARS`] characters on [`MAX_DESCRIPTION_LINES`] lines.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct Description(String);

impl Description {
    pub fn parse(input: &str) -> Result<Self, WelcomeTextError> {
        plain_text(
            input,
            "a description",
            MAX_DESCRIPTION_CHARS,
            MAX_DESCRIPTION_LINES,
        )
        .map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A workspace's rules: may be empty (no rules, and nobody is asked to agree), at most
/// [`MAX_RULES_CHARS`] characters on [`MAX_RULES_LINES`] lines. Two texts that differ only
/// in line endings or in spaces at the ends of lines parse to the same rules, so saving
/// them again isn't a new version.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct Rules(String);

impl Rules {
    pub fn parse(input: &str) -> Result<Self, WelcomeTextError> {
        plain_text(input, "the rules", MAX_RULES_CHARS, MAX_RULES_LINES).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `input` with LF line endings, each line's trailing whitespace dropped, and blank lines
/// trimmed from both ends, if it fits `max_chars` on `max_lines` and no line holds a
/// hidden character ([`has_hidden_characters`]).
pub(crate) fn plain_text(
    input: &str,
    what: &'static str,
    max_chars: usize,
    max_lines: usize,
) -> Result<String, WelcomeTextError> {
    let unified = input.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = unified.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.trim().is_empty());
    let last = lines.iter().rposition(|l| !l.trim().is_empty());
    let lines = match (first, last) {
        (Some(first), Some(last)) => &lines[first..=last],
        _ => return Ok(String::new()),
    };
    if let Some(i) = lines.iter().position(|l| has_hidden_characters(l)) {
        return Err(WelcomeTextError::Hidden { what, line: i + 1 });
    }
    if lines.len() > max_lines {
        return Err(WelcomeTextError::TooManyLines {
            what,
            max: max_lines,
        });
    }
    let text = lines.join("\n");
    if text.chars().count() > max_chars {
        return Err(WelcomeTextError::TooLong {
            what,
            max: max_chars,
        });
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_text_is_bounded_and_has_no_hidden_characters() {
        let rules = Rules::parse("\n  Be kind.  \r\n2. No spam.\t\n\n").unwrap();
        assert_eq!(rules.as_str(), "  Be kind.\n2. No spam.", "indent kept");
        assert!(Rules::parse(" \n \n").unwrap().is_empty());
        assert!(
            Rules::parse(&"é".repeat(MAX_RULES_CHARS)).is_ok(),
            "characters, not bytes"
        );
        assert!(matches!(
            Rules::parse(&"a".repeat(MAX_RULES_CHARS + 1)),
            Err(WelcomeTextError::TooLong { .. })
        ));
        assert!(matches!(
            Rules::parse(&"rule\n".repeat(MAX_RULES_LINES + 1)),
            Err(WelcomeTextError::TooManyLines { .. })
        ));
        for hidden in [
            "Be kind\u{202E}dnik eb",
            "No\u{200B}spam",
            "a\u{2066}b\u{2069}",
            "tab\there",
            "a\u{2028}b",
            "\u{E0041}tagged",
        ] {
            assert_eq!(
                Rules::parse(&format!("First\n{hidden}")),
                Err(WelcomeTextError::Hidden {
                    what: "the rules",
                    line: 2
                }),
                "{hidden:?}"
            );
        }
        assert!(Rules::parse("Family 👨‍👩‍👧 welcome").is_ok(), "emoji joiners");
    }

    #[test]
    fn spaces_at_the_ends_of_lines_are_not_a_change() {
        assert_eq!(
            Rules::parse("Be kind.\nNo spam."),
            Rules::parse("Be kind.  \r\nNo spam.\n")
        );
        assert_ne!(
            Rules::parse("Be kind.\nNo spam."),
            Rules::parse("Be kind.\nNo  spam.")
        );
    }

    #[test]
    fn what_to_do_is_one_short_line_or_nothing() {
        let line = |input: &str| ToDo::parse(input).map(|line| line.as_str().to_owned());
        assert_eq!(line(" Say hello "), Ok("Say hello".into()));
        assert_eq!(line("  "), Ok(String::new()));
        assert!(line(&"a".repeat(MAX_TO_DO_CHARS)).is_ok());
        assert!(matches!(
            line(&"a".repeat(MAX_TO_DO_CHARS + 1)),
            Err(WelcomeTextError::TooLong { .. })
        ));
        for hidden in ["one\ntwo", "a\u{200F}b"] {
            assert!(matches!(line(hidden), Err(WelcomeTextError::Hidden { .. })));
        }
    }

    #[test]
    fn a_description_is_shorter() {
        assert!(Description::parse(&"a".repeat(MAX_DESCRIPTION_CHARS)).is_ok());
        assert!(matches!(
            Description::parse(&"a".repeat(MAX_DESCRIPTION_CHARS + 1)),
            Err(WelcomeTextError::TooLong { .. })
        ));
        assert!(matches!(
            Description::parse(&"a\n".repeat(MAX_DESCRIPTION_LINES + 1)),
            Err(WelcomeTextError::TooManyLines { .. })
        ));
        assert!(matches!(
            Description::parse("x\u{200F}y"),
            Err(WelcomeTextError::Hidden { .. })
        ));
    }
}
