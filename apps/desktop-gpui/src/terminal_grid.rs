//! Drawing a shared terminal: cells of the same size, text and colours only. Fonts join
//! letters, swap in other fonts and draw past their place, so everything is put at its own
//! column and cut off at its end: what a sharer sends can't spill over the grid. Nor can it
//! hold up the app: only what's in view is drawn, and of ever different characters only so
//! many ([`Cost`]).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    App, BorderStyle, Bounds, ContentMask, FontStyle, FontWeight, Hsla, Pixels, Point, Rgba,
    SharedString, Size, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, font,
    outline, point, px, size,
};
use yapp_terminal::wire::{Attrs, Color, Look, Row};

use crate::rich_text::MONO;
use crate::theme::Theme;
use crate::theme::contrast::{Need, legible_on, ratio};

/// A row's height for each pixel of its text.
const ROW: f32 = 1.2;
/// Text smaller than this can't be told apart, so it's drawn as bars.
const TOLD_APART: f32 = 3.0;
/// How many different characters, or words of plain letters, one drawing shows: a screen of
/// Chinese has some hundreds. Each new one is looked up in fonts and drawn, which takes
/// about 0.1 ms, far longer than drawing it once more.
const DIFFERENT: usize = 1_500;

/// Text to read is no smaller than this; what's wider than its room is cut off or scrolls.
pub(crate) const READABLE: [f32; 2] = [9.0, 16.0];
/// Between a tile's edge and the terminal on it.
pub(crate) const TILE_EDGE: f32 = 4.0;

/// How big the cells are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cells {
    pub text: Pixels,
    pub width: Pixels,
    pub height: Pixels,
}

impl Cells {
    /// Cells for text of `text` pixels.
    pub(crate) fn of(text: f32, window: &Window) -> Cells {
        Cells {
            text: px(text),
            width: px(text * advance(window)),
            height: px((text * ROW).ceil()),
        }
    }

    /// Cells that fit a `grid` of columns and rows into `area`, with text no smaller than
    /// `least` and no larger than `most`.
    pub(crate) fn fitting(
        grid: [u16; 2],
        area: Size<Pixels>,
        [least, most]: [f32; 2],
        window: &Window,
    ) -> Cells {
        let area = [f32::from(area.width), f32::from(area.height)];
        Cells::of(fit(grid, area, advance(window), [least, most]), window)
    }
}

/// The rows of `screen` that a tile with room for `room` of them shows: the last ones with
/// something on them, or the `cursor`'s if that's further down, as that's where it happens.
pub(crate) fn last_rows(screen: &[Row], cursor: Option<usize>, room: usize) -> Range<usize> {
    let written = screen.iter().rposition(|row| !row.text().trim().is_empty());
    let end = written.max(cursor).map_or(0, |last| last + 1);
    // From the top while all of it fits, so that nothing jumps as the first lines come.
    let end = end.max(room).min(screen.len());
    end.saturating_sub(room)..end
}

/// How wide a letter is for each pixel of its size.
fn advance(window: &Window) -> f32 {
    let text = window.text_system();
    let font = text.resolve_font(&font(MONO));
    match text.advance(font, px(100.0), '0') {
        Ok(size) if size.width > px(0.0) => f32::from(size.width) / 100.0,
        _ => 0.6,
    }
}

/// The largest text size, in half pixels, at which `grid` fits `area`, between `least` and
/// `most`; `advance` is a letter's width at one pixel.
fn fit(grid: [u16; 2], area: [f32; 2], advance: f32, [least, most]: [f32; 2]) -> f32 {
    let [cols, rows] = grid.map(|n| f32::from(n.max(1)));
    let wide = area[0] / (cols * advance);
    let mut text = (wide * 2.0).floor() / 2.0;
    // Rows are whole pixels, so their height is tried and not worked out.
    while text > least && rows * (text * ROW).ceil() > area[1] {
        text -= 0.5;
    }
    text.clamp(least, most)
}

/// What one drawing costs, added up over its rows.
#[derive(Debug, Default)]
pub(crate) struct Cost {
    took: Cell<Duration>,
    /// What was shown so far, each once: its text, and whether bold and italic.
    shown: RefCell<HashSet<(String, bool, bool)>>,
}

impl Cost {
    /// The next drawing begins.
    pub(crate) fn start_over(&self) {
        self.took.set(Duration::ZERO);
        self.shown.borrow_mut().clear();
    }

