//! The rules for ids, names and one-line text in a manifest.

use std::fmt;

use serde::Serialize;

use crate::Problem;
use crate::bounds::{ID_CHARS, KEY_CHARS};

/// An app's stable manifest id, such as `com.example.poll`: unique on an instance. (The
/// server gives each registered app its own id too.)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ManifestId(String);

impl ManifestId {
    /// 3 to 64 characters: lowercase letters, digits, `-` and `.`, in at least two
    /// dot-separated segments, each starting with a letter and not ending with `-`.
    pub fn parse(input: &str) -> Result<Self, Problem> {
        const RULE: &str = "must be 3 to 64 lowercase letters, digits, `-` and `.`, in at least two \
                            dot-separated parts, each starting with a letter and not ending with `-`";
        let segments_ok = input.split('.').count() >= 2
            && input.split('.').all(|s| {
                s.starts_with(|c: char| c.is_ascii_lowercase())
                    && !s.ends_with('-')
                    && s.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            });
        if (3..=ID_CHARS).contains(&input.len()) && segments_ok {
            Ok(Self(input.to_owned()))
        } else {
            Err(Problem::Invalid(RULE))
        }
    }

    /// The id as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The part after the last dot (`poll` in `com.example.poll`), which names its bots.
    pub fn last_segment(&self) -> &str {
        self.0.rsplit('.').next().unwrap_or(&self.0)
    }
}

impl fmt::Display for ManifestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether `name` could be a command's name or a widget's id: 1 to 32 lowercase letters,
/// digits, `-` and `_`.
pub fn is_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    (1..=KEY_CHARS).contains(&name.len()) && name.chars().all(allowed)
}

/// A command name or widget id ([`is_name`]).
pub(crate) fn check_name(name: &str) -> Result<(), Problem> {
    is_name(name).then_some(()).ok_or(Problem::Invalid(
        "must be 1 to 32 lowercase letters, digits, `-` and `_`",
    ))
}

/// A config key: 1 to 32 lowercase letters, digits and `_`.
pub(crate) fn check_key(key: &str) -> Result<(), Problem> {
    let ok = (1..=KEY_CHARS).contains(&key.len())
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    ok.then_some(()).ok_or(Problem::Invalid(
        "must be 1 to 32 lowercase letters, digits and `_`",
    ))
}

/// Text shown to people: trimmed, one line, no hidden characters (the same rule as
/// people's display names, [`yapp_domain::has_hidden_characters`]: an invisible or line-breaking
/// character would let one app's name pass for another's), at most `max` characters.
/// `None` when it's blank.
pub(crate) fn one_line(input: &str, max: usize) -> Result<Option<String>, Problem> {
    let text = input.trim();
    if yapp_domain::has_hidden_characters(text) {
        return Err(Problem::ControlCharacters);
    }
    if text.chars().count() > max {
        return Err(Problem::TooLong { max });
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_segment_names_the_bot() {
        let id = ManifestId::parse("com.example.poll").expect("valid");
        assert_eq!(id.last_segment(), "poll");
    }

    #[test]
    fn one_line_text_is_trimmed_and_blank_is_none() {
        assert_eq!(one_line("  hi  ", 5), Ok(Some("hi".into())));
        assert_eq!(one_line("   ", 5), Ok(None));
        assert_eq!(one_line("a\u{200F}b", 5), Err(Problem::ControlCharacters));
        assert_eq!(one_line("abcdef", 5), Err(Problem::TooLong { max: 5 }));
    }

    #[test]
    fn names_and_keys_have_their_own_alphabets() {
        assert!(check_name("8-ball_x").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name("Poll").is_err());
        assert!(check_key("max_options").is_ok());
        assert!(check_key("max-options").is_err());
    }
}
