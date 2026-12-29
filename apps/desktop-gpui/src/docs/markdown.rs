//! A doc's Markdown, read into the blocks the page draws: headings, points, numbered and
//! ticked items, quotes, code, tables, pictures, lines and paragraphs. What's in a line (bold,
//! italic, code, links) is read as in a message (`client_core::format`).
//!
//! Anything else is shown as it's written: HTML, which never runs, and pictures that aren't the
//! doc's own, which would tell their server who reads the page.
//! Unlike most Markdown, a line break is one, as it is in a message.

use yapp_client_core::format::code_blocks;
use yapp_domain::DocPictureId;
use yapp_protocol::docs::picture_at;

use super::table::{self, Table};

/// How far in an item may stand: deeper ones stand there too.
const DEEPEST: usize = 5;

/// What an item starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Mark {
    /// `- `, `* ` or `+ `.
    Point,
    /// `3. ` or `3) `.
    Number(u32),
    /// `- [ ] `, or `- [x] ` when ticked.
    Tick(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// `# ` to `###### `: 1 is the largest.
    Heading(u8),
    Item {
        depth: usize,
        mark: Mark,
    },
    Quote,
    Code,
    /// Its cells are in [`Block::table`], and it has no text.
    Table,
    /// `![what it shows](yapp:<id>)` on a line of its own; the text is what it shows.
    Picture(DocPictureId),
    /// `---`: a line across, without a text.
    Line,
    Paragraph,
    /// A picture from elsewhere, which isn't loaded: its line as it's written.
    AsWritten,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) kind: Kind,
    /// Without what made it this kind; what's in a line is still marked up.
    pub(crate) text: String,
    /// The language named after a code block's fence.
    pub(crate) language: Option<String>,
    pub(crate) table: Option<Table>,
    /// Where its first line starts, in the text it was read from.
    pub(crate) at: usize,
}

impl Block {
    fn new(kind: Kind, text: &str) -> Block {
        Block {
            kind,
            text: text.to_owned(),
            language: None,
            table: None,
            at: 0,
        }
    }

    fn goes_on(&mut self, line: &str) {
        self.text.push('\n');
        self.text.push_str(line);
    }
}

/// The blocks of `markdown`, in order.
pub(crate) fn blocks(markdown: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    // How far in each list the next line may belong to stands.
    let mut indents: Vec<usize> = Vec::new();
    // Whether the last block can take the next line.
    let mut open = false;
    let mut code = code_blocks(markdown).into_iter().peekable();
    // Where the code or the table that was read last ends.
    let mut taken_until = 0;
    // Lines before this were read as a table's, and it was none.
    let mut tried_until = 0;
    let mut start = 0;
    for line in markdown.split('\n') {
        let at = start;
        start += line.len() + 1;
        if at < taken_until {
            continue;
        }
        if let Some(b) = code.next_if(|b| b.range.contains(&at)) {
            taken_until = b.range.end;
            out.push(Block {
                kind: Kind::Code,
                text: markdown[b.body].to_owned(),
                language: b.language.map(|l| markdown[l].to_owned()),
                table: None,
                at,
            });
            (open, indents) = (false, Vec::new());
            continue;
        }
        let words = line.trim();
        if words.is_empty() {
            open = false;
            continue;
        }
        let had = out.len();
        let indent = line.len() - line.trim_start().len();
        if is_line_across(words) {
            out.push(Block::new(Kind::Line, ""));
            (open, indents) = (false, Vec::new());
        } else if let Some((level, text)) = heading(words) {
            out.push(Block::new(Kind::Heading(level), text));
            (open, indents) = (false, Vec::new());
        } else if let Some((id, shows)) = picture(words) {
            out.push(Block::new(Kind::Picture(id), shows));
            (open, indents) = (false, Vec::new());
        } else if looks_like_a_picture(words) {
            out.push(Block::new(Kind::AsWritten, words));
            (open, indents) = (false, Vec::new());
        } else if let Some((mark, text)) = item(words) {
            while indents.last().is_some_and(|i| *i > indent) {
                indents.pop();
            }
            if indents.last() != Some(&indent) {
                indents.push(indent);
            }
            let depth = (indents.len() - 1).min(DEEPEST);
            out.push(Block::new(Kind::Item { depth, mark }, text));
            open = true;
        } else if let Some(text) = words.strip_prefix('>') {
            let text = text.trim_start();
            match out.last_mut() {
                Some(last) if open && last.kind == Kind::Quote => last.goes_on(text),
                _ => out.push(Block::new(Kind::Quote, text)),
            }
            (open, indents) = (true, Vec::new());
        } else if let Some((table, len)) = (at >= tried_until)
            .then(|| {
                let until = code.peek().map_or(markdown.len(), |b| b.range.start);
                table::starting(&markdown[at..until.max(at)])
            })
            .and_then(|read| read.map_err(|tried| tried_until = at + tried).ok())
        {
            taken_until = at + len;
            out.push(Block {
                table: Some(table),
                ..Block::new(Kind::Table, "")
            });
            (open, indents) = (false, Vec::new());
        } else {
            match out.last_mut() {
                Some(last) if open && takes(last.kind, indent) => last.goes_on(words),
                _ => {
                    out.push(Block::new(Kind::Paragraph, words));
                    indents.clear();
                }
            }
            open = true;
        }
        if let Some(new) = out.get_mut(had) {
            new.at = at;
        }
    }
    out
}