    /// How long its rows took to draw.
    pub(crate) fn took(&self) -> Duration {
        self.took.get()
    }

    /// Whether `piece` is still shown as it is.
    fn affords(&self, piece: &Piece) -> bool {
        let marks = piece.look.attrs;
        let letters = (
            piece.text.clone(),
            marks.has(Attrs::BOLD),
            marks.has(Attrs::ITALIC),
        );
        let mut shown = self.shown.borrow_mut();
        shown.contains(&letters) || (shown.len() < DIFFERENT && shown.insert(letters))
    }
}

/// Some of a row that is drawn in one go.
#[derive(Debug, PartialEq)]
pub(crate) struct Piece {
    pub col: usize,
    /// Columns it may fill.
    pub width: usize,
    pub text: String,
    pub look: Look,
    /// Columns from one character to the next; none where they share a cell.
    pub step: Option<usize>,
}

/// `row` in pieces, as far as `cols` goes. Plain letters stay together; any other character
/// stands alone, since a font may join it with the next or draw it wider than its cell.
pub(crate) fn pieces(row: &Row, cols: usize) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut col = 0;
    for run in &row.runs {
        let cell = if run.look.attrs.has(Attrs::WIDE) {
            2
        } else {
            1
        };
        let mut add = |width: usize, text: String, step| {
            if col < cols && width > 0 {
                pieces.push(Piece {
                    col,
                    width: width.min(cols - col),
                    text,
                    look: run.look,
                    step,
                });
            }
            col += width;
        };
        if run.look.attrs.has(Attrs::ONE_CELL) {
            add(cell, run.text.clone(), None);
        } else if run.text.is_ascii() {
            add(run.width(), run.text.clone(), Some(cell));
        } else {
            for c in run.text.chars() {
                add(cell, c.to_string(), None);
            }
        }
    }
    pieces
}

/// The columns that `view` shows of a row that begins at `left`.
fn columns_in(view: Bounds<Pixels>, left: Pixels, cell: Pixels) -> Range<usize> {
    let column = |x: Pixels| ((x - left) / cell).max(0.0);
    column(view.left()).floor() as usize..column(view.right()).ceil() as usize
}

/// The [`pieces`] of `row` that are at least partly in the columns `view`.
fn pieces_in(view: &Range<usize>, row: &Row, cols: usize) -> Vec<Piece> {
    let mut pieces = pieces(row, cols);
    pieces.retain(|p| p.col < view.end && p.col + p.width > view.start);
    pieces
}

/// Where the words of `piece` are, as the first column and how many.
fn words(piece: &Piece) -> Vec<(usize, usize)> {
    let Some(step) = piece.step else {
        return match piece.text.trim().is_empty() {
            true => Vec::new(),
            false => vec![(piece.col, piece.width)],
        };
    };
    let mut words: Vec<(usize, usize)> = Vec::new();
    let end = piece.col + piece.width;
    let cells = (piece.col..end).step_by(step).zip(piece.text.chars());
    for (col, _) in cells.filter(|(_, c)| *c != ' ') {
        let width = step.min(end - col);
        match words.last_mut() {
            Some((from, long)) if *from + *long == col => *long += width,
            _ => words.push((col, width)),
        }
    }
    words
}

/// The sixteen colours programs name by number: ours, in the order they are numbered.
const NAMED: [u32; 16] = [
    0x1d1f24, 0xd6455d, 0x3f9e5a, 0xb58a2b, 0x4f74e0, 0xa35bd0, 0x2f9aa0, 0xc9ccd3, 0x6b7080,
    0xf0667c, 0x5fc47c, 0xdcb24d, 0x7c98f5, 0xc586ec, 0x57c2c7, 0xf4f5f7,
];

pub(crate) fn named(color: Color) -> Hsla {
    let hex = match color {
        Color::Rgb([r, g, b]) => u32::from_be_bytes([0, r, g, b]),
        Color::Index(i) => match i {
            0..=15 => NAMED.get(usize::from(i)).copied().unwrap_or_default(),
            // A cube of six steps each of red, green and blue.
            16..=231 => {
                let i = u32::from(i) - 16;
                let step = |n: u32| if n == 0 { 0 } else { 55 + 40 * n };
                step(i / 36) << 16 | step(i / 6 % 6) << 8 | step(i % 6)
            }
            232..=255 => (8 + 10 * (u32::from(i) - 232)) * 0x01_01_01,
        },
    };
    gpui::rgb(hex).into()
}

