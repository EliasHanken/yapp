//! Which cells of the grid viewers don't see: what looks like a key ([`crate::secrets`]) and
//! what the person hid.
//!
//! A hidden cell carries a mark, which moves with it when the screen scrolls, a line is
//! edited or the window changes, and goes only when something else is written there. So what
//! is left of a key stays hidden when its beginning is gone. For that a key has to be found
//! before anything can happen to it: the line with the cursor is looked through each time
//! before the cursor leaves it, and before each update.

use std::ops::Range;

use alacritty_terminal::Term;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};

use crate::secrets::{self, Header};

type Grid = Term<VoidListener>;

/// The one flag the grid has no use for.
const MARK: Flags = Flags::from_bits_retain(1 << 15);

/// How far back a wrapped line is read, in characters, and how far on. Further back, a key
/// is known by the marks on its beginning.
const BACK: usize = 400;
const ON: usize = 4_000;

/// Rows that the lines of a private key's header take at most, even in a narrow window.
const FEW: i32 = 40;

/// How much of rows that are gone is kept: longer than any beginning of a key, and most names.
const ABOVE: usize = 64;

/// What stands in a cell the person hid; its text is gone from the grid too.
const WIPED: char = '\u{2022}';

/// Whether viewers don't see a cell.
pub fn is_hidden(cell: &Cell) -> bool {
    cell.flags.contains(MARK)
}

/// Looks for keys where something was printed.
#[derive(Default)]
pub struct Watch {
    /// Something was printed on the line with the cursor since it was looked through.
    pub printed: bool,
    /// A private key was seen, so its lines may follow anywhere.
    private_key: bool,
    /// The end of the rows before, while the cursor is on a line that was wrapped and they may
    /// be gone: in a narrow window, in a part of one that scrolls, or below that part.
    above: Vec<char>,
    /// The line that is looked through; kept for its memory, like the rest.
    text: Vec<char>,
    /// Some of `text` is hidden already.
    has_hidden: bool,
    full: Vec<usize>,
    found: Vec<Range<usize>>,
}

impl Watch {
    /// The next character goes to the next row. Returns whether the last one is hidden.
    pub fn wrap(&mut self, term: &mut Grid) -> bool {
        self.look(term);
        let row = &term.grid()[term.grid().cursor.point.line][..];
        self.above.extend(row.iter().map(character));
        self.above.drain(..self.above.len().saturating_sub(ABOVE));
        row.last().is_some_and(is_hidden)
    }

    /// It went there, after a character that was `hidden`.
    pub fn wrapped(&mut self, term: &mut Grid, hidden: bool) {
        let line = term.grid().cursor.point.line;
        if term.columns() >= ABOVE && line > term.topmost_line() {
            let row = &term.grid()[Line(line.0 - 1)][..];
            let end = row[row.len() - self.above.len()..].iter().map(character);
            if end.eq(self.above.iter().copied()) {
                self.above.clear();
            }
        }
        let first = &mut term.grid_mut()[line][Column(0)];
        if hidden && secrets::is_token(first.c) {
            first.flags.insert(MARK);
        }
    }

    /// The cursor may go elsewhere now, or the line may change: looks a last time.
    pub fn leave(&mut self, term: &mut Grid) {
        self.look(term);
        self.above.clear();
    }

    /// Marks what looks like a key on the line with the cursor, if that changed.
    pub fn look(&mut self, term: &mut Grid) {
        if !std::mem::take(&mut self.printed) {
            return;
        }
        let cursor = term.grid().cursor.point.line.0;
        let cols = term.columns();
        let mut top = cursor;
        while (cursor - top) as usize * cols < BACK && goes_on(term, top - 1) {
            top -= 1;
        }
        let mut last = cursor;
        while (last - cursor) as usize * cols < ON && goes_on(term, last) {
            last += 1;
        }
        if !self.above.is_empty() {
            self.find_after_gone(term, cursor);
        }
        let header = self.find(term, top, last);
        if self.has_hidden {
            self.find_added(term, top);
        }
        if self.private_key {
            secrets::long_words(&self.text, &mut self.found);
        }
        for range in &self.found {
            mark(term, top, range.clone());
        }
        self.private_key |= header.is_some();
        match header {
            Some(Header::Begin(column)) => {
                // Drawn again above lines that are there already.
                let mut below = last + 1;
                while let Some(end) = self.key_line(term, below, column) {
                    below = end + 1;
                }
            }
            Some(Header::End(column)) => self.look_above(term, top, column),
            None if self.private_key => {
                if let Some(column) = self.column_above(term, top) {
                    self.key_line(term, top, column);
                }
            }
            None => {}
        }
    }