/// Whether a line of words that stands `indent` in goes on with the block of `kind` over it.
fn takes(kind: Kind, indent: usize) -> bool {
    match kind {
        Kind::Paragraph => true,
        Kind::Item { .. } => indent > 0,
        Kind::Heading(_)
        | Kind::Quote
        | Kind::Code
        | Kind::Table
        | Kind::Picture(_)
        | Kind::AsWritten
        | Kind::Line => false,
    }
}

/// `---`, `***` or `___`, also with spaces between or more of them.
pub(super) fn is_line_across(words: &str) -> bool {
    ['-', '*', '_'].iter().any(|mark| {
        words.chars().all(|c| c == *mark || c == ' ') && words.matches(*mark).count() >= 3
    })
}

/// One of the doc's own pictures, and what it shows.
pub(super) fn picture(words: &str) -> Option<(DocPictureId, &str)> {
    let (shows, address) = words
        .strip_prefix("![")?
        .strip_suffix(')')?
        .rsplit_once("](")?;
    Some((picture_at(address)?, shows.trim()))
}

/// Whether `line` is one of the doc's own pictures, and nothing else.
pub(crate) fn is_picture(line: &str) -> bool {
    picture(line.trim()).is_some()
}

/// `![what it shows](address)`, whatever the address is.
fn looks_like_a_picture(words: &str) -> bool {
    let inside = words.strip_prefix("![").and_then(|w| w.strip_suffix(')'));
    inside.is_some_and(|w| w.contains("]("))
}

/// A heading's level and words. `#general` is a channel, not one.
pub(super) fn heading(words: &str) -> Option<(u8, &str)> {
    let text = words.trim_start_matches('#');
    let level = u8::try_from(words.len() - text.len()).ok()?;
    let text = text.strip_prefix(' ')?.trim();
    (1..=6).contains(&level).then_some((level, text))
}

