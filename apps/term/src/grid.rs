//! A second copy of the terminal's screen, and what changed between two looks at it.
//!
//! Output is hostile until shown otherwise: a program can print anything. Of what it says,
//! only what [`Screen`] passes on reaches the grid; sequences that carry text are gone
//! before that ([`Strings`]). What a program can make this keep has a ceiling.

use std::collections::VecDeque;
use std::time::Instant;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, Color as Ansi, Handler, LineClearMode, Mode, NamedColor,
    PrivateMode, Processor, StandardCharset, TabulationClearMode,
};
use unicode_width::UnicodeWidthChar as _;
use yapp_terminal::wire::{self, Attrs, Color, Look, MARKS, Row, Run, SCROLL, Update};

use crate::strings::Strings;

/// Lines the grid keeps above the screen until they are [taken](Grid::take_scrolled).
const HISTORY: usize = 1_024;
/// Taken at the latest when there are this many.
const TAKE: usize = HISTORY / 2;
/// Output is read in pieces of this size, so few lines scroll by between two takes.
const PIECE: usize = 4_096;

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
    parser: Processor,
    strings: Strings,
    /// Output on its way from `strings` to `parser`; kept for its memory.
    plain: Vec<u8>,
    size: Size,
    epoch: u32,
    n: u64,
    sent: Sent,
    /// The next update is a full screen.
    whole_due: bool,
    /// Of the lines above the screen, how many were taken; none when that must be found
    /// out again.
    taken: Option<usize>,
    /// Scrolled off since the last update, at most [`SCROLL`].
    scrolled: VecDeque<Row>,
    /// And how many before those.
    skipped: u64,
    /// The last lines that scrolled off, at most [`SCROLL`], for those who come late. The
    /// newest are in `scrolled` too.
    past: VecDeque<Row>,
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
            whole_due: true,
            taken: Some(0),
            scrolled: VecDeque::new(),
            skipped: 0,
            past: VecDeque::new(),
        }
    }

    /// Reads what a program printed.
    pub fn feed(&mut self, output: &[u8]) {
        let mut plain = std::mem::take(&mut self.plain);
        plain.clear();
        self.strings.pass(output, &mut plain);
        let mut rest = &plain[..];
        while !rest.is_empty() {
            // What clears the past ends a piece, so that it is seen before new lines hide it.
            let most = &rest[..rest.len().min(PIECE)];
            let cut = (1..=most.len()).find(|end| clears(&most[..*end]));
            let piece;
            (piece, rest) = rest.split_at(cut.unwrap_or(most.len()));
            self.parser.advance(&mut Screen(&mut self.term), piece);
            self.count(piece);
        }
        self.plain = plain;
    }

    /// Looks at how many lines scrolled off because of `piece`.
    fn count(&mut self, piece: &[u8]) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            // A full-screen program: it has no history, and the shell's waits below it.
            return;
        }
        let have = self.term.grid().history_size();
        let taken = *self.taken.get_or_insert(have);
        if have < taken || (have == 0 && clears(piece)) {
            // `clear` is also how people get rid of something they don't want seen.
            self.forget_past();
        } else if have == HISTORY {
            // Full, so the oldest were pushed out. How many is a close guess: a newline
            // above the last row scrolls nothing.
            let new = piece.iter().filter(|b| **b == b'\n').count();
            self.skipped += new.saturating_sub(have - taken) as u64;
            self.take_scrolled();
        } else if have > TAKE {
            self.take_scrolled();
        }
    }

    /// Takes the lines that scrolled off since the last time.
    fn take_scrolled(&mut self) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let have = self.term.grid().history_size();
        let new = have - self.taken.unwrap_or(have).min(have);
        let keep = new.min(SCROLL);
        if new > keep {
            self.skipped += (new - keep + self.scrolled.len()) as u64;
            self.scrolled.clear();
            self.past.clear();
        }
        for back in (1..=keep).rev() {
            let row = self.row(-(back as i32));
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
        self.taken = Some(have);
        if have > TAKE {
            self.term.grid_mut().clear_history();
            self.taken = Some(0);
        }
    }

    /// Lines above the screen until now are nobody's business any more: the next update is
    /// a full screen without them.
    pub fn forget_past(&mut self) {
        self.scrolled.clear();
        self.past.clear();
        self.skipped = 0;
        self.whole_due = true;
        self.taken = if self.term.mode().contains(TermMode::ALT_SCREEN) {
            None
        } else {
            Some(self.term.grid().history_size())
        };
    }

    /// The terminal has another size now. Older lines were wrapped for the old one, so the
    /// past starts again.
    pub fn resize(&mut self, size: Size) {
        self.term.resize(size);
        self.size = size;
        self.forget_past();
    }

    /// When a program asked to be drawn only once it's done: until when that is honoured.
    pub fn held_until(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// What changed since the last update, if anything.
    pub fn update(&mut self) -> Option<Update> {
        if self
            .held_until()
            .is_some_and(|until| Instant::now() >= until)
        {
            self.parser.stop_sync(&mut Screen(&mut self.term));
            self.count(&[]);
        }
        self.take_scrolled();
        let rows: Vec<Row> = (0..i32::from(self.size.rows))
            .map(|l| self.row(l))
            .collect();
        let cursor = self.cursor();
        if self.whole_due {
            self.whole_due = false;
            self.scrolled.clear();
            self.skipped = 0;
            self.epoch = self.epoch.wrapping_add(1);
            self.n += 1;
            self.sent = Sent {
                size: self.size,
                rows,
                cursor,
            };
            return Some(self.whole());
        }
        let shift = self.scrolled.len();
        let skipped = std::mem::take(&mut self.skipped);
        // The viewer's screen after the shift; only where that is wrong is a row sent.
        let blank = Row::default();
        let before = |i: usize| match skipped {
            0 => self.sent.rows.get(i),
            _ => None,
        };
        let scrolled: Vec<(u16, Row)> = self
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
        let past = if self.whole_due {
            Vec::new()
        } else {
            let unsent = self.scrolled.len();
            self.past.iter().rev().skip(unsent).cloned().collect()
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

    /// Row `line`, from 0 at the top of the screen; -1 is the newest above it.
    fn row(&self, line: i32) -> Row {
        let cells = &self.term.grid()[Line(line)];
        let cols = usize::from(self.size.cols);
        let mut row = Row {
            runs: Vec::new(),
            wraps: cells[Column(cols - 1)].flags.contains(Flags::WRAPLINE),
        };
        let Some(last) = (0..cols).rev().find(|c| !blank(&cells[Column(*c)])) else {
            return row;
        };
        let spacer =
            |c: usize| c < cols && cells[Column(c)].flags.contains(Flags::WIDE_CHAR_SPACER);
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
                c if wire::hidden(c) => '\u{fffd}',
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
}

/// Whether the last thing in `output` clears the lines above the screen: `CSI 3 J`, or a
/// reset of the whole terminal.
fn clears(output: &[u8]) -> bool {
    match output {
        [.., b'J'] => output.ends_with(b"\x1b[3J"),
        [.., b'c'] => output.ends_with(b"\x1bc"),
        _ => false,
    }
}

/// Whether a cell shows nothing, not even a background.
fn blank(cell: &Cell) -> bool {
    let shows = Flags::INVERSE
        | Flags::ALL_UNDERLINES
        | Flags::STRIKEOUT
        | Flags::WIDE_CHAR
        | Flags::WIDE_CHAR_SPACER;
    cell.c == ' ' && color(cell.bg).is_none() && !cell.flags.intersects(shows)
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
struct Screen<'a>(&'a mut Term<VoidListener>);

impl Screen<'_> {
    /// Marks on the cell the next combining character would join; the grid itself keeps
    /// any number of them.
    fn marks(&self) -> usize {
        let grid = self.0.grid();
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
        $(fn $name(&mut self, $($arg: $kind),*) { self.0.$name($($arg),*); })*
    };
}

impl Handler for Screen<'_> {
    fn input(&mut self, c: char) {
        let mark = !c.is_ascii() && c.width() == Some(0);
        if mark && (wire::hidden(c) || self.marks() >= MARKS) {
            return;
        }
        self.0.input(c);
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        if matches!(mode, ClearMode::All) {
            // The grid would keep what was on the screen as past lines, and so show
            // viewers what someone just cleared. Most terminals don't.
            self.0.clear_screen(ClearMode::Above);
            self.0.clear_screen(ClearMode::Below);
        } else {
            self.0.clear_screen(mode);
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
        delete_lines(rows: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_line(mode: LineClearMode);
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reset_state();
        reverse_index();
        terminal_attribute(attr: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        unset_private_mode(mode: PrivateMode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        decaln();
    }
}

#[cfg(test)]
mod tests;
