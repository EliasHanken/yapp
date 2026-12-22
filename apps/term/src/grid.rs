//! A second copy of the terminal's screen, and what changed between two looks at it.
//!
//! Output is hostile until shown otherwise: a program can print anything. Of what it says,
//! only what [`Screen`] passes on reaches the grid; sequences that carry text are gone
//! before that ([`Strings`]). What a program can make this keep has a ceiling. What looks
//! like a key is hidden before a row is made of it ([`hide`]).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, Color as Ansi, Handler, LineClearMode, Mode, NamedColor,
    NamedPrivateMode, PrivateMode, Processor, StandardCharset, TabulationClearMode, Timeout,
};
use unicode_width::UnicodeWidthChar as _;
use yapp_terminal::wire::{self, Attrs, Color, Look, MARKS, Row, Run, SCROLL, Update};

use crate::hide::{self, Watch};
use crate::strings::Strings;

/// Lines the grid keeps above the screen. They are [taken](Gone::take) before it is full.
const HISTORY: usize = 1_536;
/// Taken at the latest when there are more than this many. In a flood only the last
/// [`SCROLL`] of them are worth drawing, so more at a time cost less.
const TAKE: usize = HISTORY / 3 * 2;
/// Output is read in pieces of this size: as many newlines still fit above the screen.
const PIECE: usize = HISTORY - TAKE;
/// How long a screen may be left half drawn, as in other terminals.
pub const HOLD: Duration = Duration::from_millis(150);
/// What viewers see for something hidden, however long that is.
const HIDDEN: &str = "\u{2022}\u{2022}\u{2022}\u{2022} hidden";

/// Columns and rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    /// The nearest size that can be shared. A terminal that doesn't know its own gets the
    /// usual 80 by 24.
    pub fn nearest(cols: u16, rows: u16) -> Size {
        let or = |n, usual| if n == 0 { usual } else { n };
        Size {
            cols: or(cols, 80).clamp(2, wire::COLS),
            rows: or(rows, 24).clamp(1, wire::ROWS),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows.into()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.cols.into()
    }
}

/// The screen as viewers last heard of it.
struct Sent {
    size: Size,
    rows: Vec<Row>,
    cursor: Option<[u16; 2]>,
}

/// The copy of the screen.
pub struct Grid {
    /// `VoidListener` drops the answers it would type to a program's questions: the
    /// person's own terminal gives those.
    term: Term<VoidListener>,
    parser: Processor<NothingKept>,
    strings: Strings,
    /// Output on its way from `strings` to `parser`; kept for its memory.
    plain: Vec<u8>,
    size: Size,
    epoch: u32,
    n: u64,
    sent: Sent,
    gone: Gone,
    watch: Watch,
    /// Since when a program is drawing a screen it will say is done.
    drawing: Option<Instant>,
}

/// The parser would keep back what is printed during a synchronized update, to hand it over
/// later: perhaps after a yes, when it was printed before. So it hears that none is ever
/// open; [`Grid::held_until`] says when the screen is worth a look.
#[derive(Default)]
struct NothingKept;

impl Timeout for NothingKept {
    fn set_timeout(&mut self, _: Duration) {}
    fn clear_timeout(&mut self) {}
    fn pending_timeout(&self) -> bool {
        false
    }
}

/// Lines that left the top of the screen.
struct Gone {
    /// Of the lines the grid keeps above the screen, how many were taken.
    taken: usize,
    /// Since the last update, at most [`SCROLL`].
    scrolled: VecDeque<Row>,
    /// And how many before those.
    skipped: u64,
    /// The last ones, at most [`SCROLL`], for those who come late. The newest are in
    /// `scrolled` too.
    past: VecDeque<Row>,
    /// What viewers have no longer counts: the next update is a full screen.
    whole_due: bool,
}

impl Gone {
    /// Takes the new ones. In a full-screen program there are none: it has no history, and
    /// the shell's waits below it, all taken.
    fn take(&mut self, term: &mut Term<VoidListener>) {
        let have = term.grid().history_size();
        let new = have.saturating_sub(self.taken);
        let keep = new.min(SCROLL);
        if new > keep {
            self.skipped += (new - keep + self.scrolled.len()) as u64;
            self.scrolled.clear();
            self.past.clear();
        }
        for back in (1..=keep).rev() {
            let row = row(term, -(back as i32));
            self.past.push_back(row.clone());
            self.scrolled.push_back(row);
        }
        while self.past.len() > SCROLL {
            self.past.pop_front();
        }
        while self.scrolled.len() > SCROLL {
            self.scrolled.pop_front();
            self.skipped += 1;
        }
        if have > TAKE {
            // As many as the largest window could bring back.
            shorten(term, wire::ROWS.into());
        }
        self.taken = term.grid().history_size();
    }