/// The colours of a cell: its text, and what's behind it if that isn't the page.
///
/// Text on the page is moved until it can be read there, as programs pick colours for a
/// dark or a light window and not for this one. Where a program sets both, both are kept.
pub(crate) fn colors(look: Look, theme: &Theme) -> (Hsla, Option<Hsla>) {
    let page = theme.colors.bg;
    let (fg, bg) = (look.fg.map(named), look.bg.map(named));
    let (ink, paper) = match (fg, bg) {
        (None, None) => (theme.colors.text, None),
        (Some(fg), None) => (legible_on(theme, fg, &[page], Need::Words), None),
        (Some(fg), Some(bg)) => (fg, Some(bg)),
        (None, Some(bg)) => (clearest(bg, [theme.colors.text, page]), Some(bg)),
    };
    let (ink, paper) = match look.attrs.has(Attrs::INVERSE) {
        true => (paper.unwrap_or(page), Some(ink)),
        false => (ink, paper),
    };
    match look.attrs.has(Attrs::DIM) {
        true => (ink.opacity(0.7), paper),
        false => (ink, paper),
    }
}

/// Which of two colours stands out more on `paper`.
fn clearest(paper: Hsla, [a, b]: [Hsla; 2]) -> Hsla {
    let on = |ink: Hsla| ratio(Rgba::from(ink), Rgba::from(paper));
    if on(a) >= on(b) { a } else { b }
}

/// What every row of a screen is drawn with.
#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub cols: usize,
    pub cells: Cells,
    pub theme: Theme,
}

/// Draws what is in view of `row` from `at`, with the cursor on column `cursor`, and adds
/// what that takes to `cost`.
pub(crate) fn paint_row(
    grid: &Grid,
    row: &Row,
    cursor: Option<usize>,
    at: Point<Pixels>,
    cost: &Cost,
    window: &mut Window,
    cx: &mut App,
) {
    let began = Instant::now();
    let Grid { cols, cells, theme } = *grid;
    let theme = &theme;
    let place = |col: usize, width: usize| Bounds {
        origin: point(at.x + cells.width * col as f32, at.y),
        size: size(cells.width * width as f32, cells.height),
    };
    let view = columns_in(window.content_mask().bounds, at.x, cells.width);
    let pieces = pieces_in(&view, row, cols);
    for piece in &pieces {
        if let (_, Some(paper)) = colors(piece.look, theme) {
            window.paint_quad(fill(place(piece.col, piece.width), paper));
        }
    }
    for piece in pieces {
        let marks = piece.look.attrs;
        let lines = marks.has(Attrs::UNDERLINE) || marks.has(Attrs::STRIKE);
        if !lines && piece.text.trim().is_empty() {
            continue;
        }
        let (ink, _) = colors(piece.look, theme);
        if cells.text < px(TOLD_APART) || !cost.affords(&piece) {
            for (col, width) in words(&piece) {
                let mut bar = place(col, width);
                bar.origin.y += cells.height * 0.3;
                bar.size.height = cells.height * 0.4;
                window.paint_quad(fill(bar, ink.opacity(0.6)));
            }
            continue;
        }
        let mut font = font(MONO);
        if marks.has(Attrs::BOLD) {
            font.weight = FontWeight::BOLD;
        }
        if marks.has(Attrs::ITALIC) {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: piece.text.len(),
            font,
            color: ink,
            background_color: None,
            underline: marks.has(Attrs::UNDERLINE).then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(ink),
                wavy: false,
            }),
            strikethrough: marks.has(Attrs::STRIKE).then(|| StrikethroughStyle {
                thickness: px(1.0),
                color: Some(ink),
            }),
        };
        let line = window.text_system().shape_line(
            SharedString::from(piece.text),
            cells.text,
            &[run],
            piece.step.map(|step| cells.width * step as f32),
        );
        let bounds = place(piece.col, piece.width);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Err(e) = line.paint(
                bounds.origin,
                cells.height,
                TextAlign::Left,
                None,
                window,
                cx,
            ) {
                log::debug!("a piece of a terminal couldn't be drawn: {e}");
            }
        });
    }
    if let Some(col) = cursor.filter(|col| *col < cols) {
        let bounds = place(col, 1);
        window.paint_quad(fill(bounds, theme.colors.accent.opacity(0.35)));
        window.paint_quad(outline(bounds, theme.colors.accent, BorderStyle::Solid));
    }
    cost.took.set(cost.took.get() + began.elapsed());
}