    /// Reads rows `top` to `last`, which are one line, and finds the keys in it.
    fn find(&mut self, term: &Grid, top: i32, last: i32) -> Option<Header> {
        self.read(term, top..=last);
        // There is more above than is read.
        let cut = goes_on(term, top - 1);
        let line = secrets::Line {
            text: &self.text,
            begins: !cut,
            goes_on: cut && is_hidden(&term.grid()[Line(top - 1)][Column(term.columns() - 1)]),
            full: &self.full,
        };
        self.found.clear();
        secrets::find(&line, &mut self.found)
    }

    /// Marks what is a key in row `line` together with the rows before it.
    fn find_after_gone(&mut self, term: &mut Grid, line: i32) {
        self.read(term, line..=line);
        let above = self.above.len();
        self.text.splice(0..0, self.above.iter().copied());
        let text = secrets::Line {
            text: &self.text,
            begins: false,
            goes_on: false,
            full: &[],
        };
        self.found.clear();
        let _ = secrets::find(&text, &mut self.found);
        for range in &self.found {
            let here = range.start.saturating_sub(above)..range.end.saturating_sub(above);
            mark(term, line, here);
        }
    }

    /// Finds what was added to a key whose beginning is gone.
    fn find_added(&mut self, term: &Grid, top: i32) {
        let hidden = |i: usize| is_hidden(cell(term, top, i));
        let mut adds = false;
        for i in 1..self.text.len() {
            let before = self.text[i - 1];
            adds = (adds || hidden(i - 1))
                && !hidden(i)
                && secrets::is_token(self.text[i])
                && secrets::is_token(before);
            if adds {
                self.found.push(i..i + 1);
            }
        }
    }

    /// The text of these rows, a character for each cell, without the blanks at the end.
    fn read(&mut self, term: &Grid, rows: std::ops::RangeInclusive<i32>) {
        let cols = term.columns();
        self.text.clear();
        self.full.clear();
        self.has_hidden = false;
        let last = *rows.end();
        for line in rows {
            let row = &term.grid()[Line(line)][..];
            let wraps = row[cols - 1].flags.contains(Flags::WRAPLINE);
            let end = if line == last {
                let shows = |c: &Cell| !matches!(c.c, ' ' | '\t');
                row.iter().rposition(shows).map_or(0, |i| i + 1)
            } else {
                cols
            };
            self.text.extend(row[..end].iter().map(character));
            self.has_hidden |= row[..end].iter().any(is_hidden);
            if line != last && !wraps {
                self.full.push(self.text.len());
            }
        }
    }

    /// Reads the line that begins in row `top`, and returns its last row.
    fn read_line(&mut self, term: &Grid, top: i32) -> i32 {
        let mut last = top;
        while (last - top) as usize * term.columns() < ON && goes_on(term, last) {
            last += 1;
        }
        self.read(term, top..=last);
        last
    }

    /// Hides what the line at row `top` has of a private key, and returns its last row.
    fn key_line(&mut self, term: &mut Grid, top: i32, column: usize) -> Option<i32> {
        if top >= term.screen_lines() as i32 {
            return None;
        }
        let last = self.read_line(term, top);
        let range = secrets::key_line(&self.text, column)?;
        mark(term, top, range.clone());
        // On each row, as the first may scroll away before the next line comes.
        let cols = term.columns();
        for row in range.start / cols..=(range.end - 1) / cols {
            let first = range.start.max(row * cols);
            let tag = Hyperlink::new(Some("key"), column.to_string());
            cell_mut(term, top, first).set_hyperlink(Some(tag));
        }
        Some(last)
    }

    /// Only the end of a private key shows: hides the lines before it that belong to it.
    fn look_above(&mut self, term: &mut Grid, end: i32, column: usize) {
        let mut top = end;
        let mut nearest = true;
        while top > term.topmost_line().0 {
            top -= 1;
            while goes_on(term, top - 1) {
                top -= 1;
            }
            if tag(term, top).is_some() {
                return;
            }
            self.read_line(term, top);
            self.found.clear();
            secrets::long_words(&self.text, &mut self.found);
            // The last line of a key can be a short one.
            if self.found.is_empty() && !nearest {
                return;
            }
            if self.key_line(term, top, column).is_none() {
                return;
            }
            nearest = false;
        }
    }