    /// None of them count any more, nor the ones that weren't taken yet.
    fn forget(&mut self, term: &Term<VoidListener>) {
        self.taken = term.grid().history_size();
        self.scrolled.clear();
        self.past.clear();
        self.skipped = 0;
        self.whole_due = true;
    }
}

/// Leaves the grid at most `most` lines above the screen, the newest.
fn shorten(term: &mut Term<VoidListener>, most: usize) {
    term.grid_mut().update_history(most);
    term.grid_mut().update_history(HISTORY);
}

/// Leaves the grid no line above the screen, nor above the shell's while a full-screen
/// program covers it.
fn purge(term: &mut Term<VoidListener>) {
    on_shells(term, |term| shorten(term, 0));
}

/// Does something to the shell's grid, also while a full-screen program covers it.
fn on_shells(term: &mut Term<VoidListener>, act: impl FnOnce(&mut Term<VoidListener>)) {
    if !is_full(term) {
        return act(term);
    }
    // It can be reached only by going back to it, and the way there again starts with an
    // empty screen.
    let covering = term.grid().clone();
    term.swap_alt();
    act(term);
    term.swap_alt();
    *term.grid_mut() = covering;
}

/// Whether a full-screen program covers the shell's screen.
fn is_full(term: &Term<VoidListener>) -> bool {
    term.mode().contains(TermMode::ALT_SCREEN)
}

impl Grid {
    /// An empty screen.
    pub fn new(size: Size) -> Grid {
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        Grid {
            term: Term::new(config, &size, VoidListener),
            parser: Processor::new(),
            strings: Strings::default(),
            plain: Vec::new(),
            size,
            epoch: 0,
            n: 0,
            sent: Sent {
                size,
                rows: vec![Row::default(); size.rows.into()],
                cursor: None,
            },
            gone: Gone {
                taken: 0,
                scrolled: VecDeque::new(),
                skipped: 0,
                past: VecDeque::new(),
                whole_due: true,
            },
            watch: Watch::default(),
            drawing: None,
        }
    }

    /// Reads what a program printed.
    pub fn feed(&mut self, output: &[u8]) {
        let mut plain = std::mem::take(&mut self.plain);
        plain.clear();
        self.strings.pass(output, &mut plain);
        for piece in plain.chunks(PIECE) {
            let mut screen = Screen {
                term: &mut self.term,
                gone: &mut self.gone,
                watch: &mut self.watch,
                drawing: &mut self.drawing,
            };
            self.parser.advance(&mut screen, piece);
            if self.term.grid().history_size() > TAKE {
                self.gone.take(&mut self.term);
            }
        }
        self.plain = plain;
    }

    /// Lines above the screen until now are nobody's business any more: the next update is
    /// a full screen without them, and a larger window doesn't bring them back.
    pub fn forget_past(&mut self) {
        self.watch.leave(&mut self.term);
        purge(&mut self.term);
        self.gone.forget(&self.term);
    }

    /// Nobody has seen anything yet, whoever asks for the [`whole`](Grid::whole) of it.
    pub fn forget_all(&mut self) {
        self.forget_past();
        self.sent.rows.fill(Row::default());
        self.sent.cursor = None;
    }

    /// Hides the last `lines` rows for good, all of them if a full-screen program shows, and
    /// everything above the screen. As if nobody had seen anything yet.
    pub fn hide_last(&mut self, lines: usize) {
        if is_full(&self.term) {
            hide::wipe(&mut self.term, usize::MAX);
        }
        on_shells(&mut self.term, |term| hide::wipe(term, lines));
        self.forget_all();
    }

    /// The terminal has another size now. Older lines were wrapped for the old one, so the
    /// past starts again.
    pub fn resize(&mut self, size: Size) {
        self.watch.leave(&mut self.term);
        self.term.resize(size);
        self.size = size;
        self.gone.forget(&self.term);
    }

    /// When a program asked to be drawn only once it's done: until when that is honoured.
    pub fn held_until(&self) -> Option<Instant> {
        self.drawing.map(|since| since + HOLD)
    }

