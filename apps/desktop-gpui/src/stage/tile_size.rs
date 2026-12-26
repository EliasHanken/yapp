//! Where the tiles on the stage stand, and how large they are: one rule for every tile,
//! whatever is in it. Every number of columns is tried, and the one that shows the most
//! picture wins, so the tiles grow with the room there is. What's written in a tile keeps
//! its size, and a small tile shows less of it ([`Detail`]).

use gpui::{Pixels, Size};

use super::arrange::Spot;

/// A cell is never wider for its height than a camera's picture, and never higher than 4:3.
const WIDEST: f32 = 16.0 / 9.0;
const HIGHEST: f32 = 4.0 / 3.0;
/// Between tiles, and on a stage with little room.
const GAP: f32 = 10.0;
const SMALL_GAP: f32 = 6.0;
/// What the columns in use count for more, so nothing flips back and forth at a border.
const STAYING: f32 = 1.06;
/// The smallest a cell gets with everyone in view. A crowd that would need smaller ones
/// keeps cells of about this size and scrolls.
const SMALLEST: (f32, f32) = (24.0, 18.0);
/// The smallest a terminal's tile shows its screen at: three lines of eighteen columns that
/// can be read (`terminal_grid`), clear of the tile's label. Smaller, it shows its sign.
pub(crate) const SMALLEST_TERMINAL: (f32, f32) = (110.0, 70.0);

/// The shortest the stage gets: a row of tiles and its controls.
pub(crate) const STAGE_MIN: f32 = 180.0;
/// How much of the window's height the stage takes until you drag its edge.
pub(crate) const STAGE_SHARE: f32 = 0.62;
/// The least and the most of the window's height it can be dragged to.
const SHARES: (f32, f32) = (0.2, 0.9);

/// The share of a window `window` high that a stage dragged to `wanted` takes.
pub(crate) fn stage_share(wanted: f32, window: f32) -> f32 {
    (wanted / window.max(1.0)).clamp(SHARES.0, SHARES.1)
}

/// The stage's height at `share` of a window `window` high. The chat under it keeps
/// [`chat_floor`], which the shell sees to: this is only what it asks for.
pub(crate) fn stage_height(share: f32, window: f32) -> f32 {
    (share.clamp(SHARES.0, SHARES.1) * window).max(STAGE_MIN)
}

/// The least the chat under the stage keeps in a window `window` high: room to read the
/// last message and write one.
pub(crate) fn chat_floor(window: f32) -> f32 {
    match window < 464.0 {
        true => 150.0,
        false => 190.0,
    }
}

/// One tile: as wide and high as its cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TileSize {
    pub width: f32,
    pub height: f32,
}

/// What a tile has room for beside its face or picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Detail {
    /// One sign.
    Sign,
    /// Its label, and one button.
    Label,
    /// Every button too.
    All,
}

impl TileSize {
    pub(crate) fn detail(self) -> Detail {
        match (self.width, self.height) {
            (w, h) if w < 96.0 || h < 54.0 => Detail::Sign,
            (w, h) if w < 210.0 || h < 118.0 => Detail::Label,
            _ => Detail::All,
        }
    }

    /// Whether there's room for more than whose it is: its buttons, and how the
    /// connection is.
    pub(crate) fn roomy(self) -> bool {
        self.detail() == Detail::All
    }

    /// Whether a short line fits under a small sign, clear of the label.
    pub(crate) fn has_a_line(self) -> bool {
        self.width >= 160.0 && self.height >= 84.0
    }

    /// How big a face is in it: most of a tile that shows nothing else, less beside a label.
    pub(crate) fn face(self) -> f32 {
        let share = match self.detail() {
            Detail::Sign => 0.62,
            Detail::Label | Detail::All => 0.44,
        };
        let short = self.width.min(self.height);
        (short * share).clamp(12.0, 150.0).min(short - 4.0)
    }

    /// Whether a terminal's screen can be read in it.
    pub(crate) fn shows_a_terminal(self) -> bool {
        self.width >= SMALLEST_TERMINAL.0 && self.height >= SMALLEST_TERMINAL.1
    }
}

/// Where each of a number of tiles stands in the room there is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Grid {
    places: Places,
    columns: usize,
    cell: TileSize,
    gap: f32,
    /// The first cell's left and top.
    origin: (f32, f32),
    /// All of them are in the room. Otherwise they go on below it.
    fits: bool,
}

