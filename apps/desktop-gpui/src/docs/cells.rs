//! Rows and columns of a table in a page's Markdown, put in and taken out where the caret is.
//! As in [`marks`](super::marks), it's text in and a [`Rewrite`] out that touches nothing else.

use std::ops::Range;

use super::markdown;
use super::marks::Rewrite;
use super::table::{MAX_COLUMNS, row};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableDo {
    RowAbove,
    RowBelow,
    ColumnLeft,
    ColumnRight,
    RemoveRow,
    RemoveColumn,
}

/// The line of a table that says how its columns stand, under their names.
const DASHES: usize = 1;

/// A cell of a table in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CellAt {
    /// Where the table starts in the text.
    start: usize,
    /// Among the table's lines. The names of the columns are the first.
    line: usize,
    column: usize,
    columns: usize,
}

/// The cell that the place `at` in `text` is in.
pub(crate) fn at(text: &str, at: usize) -> Option<CellAt> {
    let (line_start, line) = super::marks::line_at(text, at)?;
    if !line.contains('|') {
        return None;
    }
    let blocks = markdown::blocks(text);
    let table = blocks.iter().rev().find(|b| b.at <= at)?;
    let columns = table.table.as_ref()?.columns.len();
    // After it a line without a pipe would have begun something else.
    let ahead = &text[table.at..line_start];
    let there = cells(line);
    let before = |cell: &Range<usize>| cell.start <= at - line_start;
    Some(CellAt {
        start: table.at,
        line: ahead.matches('\n').count(),
        column: there.iter().rposition(before).unwrap_or(0).min(columns - 1),
        columns,
    })
}

/// The cell `cell` of the table that starts at `start`, as they're read: without the dashes,
/// row by row.
pub(crate) fn nth(start: usize, columns: usize, cell: usize) -> CellAt {
    let row = cell / columns.max(1);
    CellAt {
        start,
        line: if row == 0 { 0 } else { row + DASHES },
        column: cell % columns.max(1),
        columns,
    }
}

impl TableDo {
    /// It's done to a column, all the way down.
    pub(crate) fn is_to_column(self) -> bool {
        matches!(
            self,
            TableDo::ColumnLeft | TableDo::ColumnRight | TableDo::RemoveColumn
        )
    }
}

impl CellAt {
    /// Where its table starts in the text it was found in: the names of its columns.
    pub(crate) fn table_start(&self) -> usize {
        self.start
    }

    /// Where its row starts in `text`, the one it was found in.
    pub(crate) fn row_start(&self, text: &str) -> Option<usize> {
        let lines = text.get(self.start..)?.split_inclusive('\n');
        let before: usize = lines.take(self.line).map(str::len).sum();
        Some(self.start + before)
    }

    /// The same cell in `text`, where its row starts at `start` now. Others may have put rows
    /// over it meanwhile, or taken some away.
    pub(crate) fn in_row_at(&self, text: &str, start: usize) -> Option<CellAt> {
        let now = at(text, start)?;
        (self.column < now.columns).then_some(CellAt {
            column: self.column,
            ..now
        })
    }

    /// What can be done there.
    pub(crate) fn offers(&self) -> Vec<TableDo> {
        let in_rows = self.line > DASHES;
        let more = self.columns < MAX_COLUMNS;
        let all = [
            (TableDo::RowAbove, in_rows),
            (TableDo::RowBelow, true),
            (TableDo::ColumnLeft, more),
            (TableDo::ColumnRight, more),
            (TableDo::RemoveRow, in_rows),
            (TableDo::RemoveColumn, self.columns > 1),
        ];
        all.iter()
            .filter(|(_, may)| *may)
            .map(|(does, _)| *does)
            .collect()
    }
}