#[cfg(test)]
mod tests {
    use yapp_terminal::wire::Run;

    use super::*;

    fn run(text: &str, attrs: Attrs) -> Run {
        Run {
            text: text.into(),
            look: Look {
                attrs,
                ..Look::default()
            },
        }
    }

    fn row(runs: Vec<Run>) -> Row {
        Row { runs, wraps: false }
    }

    #[test]
    fn every_character_that_a_font_could_join_or_widen_has_its_own_place() {
        let row = row(vec![
            run("ls ", Attrs::default()),
            run("aé→", Attrs::default()),
            run("日本", Attrs::WIDE),
            run("e\u{301}", Attrs::ONE_CELL),
            run("ok", Attrs::BOLD),
        ]);
        let places: Vec<_> = pieces(&row, 80)
            .into_iter()
            .map(|p| (p.col, p.width, p.text, p.step))
            .collect();
        let place = |col, width, text: &str, step| (col, width, text.to_owned(), step);
        assert_eq!(
            places,
            [
                place(0, 3, "ls ", Some(1)),
                place(3, 1, "a", None),
                place(4, 1, "é", None),
                place(5, 1, "→", None),
                place(6, 2, "日", None),
                place(8, 2, "本", None),
                place(10, 1, "e\u{301}", None),
                place(11, 2, "ok", Some(1)),
            ]
        );
    }

    #[test]
    fn nothing_is_drawn_past_the_last_column() {
        let long = row(vec![
            run("0123456789", Attrs::default()),
            run("日", Attrs::WIDE),
            run("more", Attrs::BOLD),
        ]);
        let ends = |cols| {
            let pieces = pieces(&long, cols);
            pieces.iter().map(|p| p.col + p.width).max()
        };
        assert_eq!(ends(4), Some(4));
        assert_eq!(ends(11), Some(11), "half of a wide one");
        assert_eq!(ends(80), Some(16));
    }

    #[test]
    fn only_the_columns_in_view_are_drawn() {
        let view = |left, right| {
            let across = size(px(right - left), px(50.0));
            columns_in(
                Bounds::new(point(px(left), px(0.0)), across),
                px(-100.0),
                px(5.0),
            )
        };
        assert_eq!(view(0.0, 50.0), 20..30);
        assert_eq!(view(2.0, 51.0), 20..31, "those cut off, too");
        assert_eq!(view(-500.0, -200.0), 0..0);
        let far = row(vec![
            run("plain", Attrs::default()),
            run(&"日".repeat(200), Attrs::WIDE),
        ]);
        let drawn = pieces_in(&(20..30), &far, 405);
        let places: Vec<_> = drawn.iter().map(|p| p.col).collect();
        assert_eq!(places, [19, 21, 23, 25, 27, 29]);
        assert_eq!(pieces_in(&(3..4), &far, 405)[0].text, "plain");
    }

    #[test]
    fn ever_different_characters_are_shown_up_to_a_number() {
        let cost = Cost::default();
        let shown = |from: u32, attrs| {
            let all = (from..from + 5_000).filter_map(char::from_u32);
            let row = row(vec![run(&all.collect::<String>(), attrs)]);
            let pieces = pieces(&row, 5_000);
            pieces.iter().filter(|p| cost.affords(p)).count()
        };
        assert_eq!(shown(0x4e00, Attrs::default()), DIFFERENT);
        assert_eq!(shown(0x4e00, Attrs::default()), DIFFERENT, "the same again");
        assert_eq!(shown(0x7000, Attrs::default()), 0);
        assert_eq!(shown(0x4e00, Attrs::BOLD), 0, "drawn anew when bold");
        cost.start_over();
        assert_eq!(shown(0x7000, Attrs::default()), DIFFERENT);
    }

    #[test]
    fn a_bar_stands_for_each_word() {
        let bars = |text, attrs| {
            let row = row(vec![run("ab", Attrs::BOLD), run(text, attrs)]);
            let pieces = pieces(&row, 80);
            pieces[1..].iter().flat_map(words).collect::<Vec<_>>()
        };
        assert_eq!(bars(" cargo  test ", Attrs::default()), [(3, 5), (10, 4)]);
        assert_eq!(bars("日 本", Attrs::WIDE), [(2, 2), (6, 2)]);
        assert_eq!(bars("   ", Attrs::default()), []);
    }

