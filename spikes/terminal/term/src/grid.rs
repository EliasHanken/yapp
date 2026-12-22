//! The helper's second copy of the screen, and the changes between two looks at it.
use std::collections::VecDeque;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color as Ansi, NamedColor, Processor};

use crate::wire::{Color, Msg, Row, Run};

/// Lines kept for people who join late.
pub const LATE: usize = 200;
/// Scrolled lines sent in one update; more are said to be skipped.
pub const SCROLLED: usize = 200;
/// The grid's own history is emptied into ours beyond this.
const HARVEST: usize = 5_000;

#[derive(Clone, Copy)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Grid {
    /// `VoidListener` drops what the grid would answer, copy or announce: queries, OSC 52,
    /// titles.
    term: Term<VoidListener>,
    parser: Processor,
    size: Size,
    epoch: u32,
    n: u64,
    /// As last sent.
    sent: Vec<Row>,
    cursor: [u16; 2],
    /// Of the grid's history, how many lines were taken already.
    taken: usize,
    /// Scrolled off since the last update.
    fresh: VecDeque<Row>,
    skipped: u64,
    late: VecDeque<Row>,
}

impl Grid {
    pub fn new(size: Size) -> Grid {
        let config = Config { scrolling_history: 2 * HARVEST, ..Config::default() };
        Grid {
            term: Term::new(config, &size, VoidListener),
            parser: Processor::new(),
            size,
            epoch: 0,
            n: 0,
            sent: vec![Row::default(); size.rows],
            cursor: [0, 0],
            taken: 0,
            fresh: VecDeque::new(),
            skipped: 0,
            late: VecDeque::new(),
        }
    }

    /// Read output. In pieces, so more lines can't scroll by than the history holds.
    pub fn feed(&mut self, bytes: &[u8]) {
        for piece in bytes.chunks(4096) {
            self.parser.advance(&mut self.term, piece);
            self.harvest();
        }
    }

    fn harvest(&mut self) {
        let have = self.term.grid().history_size();
        if have < self.taken {
            // The program cleared the scrollback (CSI 3 J), or a resize pulled lines back.
            self.taken = have;
            self.late.clear();
        }
        let new = have - self.taken;
        // Only the newest can be sent or kept.
        let keep = new.min(SCROLLED.max(LATE));
        self.skipped += (new - keep) as u64;
        for back in (1..=keep).rev() {
            let row = self.row(-(back as i32));
            self.late.push_back(row.clone());
            self.fresh.push_back(row);
        }
        while self.late.len() > LATE {
            self.late.pop_front();
        }
        while self.fresh.len() > SCROLLED {
            self.fresh.pop_front();
            self.skipped += 1;
        }
        self.taken = have;
        if have > HARVEST {
            self.term.grid_mut().clear_history();
            self.taken = 0;
        }
    }

    pub fn resize(&mut self, size: Size) {
        self.harvest();
        self.term.resize(size);
        self.size = size;
        self.taken = self.term.grid().history_size();
        self.epoch += 1;
        self.sent = Vec::new();
    }

    fn row(&self, line: i32) -> Row {
        let grid = self.term.grid();
        let cells = &grid[Line(line)];
        let cols = self.size.cols;
        let mut row = Row { r: Vec::new(), w: cells[Column(cols - 1)].flags.contains(Flags::WRAPLINE) };
        let last = (0..cols).rev().find(|c| !blank(&cells[Column(*c)]));
        let Some(last) = last else { return row };
        let mut text = String::new();
        let mut style = None;
        for c in 0..=last {
            let cell = &cells[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let s = look(cell);
            if style.as_ref() != Some(&s) {
                if let Some(style) = style.replace(s) {
                    row.r.push(run(std::mem::take(&mut text), style));
                }
            }
            text.push(if cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c });
            for z in cell.zerowidth().into_iter().flatten().take(4) {
                text.push(*z);
            }
        }
        if let Some(style) = style {
            row.r.push(run(text, style));
        }
        row
    }

    fn screen(&self) -> Vec<Row> {
        (0..self.size.rows as i32).map(|l| self.row(l)).collect()
    }

    fn cursor_now(&self) -> [u16; 2] {
        let p = self.term.grid().cursor.point;
        [p.line.0.max(0) as u16, p.column.0 as u16]
    }