    /// Where a private key's lines begin, if the line at row `top` may be one of them.
    fn column_above(&mut self, term: &Grid, top: i32) -> Option<usize> {
        if let Some(column) = tag(term, top) {
            return Some(column);
        }
        let mut line = top;
        // Two lines and a blank one can stand between the header and the key.
        for _ in 0..4 {
            line -= 1;
            if line < term.topmost_line().0 {
                return None;
            }
            while tag(term, line).is_none() && top - line < FEW && goes_on(term, line - 1) {
                line -= 1;
            }
            if let Some(column) = tag(term, line) {
                return Some(column);
            }
            self.read_line(term, line);
            self.found.clear();
            let text = secrets::Line {
                text: &self.text,
                begins: true,
                goes_on: false,
                full: &self.full,
            };
            match secrets::find(&text, &mut self.found) {
                Some(Header::Begin(column)) => return Some(column),
                None if secrets::is_between(&self.text) => {}
                _ => return None,
            }
        }
        None
    }
}

/// The cells that only make room for a wide character.
const HALVES: Flags = Flags::WIDE_CHAR_SPACER.union(Flags::LEADING_WIDE_CHAR_SPACER);

/// Hides the last `lines` rows for good: their text is gone from the grid.
pub fn wipe(term: &mut Grid, lines: usize) {
    let cursor = term.grid().cursor.point;
    let row = |line: i32| &term.grid()[Line(line)][..];
    let used = |line: i32| {
        let shows = row(line).iter().rposition(|c| !matches!(c.c, ' ' | '\t'));
        let to_cursor = if line == cursor.line.0 {
            cursor.column.0
        } else {
            0
        };
        shows.map_or(0, |i| i + 1).max(to_cursor)
    };
    let mut last = term.screen_lines() as i32 - 1;
    while last > cursor.line.0 && used(last) == 0 {
        last -= 1;
    }
    let first = (last + 1 - lines.min(term.screen_lines()) as i32).max(0);
    let rows: Vec<(i32, usize)> = (first..=last).map(|line| (line, used(line))).collect();
    for (line, used) in rows {
        // A blank one too: what was blank is nobody's business either.
        let used = used.max(1);
        for (i, cell) in term.grid_mut()[Line(line)][..].iter_mut().enumerate() {
            *cell = Cell::default();
            if i < used {
                cell.c = WIPED;
                cell.flags.insert(MARK);
            }
        }
    }
}

/// Whether the line in row `line` goes on in the next. Programs that draw the whole screen
/// wrap by themselves: there a key goes on if a full row and the next look like one.
fn goes_on(term: &Grid, line: i32) -> bool {
    if line < term.topmost_line().0 || line + 1 >= term.screen_lines() as i32 {
        return false;
    }
    let last = &term.grid()[Line(line)][Column(term.columns() - 1)];
    if last.flags.contains(Flags::WRAPLINE) {
        return true;
    }
    let next = &term.grid()[Line(line + 1)][..];
    secrets::is_token(last.c)
        && secrets::is_token(next[0].c)
        && !next.iter().take(5).all(|c| c.c == '-')
        && tag(term, line).is_none()
}

fn character(cell: &Cell) -> char {
    match cell.c {
        '\t' => ' ',
        // Half of a wide character isn't a gap.
        _ if cell.flags.intersects(HALVES) => '\u{200b}',
        c => c,
    }
}

fn at(term: &Grid, top: i32, i: usize) -> (Line, Column) {
    let cols = term.columns();
    (Line(top + (i / cols) as i32), Column(i % cols))
}

fn cell(term: &Grid, top: i32, i: usize) -> &Cell {
    let (line, col) = at(term, top, i);
    &term.grid()[line][col]
}

fn cell_mut(term: &mut Grid, top: i32, i: usize) -> &mut Cell {
    let (line, col) = at(term, top, i);
    &mut term.grid_mut()[line][col]
}

fn mark(term: &mut Grid, top: i32, range: Range<usize>) {
    for i in range {
        cell_mut(term, top, i).flags.insert(MARK);
    }
}

/// The column where a private key's lines begin, if row `line` is one. It is kept in the
/// first hidden cell, as a link: programs' own links never reach the grid.
fn tag(term: &Grid, line: i32) -> Option<usize> {
    let row = &term.grid()[Line(line)][..];
    let first = row.iter().find(|cell| is_hidden(cell))?;
    first.hyperlink()?.uri().parse().ok()
}
