//! Where text goes on in the next row beside line numbers or in a part of the window, as
//! editors and `tmux` draw them.

use std::ops::Range;

use alacritty_terminal::term::cell::{Cell, Flags};

use crate::hide::is_hidden;
use crate::secrets::{is_border, is_token};

/// Where in a row something is written up to a border or the window's edge.
pub fn ends(row: &[Cell]) -> impl Iterator<Item = usize> + '_ {
    let written = |end: &usize| !matches!(row[end - 1].c, ' ' | '\t');
    let at_edge = |end: &usize| row.get(*end).is_none_or(is_edge);
    (1..=row.len()).filter(at_edge).filter(written)
}

/// The columns in row `below` of the word that goes on from row `above`, where it reaches
/// the end of its part of the window at column `end`; and the column where that part begins.
pub fn continuation(above: &[Cell], below: &[Cell], end: usize) -> Option<(usize, Range<usize>)> {
    if end < above.len() && !(is_edge(&above[end]) && is_edge(&below[end])) {
        return None;
    }
    let beside = |i: &usize| is_edge(&above[*i]) && is_edge(&below[*i]);
    let left = (0..end).rev().find(beside).map_or(0, |i| i + 1);
    let (above, below) = (&above[left..end], &below[left..end]);
    let number = number(above);
    let begins = first(above, number.unwrap_or(0))?;
    // Digits can be the rest of the word too: further right, or at the left edge if nothing
    // follows them or the number above them ends in another column.
    let elsewhere =
        |ends: usize| first(above, 0) != Some(0) && number.is_some_and(|number| number != ends);
    let is_rest = |ends: usize| {
        ends > begins
            || first(below, 0) == Some(0) && (first(below, ends).is_none() || elsewhere(ends))
    };
    let next = self::number(below).filter(|ends| !is_rest(*ends));
    let from = first(below, next.unwrap_or(0))?;
    let same = match (number, next) {
        // Another number is another line.
        (Some(a), Some(b)) => {
            a == b
                && above[..a]
                    .iter()
                    .map(|c| c.c)
                    .eq(below[..b].iter().map(|c| c.c))
        }
        // Editors go on under the text, and `tmux` at the edge.
        (Some(a), None) => from > a || from == 0,
        (None, Some(_)) => false,
        // The terminal wrapped the row itself: blanks at the beginning were printed.
        (None, None) => from == begins || !above[end - left - 1].flags.contains(Flags::WRAPLINE),
    };
    if !same || from > begins || !is_token(below[from].c) {
        return None;
    }
    let row = &below[from..];
    if row.iter().take(5).all(|c| c.c == '-') {
        return None;
    }
    let ends = |c: &Cell| matches!(c.c, ' ' | '\t' | '"' | '\'' | '`') || is_border(c.c);
    let length = row.iter().position(ends).unwrap_or(row.len());
    // What `vim` draws below the last line.
    if length == 1 && row[0].c == '~' {
        return None;
    }
    Some((left, left + from..left + from + length))
}

/// Whether two rows have a border between parts of the window in the same column.
pub fn are_beside(above: &[Cell], below: &[Cell]) -> bool {
    above
        .iter()
        .zip(below)
        .any(|(a, b)| is_edge(a) && is_edge(b))
}

/// `vim` draws borders with `|`.
pub fn is_edge(cell: &Cell) -> bool {
    (cell.c == '|' || is_border(cell.c)) && !is_hidden(cell)
}

/// Where something is written from column `from` on.
fn first(row: &[Cell], from: usize) -> Option<usize> {
    let written = |c: &Cell| !matches!(c.c, ' ' | '\t');
    Some(from + row[from..].iter().position(written)?)
}

/// Where the number of a line ends, if the row begins with one.
fn number(row: &[Cell]) -> Option<usize> {
    let from = first(row, 0)?;
    let digits = row[from..]
        .iter()
        .take_while(|c| c.c.is_ascii_digit())
        .count();
    let ends = from + digits;
    (digits > 0 && row.get(ends)?.c == ' ').then_some(ends)
}
