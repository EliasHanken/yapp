//! A second copy of the terminal's screen, and what changed between two looks at it.
//!
//! Output is hostile until shown otherwise: a program can print anything. Of what it says,
//! only what [`Screen`] passes on reaches the grid; sequences that carry text are gone
//! before that ([`Strings`]). What a program can make this keep has a ceiling.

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

use crate::strings::Strings;

/// Lines the grid keeps above the screen. They are [taken](Gone::take) before it is full.
const HISTORY: usize = 1_024;
/// Taken at the latest when there are more than this many.
const TAKE: usize = HISTORY / 2;
/// Output is read in pieces of this size: as many newlines still fit above the screen.
const PIECE: usize = HISTORY - TAKE;
/// How long a screen may be left half drawn, as in other terminals.
pub const HOLD: Duration = Duration::from_millis(150);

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
    if !is_full(term) {
        return shorten(term, 0);
    }
    // The shell's grid can be reached only by going back to it, and the way there again
    // starts with an empty screen.
    let covering = term.grid().clone();
    term.swap_alt();
    shorten(term, 0);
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
        purge(&mut self.term);
        self.gone.forget(&self.term);
    }

    /// Nobody has seen anything yet, whoever asks for the [`whole`](Grid::whole) of it.
    pub fn forget_all(&mut self) {
        self.forget_past();
        self.sent.rows.fill(Row::default());
        self.sent.cursor = None;
    }

    /// The terminal has another size now. Older lines were wrapped for the old one, so the
    /// past starts again.
    pub fn resize(&mut self, size: Size) {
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
        self.term
            .mode()
            .contains(TermMode::SHOW_CURSOR)
            .then(|| [at.line.0.max(0) as u16, at.column.0 as u16])
    }
}

/// Row `line`, from 0 at the top of the screen; -1 is the newest above it.
fn row(term: &Term<VoidListener>, line: i32) -> Row {
    let cells = &term.grid()[Line(line)];
    let cols = term.columns();
    let mut row = Row {
        runs: Vec::new(),
        wraps: cells[Column(cols - 1)].flags.contains(Flags::WRAPLINE),
    };
    let Some(last) = (0..cols).rev().find(|c| !blank(&cells[Column(*c)])) else {
        return row;
    };
    let spacer = |c: usize| c < cols && cells[Column(c)].flags.contains(Flags::WIDE_CHAR_SPACER);
    let mut c = 0;
    while c <= last {
        let cell = &cells[Column(c)];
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
    row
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
    drawing: &'a mut Option<Instant>,
}

impl Screen<'_> {
    /// `clear` is also how people get rid of something they don't want seen.
    fn forget_past(&mut self) {
        purge(self.term);
        self.gone.forget(self.term);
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

macro_rules! passes {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $kind),*) { self.term.$name($($arg),*); })*
    };
}

impl Handler for Screen<'_> {
    fn input(&mut self, c: char) {
        let mark = !c.is_ascii() && c.width() == Some(0);
        if mark && (wire::hidden(c) || self.marks() >= MARKS) {
            return;
        }
        self.term.input(c);
    }

    fn clear_screen(&mut self, mode: ClearMode) {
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

    passes! {
        goto(line: i32, col: usize);
        goto_line(line: i32);
        goto_col(col: usize);
        insert_blank(count: usize);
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
        set_horizontal_tabstop();
        scroll_up(rows: usize);
        scroll_down(rows: usize);
        insert_blank_lines(rows: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_line(mode: LineClearMode);
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reverse_index();
        terminal_attribute(attr: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        decaln();
    }
}

#[cfg(test)]
mod tests;
