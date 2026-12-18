//! A version's notes as the sheet shows them: plain Markdown, read into headings,
//! points and paragraphs. Text only (the plan's "text and icons"): no links, images or
//! HTML, so nothing in the notes can reach out or run.

/// One block of the notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Block {
    /// `# …` or `## …`.
    Heading(String),
    /// `- …` or `* …`, with its following indented lines.
    Point(String),
    /// Lines in a row, joined.
    Paragraph(String),
}

/// The blocks of `markdown`. Blank lines end a paragraph or a point; `**` and `` ` ``
/// marks are taken out, since the sheet shows plain text.
pub(crate) fn blocks(markdown: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    // Whether the last block can take the next line.
    let mut open = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            open = false;
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim();
            out.push(Block::Heading(plain(heading)));
            open = false;
        } else if let Some(point) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
            out.push(Block::Point(plain(point)));
            open = true;
        } else if open && let Some(Block::Point(text) | Block::Paragraph(text)) = out.last_mut() {
            text.push(' ');
            text.push_str(&plain(trimmed));
        } else {
            out.push(Block::Paragraph(plain(trimmed)));
            open = true;
        }
    }
    out
}

fn plain(text: &str) -> String {
    text.replace("**", "").replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_points_and_paragraphs_are_read_as_written() {
        let notes = "# Version 0.0.2\n\nA calmer week.\nMostly fixes.\n\n## New\n\n- **Remind me** on any message:\n  More › Remind me…\n* `Undo Send`\n\nThanks!";
        assert_eq!(
            blocks(notes),
            [
                Block::Heading("Version 0.0.2".into()),
                Block::Paragraph("A calmer week. Mostly fixes.".into()),
                Block::Heading("New".into()),
                Block::Point("Remind me on any message: More › Remind me…".into()),
                Block::Point("Undo Send".into()),
                Block::Paragraph("Thanks!".into()),
            ]
        );
        assert!(blocks("\n\n").is_empty());
    }
}