/// Which cells the tiles take: one each, or two by two for a bigger one. Each takes the
/// first place it has room in, so what comes after a bigger one closes the gap beside it.
#[derive(Clone, Debug, PartialEq)]
struct Places {
    /// The row and column each begins in, and how many it takes both ways.
    at: Vec<(usize, usize, usize)>,
    /// How many cells of each row are taken, and whether a bigger one is among them.
    rows: Vec<(usize, bool)>,
}

/// All of them bigger is no different from none.
fn all_the_same(bigger: &[bool]) -> bool {
    let mut others = bigger.iter();
    let first = others.next();
    others.all(|bigger| Some(bigger) == first)
}

impl Places {
    fn of(bigger: &[bool], columns: usize) -> Places {
        // In one column there's no room for two.
        let same = columns < 2 || all_the_same(bigger);
        let mut taken: Vec<Vec<bool>> = Vec::new();
        let mut rows: Vec<(usize, bool)> = Vec::new();
        // The rows before this one are full.
        let mut from = 0;
        let mut at = Vec::with_capacity(bigger.len());
        for bigger in bigger {
            let span = if *bigger && !same { 2 } else { 1 };
            let free = |row: usize, column: usize| {
                (row..row + span).all(|row| {
                    let row = taken.get(row);
                    row.is_none_or(|row| !row[column..column + span].contains(&true))
                })
            };
            let (row, column) = (from..)
                .find_map(|row| {
                    let mut columns = 0..=columns - span;
                    columns.find(|column| free(row, *column)).map(|c| (row, c))
                })
                .expect("a row under all others is free");
            if taken.len() < row + span {
                taken.resize(row + span, vec![false; columns]);
                rows.resize(row + span, (0, false));
            }
            for row in row..row + span {
                taken[row][column..column + span].fill(true);
                rows[row].0 += span;
                rows[row].1 |= span > 1;
            }
            while rows.get(from).is_some_and(|(taken, _)| *taken == columns) {
                from += 1;
            }
            at.push((row, column, span));
        }
        Places { at, rows }
    }
}

impl Grid {
    /// A tile for each of `bigger`, which says if it's bigger than the others, in `room`, as
    /// large as they all fit. `was` is how many columns they stood in last, which stay
    /// unless others are clearly better.
    pub(crate) fn fitting(room: Size<Pixels>, bigger: &[bool], was: Option<usize>) -> Grid {
        let (wide, high) = (f32::from(room.width), f32::from(room.height));
        let gap = gap_in(wide, high);
        // A bigger one takes four cells, two of them side by side.
        let same = all_the_same(bigger);
        let larger = bigger.iter().filter(|bigger| **bigger && !same).count();
        let (most, cells) = (bigger.len() + larger, bigger.len() + 3 * larger);
        let least = if same { 1 } else { 2 };
        let best = (least..=most.max(1))
            .filter_map(|columns| {
                // As few rows as there can be: where that doesn't fit, nothing does.
                let rows = cells.max(1).div_ceil(columns);
                let mut cell = cell_in(wide, high, gap, rows, columns)?;
                if !same {
                    let rows = Places::of(bigger, columns).rows.len();
                    cell = cell_in(wide, high, gap, rows, columns)?;
                }
                let staying = match was == Some(columns) {
                    true => STAYING,
                    false => 1.0,
                };
                Some((score(cell) * staying, columns, cell))
            })
            // The fewest columns of those that are as good.
            .fold(
                None,
                |best: Option<(f32, usize, TileSize)>, next| match best {
                    Some(best) if best.0 >= next.0 => Some(best),
                    _ => Some(next),
                },
            );
        match best {
            Some((_, columns, cell)) => {
                let places = Places::of(bigger, columns);
                let rows = places.rows.len().max(1) as f32;
                let across = columns as f32 * cell.width + (columns as f32 - 1.0) * gap;
                let down = rows * cell.height + (rows - 1.0) * gap;
                Grid {
                    places,
                    columns,
                    cell,
                    gap,
                    origin: ((wide - across) / 2.0, (high - down) / 2.0),
                    fits: true,
                }
            }
            None => Grid::scrolling(wide, gap, bigger),
        }
    }