    /// What changed since the last update, if anything.
    pub fn update(&mut self) -> Option<Update> {
        self.watch.look(&mut self.term);
        self.gone.take(&mut self.term);
        let rows: Vec<Row> = (0..i32::from(self.size.rows))
            .map(|l| row(&self.term, l))
            .collect();
        let cursor = self.cursor();
        if std::mem::take(&mut self.gone.whole_due) {
            self.gone.scrolled.clear();
            self.gone.skipped = 0;
            self.epoch = self.epoch.wrapping_add(1);
            self.n += 1;
            self.sent = Sent {
                size: self.size,
                rows,
                cursor,
            };
            return Some(self.whole());
        }
        let shift = self.gone.scrolled.len();
        let skipped = std::mem::take(&mut self.gone.skipped);
        // The viewer's screen after the shift; only where that is wrong is a row sent.
        let blank = Row::default();
        let before = |i: usize| match skipped {
            0 => self.sent.rows.get(i),
            _ => None,
        };
        let scrolled: Vec<(u16, Row)> = self
            .gone
            .scrolled
            .drain(..)
            .enumerate()
            .filter(|(i, row)| before(*i) != Some(row))
            .map(|(i, row)| (i as u16, row))
            .collect();
        let lines: Vec<(u16, Row)> = rows
            .iter()
            .enumerate()
            .filter(|(i, row)| before(i + shift).unwrap_or(&blank) != *row)
            .map(|(i, row)| (i as u16, row.clone()))
            .collect();
        if lines.is_empty() && shift == 0 && skipped == 0 && cursor == self.sent.cursor {
            return None;
        }
        self.n += 1;
        self.sent.rows = rows;
        self.sent.cursor = cursor;
        Some(Update::Rows {
            epoch: self.epoch,
            n: self.n,
            part: [1, 1],
            cursor,
            shift: shift as u16,
            skipped,
            scrolled,
            lines,
        })
    }

    /// Everything as of the last update, for someone who comes late.
    pub fn whole(&self) -> Update {
        // While a full screen is due, the past belongs to what nobody has heard of yet.
        let past = if self.gone.whole_due {
            Vec::new()
        } else {
            let unsent = self.gone.scrolled.len();
            self.gone.past.iter().rev().skip(unsent).cloned().collect()
        };
        Update::Screen {
            epoch: self.epoch,
            n: self.n,
            part: [1, 1],
            size: [self.sent.size.cols, self.sent.size.rows],
            cursor: self.sent.cursor,
            lines: (0..)
                .zip(&self.sent.rows)
                .filter(|(_, row)| **row != Row::default())
                .map(|(i, row)| (i, row.clone()))
                .collect(),
            past,
        }
    }

    fn cursor(&self) -> Option<[u16; 2]> {
        let at = self.term.grid().cursor.point;
        self.term.mode().contains(TermMode::SHOW_CURSOR).then(|| {
            let col = Layout::of(&self.term, at.line.0).place(at.column.0);
            [
                at.line.0.max(0) as u16,
                col.min(self.term.columns() - 1) as u16,
            ]
        })
    }
}

/// Where the cells of a row stand for viewers: something hidden takes the room of
/// [`HIDDEN`], so that nothing after it tells how long it is.
struct Layout {
    /// What isn't a gap after something hidden.
    spans: Vec<Span>,
}

struct Span {
    from: usize,
    to: usize,
    /// Where the first of its cells stands.
    at: usize,
    hidden: bool,
}

impl Layout {
    fn of(term: &Term<VoidListener>, line: i32) -> Layout {
        let cells = &term.grid()[Line(line)][..];
        let end = cells.iter().rposition(|c| !is_gap(c)).map_or(0, |i| i + 1);
        let mut layout = Layout { spans: Vec::new() };
        let mut after_hidden = false;
        let mut from = 0;
        while from < end {
            let hidden = hide::is_hidden(&cells[from]);
            let same = |c: &&Cell| hide::is_hidden(c) == hidden;
            let mut to = from + cells[from..end].iter().take_while(same).count();
            if after_hidden && !hidden {
                from += cells[from..to].iter().take_while(|c| is_gap(c)).count();
                let gap = |i: &usize| is_gap(&cells[*i]) && is_gap(&cells[*i + 1]);
                to = (from..to.saturating_sub(1)).find(gap).unwrap_or(to);
            }
            after_hidden |= hidden;
            if from < to {
                let at = layout.place(from);
                layout.spans.push(Span {
                    from,
                    to,
                    at,
                    hidden,
                });
            }
            from = to;
        }
        layout
    }

