//! Forum channels (docs/plans/2026-12-17-forum.md): a forum holds posts, each a thread
//! root with a title.

use serde::Serialize;

use crate::text::{LineError, single_line};

/// Longest post title, in Unicode scalar values.
pub const MAX_POST_TITLE_CHARS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PostTitleError {
    #[error("a post needs a title")]
    Empty,
    #[error("a post's title is at most {MAX_POST_TITLE_CHARS} characters")]
    TooLong,
    #[error("a post's title is one line, without hidden characters")]
    Hidden,
}

/// A forum post's title: trimmed, 1 to 100 characters, one line, with no hidden
/// characters ([`crate::has_hidden_characters`]). It shows in lists, notifications and
/// search, so nothing in it may pass for other text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PostTitle(String);

impl PostTitle {
    pub fn parse(input: &str) -> Result<Self, PostTitleError> {
        match single_line(input, MAX_POST_TITLE_CHARS) {
            Ok(title) => Ok(Self(title)),
            Err(LineError::Empty) => Err(PostTitleError::Empty),
            Err(LineError::Control) => Err(PostTitleError::Hidden),
            Err(LineError::TooLong) => Err(PostTitleError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_trimmed_line_of_1_to_100_characters() {
        assert_eq!(
            PostTitle::parse("  Help with ALSA  ").unwrap().as_str(),
            "Help with ALSA"
        );
        assert_eq!(PostTitle::parse("   "), Err(PostTitleError::Empty));
        assert!(
            PostTitle::parse(&"é".repeat(100)).is_ok(),
            "characters, not bytes"
        );
        assert_eq!(
            PostTitle::parse(&"a".repeat(101)),
            Err(PostTitleError::TooLong)
        );
        assert_eq!(PostTitle::parse("two\nlines"), Err(PostTitleError::Hidden));
        assert_eq!(
            PostTitle::parse("paypal\u{202E}moc.evil"),
            Err(PostTitleError::Hidden),
            "a direction override"
        );
        assert_eq!(PostTitle::parse("a\u{200B}b"), Err(PostTitleError::Hidden));
    }
}