    /// A crowd in cells of the smallest size, from the top: centred, its first row would
    /// be out of reach.
    fn scrolling(wide: f32, gap: f32, bigger: &[bool]) -> Grid {
        let columns = (((wide + gap) / (SMALLEST.0 + gap)).floor() as usize).max(1);
        let width = ((wide - (columns as f32 - 1.0) * gap) / columns as f32).max(SMALLEST.0);
        Grid {
            places: Places::of(bigger, columns),
            columns,
            cell: TileSize {
                width,
                height: width / HIGHEST,
            },
            gap,
            origin: (0.0, 0.0),
            fits: false,
        }
    }

    pub(crate) fn columns(&self) -> usize {
        self.columns
    }

    /// One cell: a tile that isn't bigger.
    pub(crate) fn cell(&self) -> TileSize {
        self.cell
    }

    fn spanning(&self, cells: usize) -> TileSize {
        let cells = cells as f32;
        TileSize {
            width: cells * self.cell.width + (cells - 1.0) * self.gap,
            height: cells * self.cell.height + (cells - 1.0) * self.gap,
        }
    }

    /// Where the `nth` tile stands, and how large it is.
    pub(crate) fn spot(&self, nth: usize) -> Spot {
        let (left, top) = self.place(nth);
        let size = self.size(nth);
        Spot { left, top, size }
    }

    pub(crate) fn size(&self, nth: usize) -> TileSize {
        self.spanning(self.places.at[nth].2)
    }

    pub(crate) fn fits(&self) -> bool {
        self.fits
    }

    /// How high all its rows are together.
    pub(crate) fn height(&self) -> f32 {
        let rows = self.places.rows.len().max(1) as f32;
        rows * self.cell.height + (rows - 1.0) * self.gap
    }

    /// The left and top of the `nth` tile. A row that isn't full stands in the middle, as
    /// the last, unless a bigger one is in it.
    pub(crate) fn place(&self, nth: usize) -> (f32, f32) {
        let (row, column, _) = self.places.at[nth];
        let step = self.cell.width + self.gap;
        let pushed = match self.places.rows[row] {
            (_, true) => 0.0,
            (taken, false) => (self.columns - taken) as f32 * step / 2.0,
        };
        (
            self.origin.0 + column as f32 * step + pushed,
            self.origin.1 + row as f32 * (self.cell.height + self.gap),
        )
    }
}

fn gap_in(wide: f32, high: f32) -> f32 {
    match wide < 420.0 || high < 160.0 {
        true => SMALL_GAP,
        false => GAP,
    }
}

/// A cell of `rows` and `columns`: as wide and high as fits, its shape kept between
/// 4:3 and 16:9. None where it would be too small to show anyone.
fn cell_in(wide: f32, high: f32, gap: f32, rows: usize, columns: usize) -> Option<TileSize> {
    let (rows, columns) = (rows as f32, columns as f32);
    let mut width = (wide - (columns - 1.0) * gap) / columns;
    let mut height = (high - (rows - 1.0) * gap) / rows;
    // Before its shape is looked at: with too many rows there's no height left at all.
    if width < SMALLEST.0 || height < SMALLEST.1 {
        return None;
    }
    if width / height > WIDEST {
        width = height * WIDEST;
    } else if width / height < HIGHEST {
        height = width / HIGHEST;
    }
    (width >= SMALLEST.0 && height >= SMALLEST.1).then_some(TileSize { width, height })
}

