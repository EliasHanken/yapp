//! What a comment on a doc says (docs/plans/2026-12-27-docs.md, slice 15).

use serde::Serialize;

use crate::WelcomeTextError;
use crate::welcome::plain_text;

/// Most characters of one comment.
pub const MAX_DOC_COMMENT_CHARS: usize = 2_000;
/// Most lines of one comment.
pub const MAX_DOC_COMMENT_LINES: usize = 50;
/// Most comments on one page, answers and closed ones too.
pub const MAX_DOC_COMMENTS: usize = 500;
/// Most characters of all of them together, with the words they're about: they're read at once.
pub const MAX_DOC_COMMENTS_CHARS: usize = 200_000;

/// A comment's text: something, at most [`MAX_DOC_COMMENT_CHARS`] characters on
/// [`MAX_DOC_COMMENT_LINES`] lines, tidied up as a [`crate::DocText`] is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DocCommentText(String);

/// Why a comment isn't one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DocCommentError {
    #[error("a comment needs some text")]
    Empty,
    #[error("{0}")]
    Text(#[from] WelcomeTextError),
}

impl DocCommentText {
    pub fn parse(input: &str) -> Result<DocCommentText, DocCommentError> {
        let spaced = input.replace('\t', "    ");
        let (chars, lines) = (MAX_DOC_COMMENT_CHARS, MAX_DOC_COMMENT_LINES);
        let text = plain_text(&spaced, "a comment", chars, lines)?;
        match text.is_empty() {
            true => Err(DocCommentError::Empty),
            false => Ok(DocCommentText(text)),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_says_something_and_hides_nothing() {
        assert_eq!(
            DocCommentText::parse(" \n").unwrap_err(),
            DocCommentError::Empty
        );
        assert_eq!(
            DocCommentText::parse("Really?\r\n").unwrap().as_str(),
            "Really?"
        );
        assert!(DocCommentText::parse(&"x".repeat(MAX_DOC_COMMENT_CHARS + 1)).is_err());
        assert!(DocCommentText::parse("a\u{202e}b").is_err());
    }
}