    /// What changed since the last call, if anything.
    pub fn update(&mut self) -> Option<Msg> {
        if self.sent.is_empty() {
            return Some(self.advance_whole());
        }
        let now = self.screen();
        let cursor = self.cursor_now();
        let fresh: Vec<Row> = self.fresh.drain(..).collect();
        let skipped = std::mem::take(&mut self.skipped);
        let shift = if skipped > 0 { fresh.len().max(self.size.rows) } else { fresh.len() };
        // The viewer moves its rows up by `shift`; what it then has wrong is sent.
        let moved = |i: usize| if skipped > 0 { None } else { self.sent.get(i + shift) };
        let empty = Row::default();
        let lines: Vec<(u16, Row)> = now
            .iter()
            .enumerate()
            .filter(|(i, row)| moved(*i).unwrap_or(&empty) != *row)
            .map(|(i, row)| (i as u16, row.clone()))
            .collect();
        let scrolled: Vec<(u32, Row)> = fresh
            .into_iter()
            .enumerate()
            .filter(|(i, row)| skipped > 0 || self.sent.get(*i) != Some(row))
            .map(|(i, row)| (i as u32, row))
            .collect();
        if lines.is_empty() && shift == 0 && cursor == self.cursor {
            return None;
        }
        self.sent = now;
        self.cursor = cursor;
        self.n += 1;
        Some(Msg::Rows { epoch: self.epoch, n: self.n, part: [1, 1], cursor, shift: shift as u32, skipped, scrolled, lines })
    }

    fn advance_whole(&mut self) -> Msg {
        self.sent = self.screen();
        self.cursor = self.cursor_now();
        self.fresh.clear();
        self.skipped = 0;
        self.n += 1;
        self.whole()
    }

    /// Everything, for someone who joins late: the screen as last sent, and the lines
    /// before it.
    pub fn whole(&self) -> Msg {
        let pending = self.fresh.len();
        let old = self.late.iter().rev().skip(pending).enumerate().map(|(i, r)| (-(i as i32) - 1, r.clone()));
        let now = self.sent.iter().enumerate().filter(|(_, r)| **r != Row::default()).map(|(i, r)| (i as i32, r.clone()));
        Msg::Screen {
            epoch: self.epoch,
            n: self.n,
            part: [1, 1],
            cols: self.size.cols as u16,
            rows: self.size.rows as u16,
            cursor: self.cursor,
            // The screen first: it shows before the scrollback when it takes several packets.
            lines: now.chain(old).collect(),
        }
    }

    pub fn text(&self) -> Vec<String> {
        self.screen().iter().map(Row::text).collect()
    }
}

type Look = (Option<Color>, Option<Color>, u16);

fn color(c: Ansi) -> Option<Color> {
    match c {
        Ansi::Named(NamedColor::Foreground | NamedColor::Background | NamedColor::BrightForeground | NamedColor::Cursor | NamedColor::DimForeground) => None,
        Ansi::Named(n) => match n as usize {
            i if i < 16 => Some(Color::Index(i as u8)),
            i => Some(Color::Index(i.saturating_sub(NamedColor::DimBlack as usize) as u8 & 7)),
        },
        Ansi::Indexed(i) => Some(Color::Index(i)),
        Ansi::Spec(rgb) => Some(Color::Rgb(format!("{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b))),
    }
}

fn look(cell: &Cell) -> Look {
    let shown = Flags::INVERSE | Flags::BOLD | Flags::ITALIC | Flags::DIM | Flags::STRIKEOUT | Flags::UNDERLINE;
    (color(cell.fg), color(cell.bg), (cell.flags & shown).bits())
}

fn run(text: String, (fg, bg, attrs): Look) -> Run {
    if fg.is_none() && bg.is_none() && attrs == 0 {
        Run::Plain(text)
    } else {
        Run::Styled(text, fg, bg, attrs)
    }
}

fn blank(cell: &Cell) -> bool {
    cell.c == ' ' && color(cell.bg).is_none() && !cell.flags.intersects(Flags::INVERSE | Flags::UNDERLINE | Flags::STRIKEOUT | Flags::WIDE_CHAR_SPACER)
}