    /// Where cell `col` stands. What comes after a gap wider than one blank stays in its
    /// column if there is room, as in a table or beside a border.
    fn place(&self, col: usize) -> usize {
        let Some(span) = self.spans.iter().rfind(|span| span.from <= col) else {
            return col;
        };
        let end = span.at
            + if span.hidden {
                HIDDEN_WIDTH
            } else {
                span.to - span.from
            };
        match col.checked_sub(span.to) {
            None if span.hidden => end,
            None => span.at + col - span.from,
            Some(gap @ 0..2) => end + gap,
            Some(_) => (end + 1).max(col),
        }
    }
}

/// Columns of [`HIDDEN`].
const HIDDEN_WIDTH: usize = 11;

/// Row `line`, from 0 at the top of the screen; -1 is the newest above it.
fn row(term: &Term<VoidListener>, line: i32) -> Row {
    let cells = &term.grid()[Line(line)][..];
    let mut row = Row {
        runs: Vec::new(),
        wraps: cells[cells.len() - 1].flags.contains(Flags::WRAPLINE),
    };
    if !cells.iter().any(hide::is_hidden) {
        draw(cells, 0..cells.len(), &mut row);
        return row;
    }
    let mut width = 0;
    for span in Layout::of(term, line).spans {
        if span.at > width {
            let look = under(&cells[span.from.saturating_sub(1)]);
            push(&mut row, &" ".repeat(span.at - width), look);
        }
        if span.hidden {
            push(&mut row, HIDDEN, Look::default());
        } else {
            draw(cells, span.from..span.to, &mut row);
        }
        width = row.runs.iter().map(Run::width).sum();
    }
    // A background goes on to the edge: where it ended would tell the length.
    let look = under(&cells[cells.len() - 1]);
    if width < cells.len() && look != Look::default() {
        push(&mut row, &" ".repeat(cells.len() - width), look);
    }
    cut(&mut row, cells.len());
    row
}

/// What is seen of a cell where nothing is written.
fn under(cell: &Cell) -> Look {
    if is_gap(cell) && !blank(cell) {
        look(cell)
    } else {
        Look {
            bg: color(cell.bg),
            ..Look::default()
        }
    }
}

fn push(row: &mut Row, text: &str, look: Look) {
    match row.runs.last_mut() {
        Some(run) if run.look == look => run.text.push_str(text),
        _ => row.runs.push(Run {
            text: text.into(),
            look,
        }),
    }
}

/// Cuts off what doesn't fit into `cols`.
fn cut(row: &mut Row, cols: usize) {
    let mut left = cols;
    for run in &mut row.runs {
        if run.width() <= left {
            left -= run.width();
            continue;
        }
        let cell = if run.look.attrs.has(Attrs::WIDE) {
            2
        } else {
            1
        };
        let fits = if run.look.attrs.has(Attrs::ONE_CELL) {
            0
        } else {
            left / cell
        };
        run.text = run.text.chars().take(fits).collect();
        left = 0;
    }
    row.runs.retain(|run| !run.text.is_empty());
}

/// Adds the cells of `range` to `row`, without blank ones at the end.
fn draw(cells: &[Cell], range: std::ops::Range<usize>, row: &mut Row) {
    let Some(last) = range.clone().rev().find(|c| !blank(&cells[*c])) else {
        return;
    };
    let spacer = |c: usize| c < range.end && cells[c].flags.contains(Flags::WIDE_CHAR_SPACER);
    let mut c = range.start;
    while c <= last {
        let cell = &cells[c];
        let mut look = look(cell);
        let mut marks = cell
            .zerowidth()
            .into_iter()
            .flatten()
            .filter(|m| !wire::hidden(**m))
            .take(MARKS)
            .peekable();
        // Overwriting half of a wide character can leave either half alone.
        let wide = cell.flags.contains(Flags::WIDE_CHAR) && spacer(c + 1);
        let shown = match cell.c {
            _ if cell.flags.contains(Flags::HIDDEN) || spacer(c) => ' ',
            // The grid marks where a tab began.
            '\t' => ' ',
            c if wire::hidden(c) => '\u{fffd}',
            c if !wide && c.width() != Some(1) => ' ',
            c => c,
        };
        if wide {
            look.attrs = look.attrs.and(Attrs::WIDE);
        }
        let one_cell = marks.peek().is_some() && shown != ' ';
        if one_cell {
            look.attrs = look.attrs.and(Attrs::ONE_CELL);
        }
        match row.runs.last_mut() {
            Some(run) if run.look == look && !one_cell => run.text.push(shown),
            _ => row.runs.push(Run {
                text: shown.into(),
                look,
            }),
        }
        if one_cell && let Some(run) = row.runs.last_mut() {
            run.text.extend(marks);
        }
        c += if wide { 2 } else { 1 };
    }
}