/// Where the cells of `line` are on it, as [`row`] reads them.
fn cells(line: &str) -> Vec<Range<usize>> {
    let bytes = line.as_bytes();
    let end = line.trim_end().len();
    let mut start = line.len() - line.trim_start().len();
    start += usize::from(bytes.get(start) == Some(&b'|'));
    let (mut cells, mut at) = (Vec::new(), start);
    while at < end {
        match bytes[at] {
            b'\\' if bytes.get(at + 1) == Some(&b'|') => at += 1,
            b'|' => {
                cells.push(start..at);
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    // One at the end closes the row.
    if start < end || cells.is_empty() {
        cells.push(start..end.max(start));
    }
    cells
}

/// Do `what` at `cell` of a table in `text`. `None` where it isn't there any more, or can't be
/// done there.
pub(crate) fn change(
    text: &str,
    cell: &CellAt,
    what: TableDo,
    selected: Range<usize>,
) -> Option<Rewrite> {
    if !cell.offers().contains(&what) {
        return None;
    }
    let mut at = cell.start;
    let mut lines: Vec<(usize, &str)> = Vec::new();
    for line in text.get(cell.start..)?.split('\n') {
        if row(line).is_none() {
            break;
        }
        lines.push((at, line));
        at += line.len() + 1;
    }
    let (start, line) = *lines.get(cell.line)?;
    let parts = match what {
        TableDo::RowAbove | TableDo::RowBelow => {
            let empty = format!("|{}", "  |".repeat(cell.columns));
            let (at, new, caret) = match what {
                TableDo::RowAbove => (start, format!("{empty}\n"), start + 2),
                _ => {
                    // Under the names is under the dashes.
                    let (start, line) = *lines.get(cell.line.max(DASHES))?;
                    let end = start + line.len();
                    (end, format!("\n{empty}"), end + 3)
                }
            };
            return Some(Rewrite {
                parts: vec![(at..at, new)],
                selected: caret..caret,
            });
        }
        TableDo::RemoveRow => {
            let end = start + line.len();
            let gone = match text[end..].starts_with('\n') {
                true => start..end + 1,
                false => start - 1..end,
            };
            vec![(gone, String::new())]
        }
        TableDo::ColumnLeft | TableDo::ColumnRight | TableDo::RemoveColumn => {
            let lines = lines.iter().enumerate();
            let changed = lines.filter_map(|(ix, (start, line))| {
                let (range, new) = in_column(line, cell.column, what, ix == DASHES)?;
                Some((start + range.start..start + range.end, new))
            });
            changed.collect()
        }
    };
    (!parts.is_empty()).then(|| Rewrite::around(parts, selected))
}

/// What `what` does to `line`. `None` for one that ends before that column.
fn in_column(
    line: &str,
    column: usize,
    what: TableDo,
    is_dashes: bool,
) -> Option<(Range<usize>, String)> {
    let all = cells(line);
    let here = all.get(column)?.clone();
    let has_pipe = |at: Option<usize>| at.is_some_and(|at| line.as_bytes().get(at) == Some(&b'|'));
    let (before, after) = (
        has_pipe(here.start.checked_sub(1)),
        has_pipe(Some(here.end)),
    );
    let empty = if is_dashes { " --- " } else { "  " };
    Some(match what {
        TableDo::RemoveColumn => {
            // One of the pipes beside it stays, or the row would begin with an empty cell.
            let end = here.end + usize::from(before && after);
            (here.start..end, String::new())
        }
        TableDo::ColumnLeft if before => (here.start..here.start, format!("{empty}|")),
        TableDo::ColumnLeft => (here.start..here.start, format!("|{empty}|")),
        _ if after => (here.end..here.end, format!("|{empty}")),
        _ => (here.end..here.end, format!("|{empty}|")),
    })
}

#[cfg(test)]
mod tests {
    use super::super::marks::tests::made;
    use super::*;

    const TIDY: &str = "|a|b|\n|--|--|\n|c|d|";

    fn after(text: &str, place: &str, what: TableDo) -> String {
        let place = text.find(place).unwrap();
        let cell = at(text, place).unwrap();
        let done = change(text, &cell, what, place..place).unwrap();
        made(text, &done)
    }

    #[test]
    fn the_place_says_which_cell() {
        let text = format!("# Boss\n\n{TIDY}\n\n x | y");
        let cell = |c| at(&text, text.find(c).unwrap()).map(|c| (c.line, c.column));
        assert_eq!(cell("a"), Some((0, 0)));
        assert_eq!(cell("d"), Some((2, 1)));
        assert_eq!(cell("y"), None, "no table");
        let start = text.find("|a").unwrap();
        assert_eq!(at(&text, text.find('d').unwrap()), Some(nth(start, 2, 3)));
        assert_eq!(at("```\n|a|\n|-|\n```", 5), None, "that's code");
    }

    #[test]
    fn rows_are_put_in_and_taken_out() {
        use TableDo::*;
        assert_eq!(after(TIDY, "c", RowAbove), "|a|b|\n|--|--|\n|  |  |\n|c|d|");
        assert_eq!(after(TIDY, "c", RowBelow), format!("{TIDY}\n|  |  |"));
        assert_eq!(after(TIDY, "a", RowBelow), "|a|b|\n|--|--|\n|  |  |\n|c|d|");
        assert_eq!(after(TIDY, "d", RemoveRow), "|a|b|\n|--|--|");
        let names = at(TIDY, 1).unwrap().offers();
        assert!(!names.contains(&RemoveRow) && !names.contains(&RowAbove));
    }

    #[test]
    fn columns_are_put_in_and_taken_out() {
        use TableDo::*;
        let table = |text: &str| markdown::blocks(text)[0].table.clone().unwrap();
        for text in [TIDY, "a | b\n--|--\nc | d", "|a|b|\n|--|--|\n|c"] {
            let had = table(text);
            for (what, at) in [(ColumnLeft, 0), (ColumnRight, 1)] {
                let now = table(&after(text, "a", what));
                assert_eq!(now.columns.len(), 3, "{what:?} {text}");
                assert_eq!(now.cells[at], "", "{what:?} {text}");
                assert_eq!(now.cells[1 - at], "a", "{what:?} {text}");
                assert_eq!(now.cells[2], "b", "{what:?} {text}");
                assert_eq!(now.cells[5], had.cells[3], "{what:?} {text}");
            }
            let last = table(&after(text, "b", ColumnRight));
            assert_eq!(last.cells[..3], ["a", "b", ""], "{text}");
            let left = table(&after(text, "a", RemoveColumn));
            assert_eq!(left.cells, [had.cells[1].clone(), had.cells[3].clone()]);
            let left = table(&after(text, "b", RemoveColumn));
            assert_eq!(left.cells, ["a", "c"], "{text}");
        }
        assert_eq!(after("|a\\|x|b|\n|-|-|", "b", RemoveColumn), "|a\\|x|\n|-|");
    }

    #[test]
    fn a_table_that_isnt_there_any_more_is_left_alone() {
        let cell = at(TIDY, 15).unwrap();
        assert_eq!(change("words", &cell, TableDo::RemoveRow, 0..0), None);
    }
}
