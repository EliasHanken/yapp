//! Fenced code blocks in message text (#252): ```` ``` ```` (or more backticks) on a line
//! of its own, the code, and as many backticks again. Read the same way by the client,
//! which draws them, and by everything that finds mentions, which skips them: an
//! `@name` in code is code, not a mention.

use std::ops::Range;

/// A fenced code block: ```` ``` ```` (or more backticks) at the start of a line, up to
/// three spaces before it and a language after it if you like; the code; and as many
/// backticks again on a line of their own, or the text's end if it never closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlock {
    /// All of it: the opening fence's line to the closing fence's (or the text's end).
    pub range: Range<usize>,
    /// The code: the lines between the fences, without the line breaks next to them.
    pub body: Range<usize>,
    /// The language named after the opening fence (`rust`), if it's a plain word.
    pub language: Option<Range<usize>>,
    /// Whether a closing fence ends it.
    pub closed: bool,
}

/// The code blocks in `text`, in order.
pub fn code_blocks(text: &str) -> Vec<CodeBlock> {
    struct Open {
        start: usize,
        fence: usize,
        language: Option<Range<usize>>,
        body: usize,
    }
    let mut blocks = Vec::new();
    let mut open: Option<Open> = None;
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        let content = line.strip_suffix('\r').unwrap_or(line);
        match &open {
            None => {
                if let Some((fence, info)) = opening_fence(content) {
                    open = Some(Open {
                        start,
                        fence,
                        language: language(&content[info.clone()])
                            .map(|r| start + info.start + r.start..start + info.start + r.end),
                        body: (end + 1).min(text.len()),
                    });
                }
            }
            Some(o) if closes(content, o.fence) => {
                // Up to the line break before this line, and its `\r`.
                let mut body_end = start.saturating_sub(1).max(o.body);
                if body_end > o.body && text.as_bytes()[body_end - 1] == b'\r' {
                    body_end -= 1;
                }
                blocks.push(CodeBlock {
                    range: o.start..end,
                    body: o.body..body_end,
                    language: o.language.clone(),
                    closed: true,
                });
                open = None;
            }
            Some(_) => {}
        }
        start = end + 1;
    }
    if let Some(o) = open {
        blocks.push(CodeBlock {
            range: o.start..text.len(),
            body: o.body..text.len(),
            language: o.language,
            closed: false,
        });
    }
    blocks
}

/// How far a fence may be indented.
const FENCE_INDENT: usize = 3;
/// The longest language name a fence may give.
const LANGUAGE_MAX: usize = 32;

/// `line` (its `\r` off) without its indent, if it's indented little enough for a fence.
fn unindented(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    (indent <= FENCE_INDENT).then_some((indent, rest))
}

/// If `line` opens a block: its fence's length, and where what follows the fence is.
fn opening_fence(line: &str) -> Option<(usize, Range<usize>)> {
    let (indent, rest) = unindented(line)?;
    let fence = rest.len() - rest.trim_start_matches('`').len();
    // What follows names a language; with a backtick in it, it's inline code instead.
    let after = &rest[fence..];
    (fence >= 3 && !after.contains('`')).then(|| (fence, indent + fence..line.len()))
}

/// Whether `line` closes a block opened with `fence` backticks.
fn closes(line: &str, fence: usize) -> bool {
    let Some((_, rest)) = unindented(line) else {
        return false;
    };
    let ticks = rest.len() - rest.trim_start_matches('`').len();
    ticks >= fence && rest[ticks..].trim().is_empty()
}

/// The language a fence's `info` names: its first word, if that's a plain one.
fn language(info: &str) -> Option<Range<usize>> {
    let lead = info.len() - info.trim_start().len();
    let word = info.split_whitespace().next()?;
    let plain = word.len() <= LANGUAGE_MAX
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-#._".contains(c));
    plain.then(|| lead..lead + word.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_texts(text: &str) -> Vec<(&str, Option<&str>, bool)> {
        code_blocks(text)
            .into_iter()
            .map(|b| {
                let lang = b.language.map(|r| &text[r]);
                (&text[b.body], lang, b.closed)
            })
            .collect()
    }

    #[test]
    fn a_fenced_block_spans_lines_and_keeps_them_as_written() {
        let text = "before\n```\nlet x = 1;\n\n    let y = 2;\n```\nafter";
        assert_eq!(
            block_texts(text),
            [("let x = 1;\n\n    let y = 2;", None, true)]
        );
        let b = &code_blocks(text)[0];
        assert_eq!(
            &text[b.range.clone()],
            "```\nlet x = 1;\n\n    let y = 2;\n```"
        );
    }

    #[test]
    fn a_fence_never_closed_runs_to_the_end() {
        assert_eq!(
            block_texts("text\n```\nstill code\n**x**"),
            [("still code\n**x**", None, false)]
        );
        assert_eq!(block_texts("```"), [("", None, false)], "just the fence");
    }

    #[test]
    fn a_language_after_the_fence_is_its_label() {
        assert_eq!(
            block_texts("```rust\nfn main() {}\n```"),
            [("fn main() {}", Some("rust"), true)]
        );
        assert_eq!(block_texts("``` c++ \nx\n```")[0].1, Some("c++"));
        assert_eq!(
            block_texts("```<script>\nx\n```")[0].1,
            None,
            "only a plain word names a language"
        );
        assert_eq!(block_texts("```a b\nx\n```")[0].1, Some("a"));
    }

    #[test]
    fn backticks_that_dont_start_a_line_make_no_block() {
        for text in [
            "use `` ``` `` to start one\nnext",
            "say ```hi``` there\nok",
            "```inline```\nand more",
            "    ```\nfour spaces is too many",
        ] {
            assert_eq!(block_texts(text), [], "{text:?}");
        }
        // Up to three spaces before a fence are fine, and a longer fence needs as long
        // a close.
        assert_eq!(block_texts("   ```\nx\n```")[0].0, "x");
        assert_eq!(block_texts("````\n```\n````")[0].0, "```");
    }

    #[test]
    fn windows_line_breaks_are_read_the_same() {
        assert_eq!(
            block_texts("```\r\na\r\nb\r\n```\r\nafter"),
            [("a\r\nb", None, true)]
        );
    }
}