pub(super) fn item(words: &str) -> Option<(Mark, &str)> {
    let point = ["- ", "* ", "+ "]
        .iter()
        .find_map(|m| words.strip_prefix(m));
    if let Some(text) = point {
        let text = text.trim_start();
        let ticked = |mark: &str| text.strip_prefix(mark).map(str::trim_start);
        return Some(match (ticked("[ ] "), ticked("[x] ").or(ticked("[X] "))) {
            (Some(text), _) => (Mark::Tick(false), text),
            (None, Some(text)) => (Mark::Tick(true), text),
            (None, None) => (Mark::Point, text),
        });
    }
    let digits = words.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = words.split_at(digits);
    let text = rest.strip_prefix(". ").or(rest.strip_prefix(") "))?;
    // Longer than any list: a phone number, say.
    let number = number.parse().ok().filter(|_| digits <= 4)?;
    Some((Mark::Number(number), text.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(markdown: &str) -> Vec<(Kind, String)> {
        let blocks = blocks(markdown).into_iter();
        blocks.map(|b| (b.kind, b.text)).collect()
    }

    fn point(depth: usize, text: &str) -> (Kind, String) {
        let mark = Mark::Point;
        (Kind::Item { depth, mark }, text.to_owned())
    }

    fn words(text: &str) -> (Kind, String) {
        (Kind::Paragraph, text.to_owned())
    }

    #[test]
    fn headings_need_a_space_so_a_channel_isnt_one() {
        assert_eq!(
            read("# Rules\n### Small\n#general is a channel\n####### seven"),
            [
                (Kind::Heading(1), "Rules".to_owned()),
                (Kind::Heading(3), "Small".to_owned()),
                words("#general is a channel\n####### seven"),
            ]
        );
    }

    #[test]
    fn each_says_where_it_starts() {
        let text = "# a\n\nb\nc\n- d\n```\ne\n```\n|f|\n|-|\n|g|\n---";
        let starts = blocks(text).into_iter().map(|b| b.at);
        let known = ["# a", "b", "- d", "```", "|f|", "---"];
        let known = known.map(|start| text.find(start).unwrap());
        assert_eq!(starts.collect::<Vec<_>>(), known);
    }

    #[test]
    fn a_line_break_stays_and_a_blank_line_parts_paragraphs() {
        assert_eq!(
            read("one\ntwo\n\nthree"),
            [words("one\ntwo"), words("three")]
        );
        assert_eq!(read("\n \n"), []);
    }

    #[test]
    fn items_stand_as_far_in_as_they_are_written() {
        assert_eq!(
            read("- a\n  - b\n      - c\n  more of c?\n- d\n\n- e\nafter"),
            [
                point(0, "a"),
                point(1, "b"),
                point(2, "c\nmore of c?"),
                point(0, "d"),
                point(0, "e"),
                words("after"),
            ]
        );
        let deep: Vec<String> = (0..20).map(|i| format!("{}- x", " ".repeat(i))).collect();
        assert_eq!(read(&deep.join("\n")).last(), Some(&point(DEEPEST, "x")));
    }

    #[test]
    fn items_are_ticked_and_numbered() {
        let kinds: Vec<Kind> = read("- [ ] a\n- [x] b\n1. c\n2) d\n47123456. e")
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        let item = |mark| Kind::Item { depth: 0, mark };
        assert_eq!(
            kinds,
            [
                item(Mark::Tick(false)),
                item(Mark::Tick(true)),
                item(Mark::Number(1)),
                item(Mark::Number(2)),
                Kind::Paragraph,
            ]
        );
    }

    #[test]
    fn whats_in_a_code_block_is_code_whatever_it_looks_like() {
        let read =
            blocks("Do:\n```sh\n# not a heading\n\n- nor an item\n```\n> said\n> twice\n---");
        let kinds: Vec<Kind> = read.iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Paragraph, Kind::Code, Kind::Quote, Kind::Line]
        );
        assert_eq!(read[1].text, "# not a heading\n\n- nor an item");
        assert_eq!(read[1].language.as_deref(), Some("sh"));
        assert_eq!(read[2].text, "said\ntwice");
    }

    #[test]
    fn a_table_goes_from_its_names_to_the_first_line_without_a_pipe() {
        let read = blocks("Tries:\n|Boss|No|\n|--|--|\n|Zul|12|\nSo far.\n\na | b\nc | d");
        let kinds: Vec<Kind> = read.iter().map(|b| b.kind).collect();
        let words = Kind::Paragraph;
        assert_eq!(kinds, [words, Kind::Table, words, words]);
        assert_eq!(read[1].table.as_ref().unwrap().cells.len(), 4);
        assert_eq!(read[2].text, "So far.");
        assert_eq!(read[3].text, "a | b\nc | d", "no line under its names");
    }

    #[test]
    fn lines_that_were_tried_as_a_table_arent_tried_again() {
        // Every line but the last could be the one under a table's names.
        let tables = |text: &str| {
            let read = blocks(text).into_iter();
            read.filter(|b| b.kind == Kind::Table).count()
        };
        let rows = "|-|\n".repeat(20_000);
        let began = std::time::Instant::now();
        assert_eq!(tables(&rows), 0, "too large, and so is no part of it one");
        assert!(began.elapsed().as_secs() < 2, "{:?}", began.elapsed());
        let wrong = "|-|\n".repeat(1_900) + "|a|b|\n";
        assert_eq!(tables(&wrong), 0);
        assert_eq!(
            tables(&(wrong + "|-|-|\n")),
            1,
            "one can begin where it ends"
        );
    }

    #[test]
    fn a_table_ends_where_code_starts() {
        let read = blocks("|a|\n|-|\n```a|b\n1\n```");
        let kinds: Vec<Kind> = read.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [Kind::Table, Kind::Code]);
    }

    #[test]
    fn a_docs_own_picture_is_one_on_a_line_of_its_own() {
        let id = DocPictureId::new();
        let line = format!("![The way in](yapp:{id})");
        assert_eq!(
            read(&format!("Here:\n{line}\nand\nas in {line}")),
            [
                words("Here:"),
                (Kind::Picture(id), "The way in".to_owned()),
                words(&format!("and\nas in {line}")),
            ]
        );
        assert_eq!(
            read(&format!("![](yapp:{id})")),
            [(Kind::Picture(id), String::new())]
        );
    }

    #[test]
    fn html_and_pictures_from_elsewhere_are_words() {
        let odd = "<script>alert(1)</script>\n![a](https://a.example/a.png)";
        let picture = "![a](https://a.example/a.png)".to_owned();
        assert_eq!(
            read(odd),
            [
                words("<script>alert(1)</script>"),
                (Kind::AsWritten, picture)
            ]
        );
    }
}