    #[test]
    fn text_shrinks_to_fit_and_no_further_than_can_be_read() {
        let fit = |grid, area| fit(grid, area, 0.6, [9.0, 16.0]);
        assert_eq!(fit([80, 24], [600.0, 600.0]), 12.5);
        assert_eq!(fit([80, 24], [2000.0, 2000.0]), 16.0);
        assert_eq!(fit([300, 24], [600.0, 600.0]), 9.0, "then it scrolls");
        assert_eq!(fit([20, 50], [600.0, 600.0]), 10.0, "by its height");
        assert_eq!(fit([0, 0], [600.0, 600.0]), 16.0);
    }

    #[test]
    fn a_small_tile_shows_where_the_screen_ends() {
        let line = |text: &str| row(vec![run(text, Attrs::default())]);
        let mut screen: Vec<Row> = (0..24).map(|_| Row::default()).collect();
        assert_eq!(last_rows(&screen, None, 5), 0..5, "nothing on it yet");
        for (i, text) in ["$ make", "one", "two", "$"].into_iter().enumerate() {
            screen[i] = line(text);
        }
        assert_eq!(last_rows(&screen, Some(3), 5), 0..5, "from its top");
        assert_eq!(last_rows(&screen, Some(3), 2), 2..4, "its last two");
        assert_eq!(last_rows(&screen, None, 2), 2..4, "without a cursor too");
        assert_eq!(last_rows(&screen, Some(6), 2), 5..7, "where you write");
        screen[23] = line("status");
        assert_eq!(last_rows(&screen, Some(3), 5), 19..24);
        assert_eq!(last_rows(&screen, Some(3), 40), 0..24);
        screen[22] = line("   ");
        screen[23] = Row::default();
        assert_eq!(last_rows(&screen, Some(3), 2), 2..4, "spaces are nothing");
    }

    #[test]
    fn the_smallest_tile_has_three_lines_of_eighteen_columns_to_read() {
        // A letter of the app's font is a little wider than 0.6.
        let ([least, _], (width, height)) = (READABLE, crate::stage::SMALLEST_TERMINAL);
        let (wide, high) = (18.0 * least * 0.602, 3.0 * (least * ROW).ceil());
        let around = 2.0 * (TILE_EDGE + 1.0);
        assert!(wide <= width - around, "{wide}");
        assert!(high <= height - around - crate::stage::LABEL_ROOM, "{high}");
    }

    #[test]
    fn the_colours_programs_name_read_on_the_page_in_both_themes() {
        for dark in [false, true] {
            let theme = Theme::load(dark);
            for i in 0..=255 {
                let look = Look {
                    fg: Some(Color::Index(i)),
                    ..Look::default()
                };
                let (ink, paper) = colors(look, &theme);
                assert_eq!(paper, None);
                let got = ratio(ink.into(), theme.colors.bg.into());
                assert!(got >= 4.45, "dark {dark}, colour {i}: {got:.2}");
            }
            // Text without a colour of its own reads on whatever a program puts behind it.
            for i in 0..16 {
                let look = Look {
                    bg: Some(Color::Index(i)),
                    ..Look::default()
                };
                let (ink, paper) = colors(look, &theme);
                let got = ratio(ink.into(), paper.unwrap_or(ink).into());
                assert!(got >= 3.0, "dark {dark}, on colour {i}: {got:.2}");
            }
        }
    }

    #[test]
    fn colours_are_the_ones_every_terminal_has() {
        let hex = |i| Rgba::from(named(Color::Index(i)));
        let close = |a: Rgba, b: Rgba| (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs();
        assert!(close(hex(196), gpui::rgb(0xff0000)) < 0.01);
        assert!(close(hex(110), gpui::rgb(0x87afd7)) < 0.01);
        assert!(close(hex(255), gpui::rgb(0xeeeeee)) < 0.01);
    }

    #[test]
    fn inverse_swaps_text_and_page() {
        let theme = Theme::load(true);
        let look = Look {
            attrs: Attrs::INVERSE,
            ..Look::default()
        };
        let swapped = (theme.colors.bg, Some(theme.colors.text));
        assert_eq!(colors(look, &theme), swapped);
    }
}
