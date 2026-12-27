//! A workspace's docs (docs/plans/2026-12-27-docs.md): a title and a text in Markdown, kept
//! as written. Every member reads them, so nothing in them may pass for other text.

use serde::Serialize;

use crate::text::{LineError, single_line};
use crate::welcome::{WelcomeTextError, plain_text};

/// Longest title, in Unicode scalar values.
pub const MAX_DOC_TITLE_CHARS: usize = 80;
/// Longest text, in Unicode scalar values.
pub const MAX_DOC_CHARS: usize = 50_000;
/// Most lines a text may have.
pub const MAX_DOC_LINES: usize = 2_000;
/// Most docs a workspace has.
pub const MAX_DOCS: usize = 100;
/// How many versions of a doc are kept, the newest among them.
pub const MAX_DOC_VERSIONS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DocTitleError {
    #[error("give the doc a title")]
    Empty,
    #[error("a title is at most {MAX_DOC_TITLE_CHARS} characters")]
    TooLong,
    #[error("a title can't contain hidden characters")]
    Hidden,
}

/// What a doc is called: one line of 1 to [`MAX_DOC_TITLE_CHARS`] characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DocTitle(String);

impl DocTitle {
    pub fn parse(input: &str) -> Result<DocTitle, DocTitleError> {
        match single_line(input, MAX_DOC_TITLE_CHARS) {
            Ok(line) => Ok(DocTitle(line)),
            Err(LineError::Empty) => Err(DocTitleError::Empty),
            Err(LineError::Control) => Err(DocTitleError::Hidden),
            Err(LineError::TooLong) => Err(DocTitleError::TooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A doc's text, in Markdown: may be empty, at most [`MAX_DOC_CHARS`] characters on
/// [`MAX_DOC_LINES`] lines. Spaces at the ends of lines, and blank lines around it, are
/// dropped.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct DocText(String);

impl DocText {
    pub fn parse(input: &str) -> Result<DocText, WelcomeTextError> {
        // A tab is how many people indent a list, and hidden to the rule for names.
        let spaced = input.replace('\t', "    ");
        plain_text(&spaced, "a doc", MAX_DOC_CHARS, MAX_DOC_LINES).map(DocText)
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
    fn a_title_is_one_line_with_something_on_it() {
        assert_eq!(
            DocTitle::parse("  House rules ").unwrap().as_str(),
            "House rules"
        );
        assert_eq!(DocTitle::parse("  "), Err(DocTitleError::Empty));
        assert_eq!(DocTitle::parse("a\nb"), Err(DocTitleError::Hidden));
        assert_eq!(DocTitle::parse("a\u{202e}b"), Err(DocTitleError::Hidden));
        assert!(DocTitle::parse(&"é".repeat(MAX_DOC_TITLE_CHARS)).is_ok());
        let long = "é".repeat(MAX_DOC_TITLE_CHARS + 1);
        assert_eq!(DocTitle::parse(&long), Err(DocTitleError::TooLong));
    }

    #[test]
    fn a_text_keeps_its_markdown_and_its_indents() {
        let text = DocText::parse("\r\n# Bring\r\n\r\n- snacks  \r\n\t- crisps\r\n").unwrap();
        assert_eq!(text.as_str(), "# Bring\n\n- snacks\n    - crisps");
        assert_eq!(DocText::parse(" \n ").unwrap(), DocText::default());
    }

    #[test]
    fn a_text_has_limits_and_hides_nothing() {
        assert!(DocText::parse(&"x".repeat(MAX_DOC_CHARS)).is_ok());
        assert!(DocText::parse(&"x".repeat(MAX_DOC_CHARS + 1)).is_err());
        assert!(DocText::parse(&vec!["x"; MAX_DOC_LINES].join("\n")).is_ok());
        assert!(DocText::parse(&vec!["x"; MAX_DOC_LINES + 1].join("\n")).is_err());
        assert_eq!(
            DocText::parse("fine\nnot\u{202e} fine"),
            Err(WelcomeTextError::Hidden {
                what: "a doc",
                line: 2
            })
        );
    }
}
