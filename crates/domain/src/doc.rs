//! A workspace's docs (docs/plans/2026-12-27-docs.md): a title and a text in Markdown, kept
//! as written. Others read them, so nothing in them may pass for other text. They stand in a
//! tree: a page may hold others, and so does a folder ([`DocKind`]).

use serde::{Deserialize, Serialize};

use crate::text::{LineError, single_line};
use crate::welcome::{WelcomeTextError, plain_text};

/// Longest title, in Unicode scalar values.
pub const MAX_DOC_TITLE_CHARS: usize = 80;
/// Longest text, in Unicode scalar values.
pub const MAX_DOC_CHARS: usize = 50_000;
/// Most lines a text may have.
pub const MAX_DOC_LINES: usize = 2_000;
/// Most docs somebody sees in a workspace and still makes another. Those who manage it go on.
pub const MAX_DOCS: usize = 200;
/// How many of them one person may have made who doesn't manage the workspace, where everyone
/// may.
pub const MAX_DOCS_EACH: usize = MAX_DOCS / 4;
/// Most docs a workspace has, whoever sees them.
pub const MAX_DOCS_IN_ALL: usize = 1_000;
/// Most people named on a doc for one thing: seeing it, or changing it.
pub const MAX_DOC_PEOPLE: usize = 100;
/// How many days a deleted doc can be restored.
pub const DOC_BIN_DAYS: u32 = 30;
/// Most docs in a workspace's bin: nothing more is deleted then, rather than losing one early.
/// Those who manage the workspace go on to twice as many.
pub const MAX_DOCS_IN_BIN: usize = 1_000;
/// How many of them one person may have deleted who doesn't manage the workspace.
pub const MAX_DOCS_IN_BIN_EACH: usize = MAX_DOCS_IN_BIN / 4;
/// How deep a doc may stand: 1 is at the top.
pub const MAX_DOC_DEPTH: usize = 6;
/// How many versions of a doc are kept, the newest among them: fewer the older they get.
pub const MAX_DOC_VERSIONS: usize = 250;
/// How many of the last day are kept before whoever saves has to make room with their own.
pub const MAX_DOC_VERSIONS_A_DAY: usize = 50;

/// What stands in a workspace's tree of docs. Both may hold others.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocKind {
    /// It has a text.
    #[default]
    Page,
    /// Only a title: it's there to hold others.
    Folder,
    /// A kind a newer server knows: it can be shown and opened, not made.
    #[serde(other)]
    Unknown,
}

impl DocKind {
    pub const ALL: [DocKind; 2] = [DocKind::Page, DocKind::Folder];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            DocKind::Page => "page",
            DocKind::Folder => "folder",
            DocKind::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<DocKind> {
        DocKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// A page, which goes without saying to apps from before there was anything else.
    pub fn is_page(&self) -> bool {
        *self == DocKind::Page
    }
}

/// Who changes a doc, of those who see it. The owner and admins always do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocChangers {
    /// As what it's in says; at the top of the tree, [`DocChangers::Everyone`].
    #[default]
    AsAbove,
    /// Those who may change the workspace's settings.
    Managers,
    /// Everyone who sees it.
    Everyone,
    /// Only the roles and people named.
    Some,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl DocChangers {
    pub const ALL: [DocChangers; 4] = [
        DocChangers::AsAbove,
        DocChangers::Managers,
        DocChangers::Everyone,
        DocChangers::Some,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            DocChangers::AsAbove => "as_above",
            DocChangers::Managers => "managers",
            DocChangers::Everyone => "everyone",
            DocChangers::Some => "some",
            DocChangers::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<DocChangers> {
        DocChangers::ALL.into_iter().find(|c| c.as_str() == s)
    }

    pub fn is_as_above(&self) -> bool {
        *self == DocChangers::AsAbove
    }
}

crate::known::known_unless_unknown!(DocKind, DocChangers);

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