/// Whether nothing is written in a cell, whatever its background.
fn is_gap(cell: &Cell) -> bool {
    let half = Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER;
    matches!(cell.c, ' ' | '\t') && !hide::is_hidden(cell) && !cell.flags.intersects(half)
}

/// Whether a cell shows nothing, not even a background.
fn blank(cell: &Cell) -> bool {
    let shows = Flags::INVERSE
        | Flags::ALL_UNDERLINES
        | Flags::STRIKEOUT
        | Flags::WIDE_CHAR
        | Flags::WIDE_CHAR_SPACER;
    matches!(cell.c, ' ' | '\t') && color(cell.bg).is_none() && !cell.flags.intersects(shows)
}

fn look(cell: &Cell) -> Look {
    let mut attrs = Attrs::default();
    for (flag, attr) in [
        (Flags::BOLD, Attrs::BOLD),
        (Flags::DIM, Attrs::DIM),
        (Flags::ITALIC, Attrs::ITALIC),
        (Flags::ALL_UNDERLINES, Attrs::UNDERLINE),
        (Flags::INVERSE, Attrs::INVERSE),
        (Flags::STRIKEOUT, Attrs::STRIKE),
    ] {
        if cell.flags.intersects(flag) {
            attrs = attrs.and(attr);
        }
    }
    Look {
        fg: color(cell.fg),
        bg: color(cell.bg),
        attrs,
    }
}

/// None for the terminal's own text and background colours.
fn color(color: Ansi) -> Option<Color> {
    match color {
        Ansi::Named(name) => {
            let i = name as usize;
            let dim = NamedColor::DimBlack as usize;
            if i < 16 {
                Some(Color::Index(i as u8))
            } else if (dim..dim + 8).contains(&i) {
                Some(Color::Index((i - dim) as u8))
            } else {
                None
            }
        }
        Ansi::Indexed(i) => Some(Color::Index(i)),
        Ansi::Spec(rgb) => Some(Color::Rgb([rgb.r, rgb.g, rgb.b])),
    }
}

/// What a program may do to the grid: write, move and clear. The parser's other calls,
/// such as titles, links, the clipboard, colours of the terminal itself and questions, end
/// in the trait's empty methods.
///
/// Clearing is noted right where the grid is told to, whatever bytes said it.
struct Screen<'a> {
    term: &'a mut Term<VoidListener>,
    gone: &'a mut Gone,
    watch: &'a mut Watch,
    drawing: &'a mut Option<Instant>,
}

impl Screen<'_> {
    /// Before anything becomes of what was printed: finds the keys in it.
    fn look(&mut self) {
        self.watch.leave(self.term);
    }

    /// `clear` is also how people get rid of something they don't want seen.
    fn forget_past(&mut self) {
        purge(self.term);
        self.gone.forget(self.term);
    }

    /// Writing over the second half of a wide character, or a first one at the row's end, the
    /// grid blanks the cell before it, also when that is a letter by now: half of a key would
    /// be left, and nothing to know it by. So such a half goes first. While characters are
    /// inserted, it's the one at the row's end that comes by the cursor.
    fn clear_half(&mut self) {
        let at = self.term.grid().cursor.point;
        let last = self.term.last_column();
        let inserts = self.term.mode().contains(TermMode::INSERT) && at.column < last;
        let col = if inserts { last } else { at.column };
        let cells = &self.term.grid()[at.line];
        let is = |col: Column, flag| cells[col].flags.contains(flag);
        let second = is(col, Flags::WIDE_CHAR_SPACER)
            && (inserts || col == 0 || !is(col - 1, Flags::WIDE_CHAR));
        if second || (col == last && is(col, Flags::WIDE_CHAR)) {
            let halves = Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER;
            self.term.grid_mut()[at.line][col].flags.remove(halves);
        }
    }

    /// Marks on the cell the next combining character would join; the grid itself keeps
    /// any number of them.
    fn marks(&self) -> usize {
        let grid = self.term.grid();
        let at = grid.cursor.point;
        let mut col = at.column.0;
        if !grid.cursor.input_needs_wrap {
            col = col.saturating_sub(1);
        }
        if grid[at.line][Column(col)]
            .flags
            .contains(Flags::WIDE_CHAR_SPACER)
        {
            col = col.saturating_sub(1);
        }
        grid[at.line][Column(col)]
            .zerowidth()
            .map_or(0, <[char]>::len)
    }
}

