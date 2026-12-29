//! What a page says, block by block, as it shows: its markup read, nothing drawn yet. It can be
//! made on any thread, also of two versions at once ([`super::changes`]); [`super::reader`]
//! draws it.

use std::ops::Range;

use gpui::SharedString;
use yapp_client_core::format::{Rendered, Segment, Style, page_rendered};

use super::markdown::{self, Kind};
use super::table::Side;
use crate::rich_text::Edit;
use crate::selectable_text::links_in;

/// The page's name over it, where it's read as one of its blocks: larger than any heading in it.
pub(super) const TITLE: Kind = Kind::Heading(0);

/// A block. What's in it can be selected by itself, in a table each cell.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Said {
    pub(super) kind: Kind,
    pub(super) language: Option<String>,
    /// A table's cells, or the one text that anything else has.
    pub(super) texts: Vec<Words>,
    /// A table's, one for each.
    pub(super) columns: Vec<Side>,
    /// Where it is in the Markdown.
    pub(super) source: Range<usize>,
    /// What's another here than in the version it's compared with.
    pub(super) change: Option<Change>,
}

/// How a block differs from the version before.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Change {
    pub(super) all: Option<Edit>,
    /// What can't be seen in its words, in words: "Was a heading".
    pub(super) note: Option<SharedString>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Words {
    pub(super) text: SharedString,
    pub(super) segments: Vec<Segment>,
    /// Those that came or went, in order. The others are in both versions.
    pub(super) edits: Vec<(Range<usize>, Edit)>,
}

impl Words {
    /// The link that the byte `at` is in: all its words, and its address.
    pub(super) fn link_at(&self, at: usize) -> Option<(SharedString, SharedString)> {
        let is_here = |(range, _): &(Range<usize>, _)| range.contains(&at);
        let (range, address) = links_in(&self.segments).into_iter().find(is_here)?;
        Some((self.text[range].to_owned().into(), address))
    }

    /// The text without what went from it. What went as a whole is all there is to say of it.
    pub(super) fn as_they_are(&self) -> String {
        let is_whole = |(range, _): &(Range<usize>, Edit)| *range == (0..self.text.len());
        if self.edits.iter().any(is_whole) {
            return self.text.to_string();
        }
        let mut text = String::with_capacity(self.text.len());
        let mut at = 0;
        for (range, _) in self.edits.iter().filter(|(_, e)| *e == Edit::Removed) {
            text.push_str(&self.text[at..range.start]);
            // With the end of its line, in code.
            let is_line = self.text[range.end..].starts_with('\n');
            at = range.end + usize::from(is_line);
        }
        text.push_str(&self.text[at..]);
        text
    }

    /// All of them came, or went.
    pub(super) fn all(self, edit: Edit) -> Words {
        let edits = match self.text.is_empty() {
            true => Vec::new(),
            false => vec![(0..self.text.len(), edit)],
        };
        Words { edits, ..self }
    }

    /// The words for a screen reader, which can't tell from the colours what came and went.
    pub(super) fn spoken(&self) -> SharedString {
        let whole = |(range, _): &(Range<usize>, Edit)| *range == (0..self.text.len());
        if let [one] = &self.edits[..]
            && whole(one)
        {
            return format!("{}: {}", named(one.1), self.text).into();
        }
        if self.edits.is_empty() {
            return self.text.clone();
        }
        let mut says = String::with_capacity(self.text.len() * 2);
        let mut at = 0;
        for (range, edit) in &self.edits {
            says.push_str(&self.text[at..range.start]);
            let words = self.text[range.clone()].trim();
            says.push_str(&format!(" ({}: {words}) ", named(*edit).to_lowercase()));
            at = range.end;
        }
        says.push_str(&self.text[at..]);
        says.split(' ')
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .into()
    }
}

/// What a screen reader says before words that came or went.
fn named(edit: Edit) -> &'static str {
    match edit {
        Edit::Added => "Added",
        Edit::Removed => "Removed",
    }
}

impl From<Rendered> for Words {
    fn from(rendered: Rendered) -> Words {
        Words {
            text: rendered.text.into(),
            segments: rendered.segments,
            edits: Vec::new(),
        }
    }
}

impl Said {
    pub(super) fn says_the_same(&self, other: &Said) -> bool {
        self.kind == other.kind
            && self.language == other.language
            && self.columns == other.columns
            && self.texts == other.texts
            && self.change == other.change
    }
}

/// `title`, over a page.
pub(super) fn title(title: &str) -> Said {
    Said {
        kind: TITLE,
        language: None,
        texts: vec![as_written(title.to_owned(), Style::default()).into()],
        columns: Vec::new(),
        source: 0..0,
        change: None,
    }
}

/// The blocks of `markdown`.
pub(super) fn read(markdown: &str) -> Vec<Said> {
    let read = markdown::blocks(markdown);
    let starts: Vec<usize> = read.iter().map(|b| b.at).collect();
    let blocks = read.into_iter().enumerate().map(|(ix, b)| {
        let end = starts.get(ix + 1).copied().unwrap_or(markdown.len());
        let source = b.at..b.at + markdown[b.at..end].trim_end().len();
        let (texts, columns) = match (b.kind, b.table) {
            (_, Some(table)) => {
                let cells = table.cells.iter().map(|cell| page_rendered(cell).into());
                (cells.collect(), table.columns)
            }
            (Kind::Code, None) => (vec![as_code(b.text).into()], Vec::new()),
            (Kind::AsWritten, None) => (
                vec![as_written(b.text, Style::default()).into()],
                Vec::new(),
            ),
            (_, None) => (vec![page_rendered(&b.text).into()], Vec::new()),
        };
        Said {
            kind: b.kind,
            language: b.language,
            texts,
            columns,
            source,
            change: None,
        }
    });
    blocks.collect()
}

/// How code in a block looks.
pub(super) fn code_style() -> Style {
    Style {
        code: true,
        block: true,
        ..Style::default()
    }
}

/// `code`, all of it as it's written.
fn as_code(code: String) -> Rendered {
    as_written(code, code_style())
}

/// `text` without looking for markup in it, all in one style.
fn as_written(text: String, style: Style) -> Rendered {
    let segments = match text.len() {
        0 => vec![],
        end => vec![Segment {
            range: 0..end,
            style,
        }],
    };
    Rendered {
        text,
        segments,
        blocks: Vec::new(),
    }
}