/// How good a cell is: its own area, and more so that of a camera's picture in it.
fn score(cell: TileSize) -> f32 {
    let picture = cell.width.min(cell.height * WIDEST);
    0.4 * cell.width * cell.height + 0.6 * picture * picture / WIDEST
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    use super::*;

    fn grid(wide: f32, high: f32, count: usize) -> Grid {
        Grid::fitting(size(px(wide), px(high)), &vec![false; count], None)
    }

    fn cell(wide: f32, high: f32, count: usize) -> (f32, f32) {
        let cell = grid(wide, high, count).cell();
        (cell.width.round(), cell.height.round())
    }

    #[test]
    fn tiles_grow_with_the_room_there_is() {
        // The plan's own sizes: a laptop with the chat below, and a big screen.
        assert_eq!(cell(876.0, 360.0, 4), (311.0, 175.0));
        assert_eq!(cell(876.0, 360.0, 10), (201.0, 113.0));
        assert_eq!(cell(2236.0, 1100.0, 4), (969.0, 545.0));
        assert_eq!(cell(2236.0, 1100.0, 25), (377.0, 212.0));
        assert_eq!(cell(1100.0, 640.0, 4), (545.0, 315.0));
        // One alone fills what it can, in a shape between 4:3 and 16:9.
        assert_eq!(cell(876.0, 360.0, 1), (640.0, 360.0));
        assert_eq!(cell(300.0, 600.0, 1), (300.0, 225.0));
    }

    #[test]
    fn everyone_is_in_the_room_and_nobody_on_anybody() {
        for (wide, high) in [(252.0, 146.0), (876.0, 360.0), (2236.0, 1100.0)] {
            for count in [1, 2, 4, 9, 25] {
                let grid = grid(wide, high, count);
                assert!(grid.fits(), "{count} in {wide} × {high}");
                let TileSize { width, height } = grid.cell();
                let places: Vec<(f32, f32)> = (0..count).map(|nth| grid.place(nth)).collect();
                for (nth, (x, y)) in places.iter().enumerate() {
                    let at = format!("{nth} of {count} in {wide} × {high}: {x}, {y}");
                    assert!(*x >= -0.01 && x + width <= wide + 0.01, "{at}");
                    assert!(*y >= -0.01 && y + height <= high + 0.01, "{at}");
                    for (other, (ox, oy)) in places.iter().enumerate().skip(nth + 1) {
                        let apart = (x - ox).abs() >= width || (y - oy).abs() >= height;
                        assert!(apart, "{at} is on {other}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_last_row_stands_in_the_middle() {
        let grid = grid(900.0, 400.0, 5);
        assert_eq!(grid.columns(), 3);
        let (first, fourth, fifth) = (grid.place(0), grid.place(3), grid.place(4));
        let step = grid.cell().width + GAP;
        assert_eq!(fourth.0, first.0 + step / 2.0, "two under three");
        assert!((fifth.0 - fourth.0 - step).abs() < 0.01);
        assert!(fourth.1 > first.1);
    }

    /// Every way to have some of `count` bigger.
    fn some_bigger(count: usize) -> impl Iterator<Item = Vec<bool>> {
        (0..1_u32 << count).map(move |bits| (0..count).map(|nth| bits & (1 << nth) != 0).collect())
    }

    #[test]
    fn a_bigger_one_takes_two_by_two_and_the_others_close_up_round_it() {
        let grid = Grid::fitting(
            size(px(900.0), px(400.0)),
            &[false, true, false, false],
            None,
        );
        let (small, big) = (grid.size(0), grid.size(1));
        assert_eq!(small, grid.cell());
        assert_eq!(big.width, 2.0 * small.width + GAP);
        assert_eq!(big.height, 2.0 * small.height + GAP);
        // It stands beside the first, and the last goes under the first.
        assert_eq!(grid.place(0).1, grid.place(1).1);
        assert!(grid.place(1).0 > grid.place(0).0);
        assert_eq!(grid.place(3).0, grid.place(0).0);
        assert!(grid.place(3).1 > grid.place(0).1);
    }

    #[test]
    fn with_bigger_ones_all_are_in_the_room_and_nobody_on_anybody() {
        for (wide, high) in [(252.0, 146.0), (876.0, 360.0), (500.0, 900.0)] {
            for count in 1..=6 {
                for bigger in some_bigger(count) {
                    let grid = Grid::fitting(size(px(wide), px(high)), &bigger, None);
                    let tiles: Vec<_> = (0..count)
                        .map(|nth| (grid.place(nth), grid.size(nth)))
                        .collect();
                    for (nth, ((x, y), is)) in tiles.iter().enumerate() {
                        let at = format!("{nth} of {bigger:?} in {wide} × {high}");
                        assert!(*x >= -0.01 && x + is.width <= wide + 0.01, "{at}");
                        assert!(*y >= -0.01 && y + is.height <= high + 0.01, "{at}");
                        for ((ox, oy), other) in &tiles[nth + 1..] {
                            let apart = x + is.width <= *ox
                                || ox + other.width <= *x
                                || y + is.height <= *oy
                                || oy + other.height <= *y;
                            assert!(apart, "{at}");
                        }
                    }
                    let one = |want| (0..count).find(|nth| bigger[*nth] == want);
                    if let (Some(big), Some(small)) = (one(true), one(false)) {
                        assert!(grid.size(big).width > 2.0 * grid.size(small).width);
                    }
                }
            }
        }
    }

    #[test]
    fn all_of_them_bigger_is_all_the_same() {
        let room = size(px(876.0), px(360.0));
        for count in [1, 2, 5] {
            let bigger = Grid::fitting(room, &vec![true; count], None);
            let same = Grid::fitting(room, &vec![false; count], None);
            assert_eq!(bigger.cell(), same.cell());
            assert_eq!(bigger.size(0), same.size(0));
        }
    }

    #[test]
    fn the_columns_stay_unless_others_are_clearly_better() {
        // Between two and three columns for six: a little wider, and three win.
        let room = |wide| size(px(wide), px(400.0));
        let columns = |wide, was| Grid::fitting(room(wide), &[false; 6], was).columns();
        let turns = (400..900)
            .map(|wide| wide as f32)
            .find(|wide| columns(*wide, None) == 3)
            .expect("three columns at some width");
        assert_eq!(columns(turns - 1.0, None), 2);
        assert_eq!(columns(turns, Some(2)), 2, "at the border it stays");
        assert_eq!(columns(turns - 1.0, Some(3)), 3, "either way");
        assert_eq!(columns(turns + 80.0, Some(2)), 3, "clearly better");
    }

    #[test]
    fn a_small_stage_has_less_between_its_tiles() {
        assert_eq!(gap_in(876.0, 360.0), GAP);
        assert_eq!(gap_in(400.0, 360.0), SMALL_GAP, "narrow");
        assert_eq!(gap_in(876.0, 150.0), SMALL_GAP, "low");
        let grid = grid(876.0, 360.0, 2);
        let between = grid.place(1).0 - grid.place(0).0 - grid.cell().width;
        assert_eq!(between.round(), GAP);
    }

    #[test]
    fn a_crowd_that_doesnt_fit_keeps_its_size_and_goes_on_below() {
        let grid = grid(252.0, 146.0, 200);
        assert!(!grid.fits());
        assert!(grid.cell().width >= SMALLEST.0);
        assert_eq!(grid.place(0), (0.0, 0.0), "from the top");
        assert!(grid.height() > 146.0);
        let last = grid.place(199);
        assert!(last.1 + grid.cell().height <= grid.height() + 0.01);
    }

    #[test]
    fn a_small_tile_shows_less() {
        let tile = |width, height| TileSize { width, height };
        assert_eq!(tile(80.0, 60.0).detail(), Detail::Sign);
        assert_eq!(tile(120.0, 50.0).detail(), Detail::Sign);
        assert_eq!(tile(200.0, 113.0).detail(), Detail::Label);
        assert_eq!(tile(311.0, 175.0).detail(), Detail::All);
        assert!(tile(311.0, 175.0).roomy() && !tile(200.0, 113.0).roomy());
        // A face is most of a tile that shows nothing else, and never as high as its tile.
        assert!(tile(80.0, 60.0).face() > 30.0);
        assert!(tile(24.0, 18.0).face() < 18.0);
        assert_eq!(tile(969.0, 545.0).face(), 150.0);
        assert!(tile(117.0, 83.0).shows_a_terminal(), "one of 25");
        assert!(
            !tile(100.0, 90.0).shows_a_terminal(),
            "too narrow for words"
        );
        assert!(
            !tile(120.0, 66.0).shows_a_terminal(),
            "too low for three lines"
        );
    }

    #[test]
    fn the_stage_takes_a_share_of_the_window() {
        assert_eq!(stage_height(0.5, 1000.0), 500.0);
        assert_eq!(
            stage_height(0.5, 300.0),
            STAGE_MIN,
            "never shorter than that"
        );
        assert_eq!(stage_height(2.0, 1000.0), 900.0, "nor all of the window");
        // Dragged, it's kept as a share, so it fits the next window too.
        let share = stage_share(380.0, 760.0);
        assert_eq!(share, 0.5);
        assert_eq!(stage_height(share, 1440.0), 720.0);
        assert_eq!(stage_share(10.0, 760.0), 0.2);
        assert_eq!(stage_share(900.0, 760.0), 0.9);
        assert_eq!((chat_floor(400.0), chat_floor(760.0)), (150.0, 190.0));
    }
}
