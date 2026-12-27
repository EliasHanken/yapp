//! A table written with pipes, as Markdown has them:
//!
//! ```text
//! | Boss | Tries |
//! |:-----|------:|
//! | Zul  | 12    |
//! ```
//!
//! One that isn't whole, or is too large to be read, is no table: it stays the text it is,
//! so nothing that's written is ever left out. `\|` is a pipe in a cell.

/// More than fit on any screen.
const MAX_COLUMNS: usize = 20;
/// Each is drawn whenever the page is.
const MAX_CELLS: usize = 2_000;

/// Which side of its column a cell's text stands at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    /// One for each column.
    pub(crate) columns: Vec<Side>,
    /// Row after row, each as long as `columns`; the first names the columns. What's in one
    /// is still marked up.
    pub(crate) cells: Vec<String>,
}

/// The table that `text` starts with, if it does, and how many bytes of it that is.
pub(crate) fn starting(text: &str) -> Option<(Table, usize)> {
    let mut lines = text.split_inclusive('\n');
    let (names, under) = (lines.next()?, lines.next()?);
    let columns: Vec<Side> = (row(under)?.iter())
        .map(|cell| side(cell))
        .collect::<Option<_>>()?;
    let mut cells = row(names)?;
    if cells.len() != columns.len() || columns.len() > MAX_COLUMNS {
        return None;
    }
    let mut end = names.len() + under.len();
    for line in lines {
        let Some(mut more) = row(line) else { break };
        if more.len() > columns.len() || cells.len() >= MAX_CELLS {
            return None;
        }
        more.resize(columns.len(), String::new());
        cells.append(&mut more);
        end += line.len();
    }
    Some((Table { columns, cells }, end))
}

/// The cells of a line, if it has a pipe between or around them.
fn row(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    let mut cells = vec![String::new()];
    let mut parted = false;
    let mut chars = line.strip_prefix('|').unwrap_or(line).chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.next_if_eq(&'|').is_some() => cells.last_mut()?.push('|'),
            '|' => {
                parted = true;
                // The one at the end closes the row.
                if chars.peek().is_some() {
                    cells.push(String::new());
                }
            }
            c => cells.last_mut()?.push(c),
        }
    }
    let trimmed = cells.iter().map(|c| c.trim().to_owned()).collect();
    (parted || line.starts_with('|')).then_some(trimmed)
}

/// What `:--`, `:-:` or `--:` under a column's name says.
fn side(cell: &str) -> Option<Side> {
    let dashes = cell.strip_prefix(':').unwrap_or(cell);
    let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
    if dashes.is_empty() || dashes.chars().any(|c| c != '-') {
        return None;
    }
    Some(match (cell.starts_with(':'), cell.ends_with(':')) {
        (true, true) => Side::Middle,
        (false, true) => Side::Right,
        _ => Side::Left,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(text: &str) -> Vec<String> {
        starting(text).expect("a table").0.cells
    }

    #[test]
    fn a_table_has_named_columns_that_stand_at_a_side() {
        let text = "| Boss | Tries | Who |\n|:--|--:|:-:|\n| Zul | 12 | Ada |\nafter";
        let (table, end) = starting(text).unwrap();
        assert_eq!(table.columns, [Side::Left, Side::Right, Side::Middle]);
        assert_eq!(table.cells, ["Boss", "Tries", "Who", "Zul", "12", "Ada"]);
        assert_eq!(&text[end..], "after");
    }

    #[test]
    fn the_pipes_around_a_row_may_be_left_out() {
        assert_eq!(cells("a | b\n--- | ---\n1 | 2"), ["a", "b", "1", "2"]);
        assert_eq!(cells("| a |\r\n|---|\r\n| 1 |\r\n"), ["a", "1"]);
    }

    #[test]
    fn a_pipe_with_a_backslash_is_in_the_cell() {
        assert_eq!(cells("| a \\| b | c:\\d |\n|---|---|"), ["a | b", r"c:\d"]);
    }

    #[test]
    fn a_short_row_has_empty_cells() {
        assert_eq!(
            cells("|a|b|\n|-|-|\n|1|\n||2|"),
            ["a", "b", "1", "", "", "2"]
        );
    }

    #[test]
    fn a_table_that_isnt_whole_or_is_too_large_is_none() {
        for text in [
            "a | b",
            "a | b\nc | d",
            "a | b\n---",
            "|a|b|\n|---|",
            "|a|b|\n|---|x|",
            "|a|\n|-|\n|1|and more|",
            "a\n---",
            "",
        ] {
            assert_eq!(starting(text), None, "{text:?}");
        }
        let wide = |n: usize| format!("{}\n{}", "|a".repeat(n) + "|", "|-".repeat(n) + "|");
        assert!(starting(&wide(MAX_COLUMNS)).is_some());
        assert_eq!(starting(&wide(MAX_COLUMNS + 1)), None);
        let long = "|a|\n|-|\n".to_owned() + &"|1|\n".repeat(MAX_CELLS);
        assert_eq!(starting(&long), None);
    }
}