/// Passed on as they are.
macro_rules! passes {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $kind),*) { self.term.$name($($arg),*); })*
    };
}

/// Passed on once what was printed has been [looked](Screen::look) through.
macro_rules! moves {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $kind),*) {
            self.look();
            self.term.$name($($arg),*);
        })*
    };
}

/// The same for what can bring two parts of a line together, which may make a key.
macro_rules! edits {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $kind),*) {
            self.look();
            self.term.$name($($arg),*);
            self.watch.printed = true;
        })*
    };
}

impl Handler for Screen<'_> {
    fn input(&mut self, c: char) {
        let width = if c.is_ascii() { Some(1) } else { c.width() };
        let mark = width == Some(0);
        if mark && (wire::hidden(c) || self.marks() >= MARKS) {
            return;
        }
        let cursor = &self.term.grid().cursor;
        let wraps = cursor.input_needs_wrap
            || (width == Some(2) && cursor.point.column == self.term.last_column());
        if mark {
            self.term.input(c);
        } else if wraps {
            // The row may leave the screen now.
            let hidden = self.watch.wrap(self.term);
            self.term.input(c);
            self.watch.wrapped(self.term, hidden);
        } else {
            self.clear_half();
            self.term.input(c);
        }
        self.watch.printed = true;
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        self.look();
        match mode {
            // The grid would keep what was on the screen as past lines, and so show viewers
            // what someone just cleared. Most terminals don't.
            ClearMode::All => self.term.grid_mut().reset_region(..),
            ClearMode::Above => {
                // With the cursor on the second row it forgets about the first.
                if self.term.grid().cursor.point.line == 1 {
                    self.term.grid_mut().reset_region(..Line(1));
                }
                self.term.clear_screen(mode);
            }
            ClearMode::Below => self.term.clear_screen(mode),
            ClearMode::Saved => self.forget_past(),
        }
    }

    fn reset_state(&mut self) {
        self.term.reset_state();
        *self.drawing = None;
        self.forget_past();
    }

    fn delete_lines(&mut self, rows: usize) {
        self.look();
        // From the top row, the grid would keep them as past lines.
        let keeps = self.term.grid().cursor.point.line == 0 && !is_full(self.term);
        if keeps {
            self.gone.take(self.term);
        }
        self.term.delete_lines(rows);
        if keeps {
            shorten(self.term, 0);
            self.gone.taken = 0;
        }
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.look();
        match mode {
            PrivateMode::Named(NamedPrivateMode::SyncUpdate) => {
                self.drawing.get_or_insert_with(Instant::now);
            }
            PrivateMode::Named(NamedPrivateMode::SwapScreenAndSetRestoreCursor) => {
                self.gone.take(self.term);
                self.term.set_private_mode(mode);
            }
            _ => self.term.set_private_mode(mode),
        }
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.look();
        match mode {
            PrivateMode::Named(NamedPrivateMode::SyncUpdate) => *self.drawing = None,
            PrivateMode::Named(NamedPrivateMode::SwapScreenAndSetRestoreCursor)
                if is_full(self.term) =>
            {
                self.term.unset_private_mode(mode);
                // Another size meanwhile may have moved lines there that nobody printed.
                self.gone.taken = self.term.grid().history_size();
            }
            _ => self.term.unset_private_mode(mode),
        }
    }

    moves! {
        goto(line: i32, col: usize);
        goto_line(line: i32);
        goto_col(col: usize);
        move_up(rows: usize);
        move_down(rows: usize);
        move_forward(cols: usize);
        move_backward(cols: usize);
        move_down_and_cr(rows: usize);
        move_up_and_cr(rows: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        linefeed();
        newline();
        substitute();
        scroll_up(rows: usize);
        scroll_down(rows: usize);
        insert_blank_lines(rows: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        restore_cursor_position();
        reverse_index();
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        decaln();
    }

    edits! {
        insert_blank(count: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        clear_line(mode: LineClearMode);
    }

    passes! {
        set_horizontal_tabstop();
        save_cursor_position();
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        terminal_attribute(attr: Attr);
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
    }
}

#[cfg(test)]
mod tests;
