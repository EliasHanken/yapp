//! How large the tiles on the stage are: as large as they can be with all of them in the
//! room there is, so nobody in the call is cut off. What's written in them keeps its size.

use gpui::{Pixels, Size};

use crate::watching::SHARE_TILE_WIDTH;

/// Between tiles.
pub(crate) const GAP: f32 = 12.0;
/// The lines under a face: the name, and what they're doing.
pub(crate) const NAME_LINE: f32 = 18.0;
pub(crate) const CAPTION_LINE: f32 = 15.0;
/// The narrowest a face's tile gets: a short name still shows whole.
const NARROWEST: f32 = 56.0;
/// Both edges of a face's tile.
const EDGES: f32 = 2.0;

/// What's in a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holds {
    /// A share, or someone's camera.
    Picture,
    /// Someone's terminal: words, which have to stay letters.
    Terminal,
    Face,
}

/// How large every tile is, against the most it can be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TileSize {
    scale: f32,
    /// A terminal's tile, width and height.
    terminal: (f32, f32),
    /// A face's size at full scale ([`super::tile_face`]).
    face: f32,
    /// There's a line for how long their voice takes, under what they're doing.
    delay_line: bool,
}

const SCALES: [f32; 10] = [1.0, 0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.35, 0.3, 0.25];
/// The smallest a terminal's tile gets: 80 × 24, the usual size, still has letters in it
/// (`terminal_grid`). It's higher for its width than the others, as such a screen is.
pub(crate) const SMALLEST_TERMINAL: (f32, f32) = (148.0, 98.0);

impl TileSize {
    /// The largest at which `tiles`, in this order, all fit in `room`, wrapped into rows;
    /// none when they don't even at the smallest, which is [`TileSize::smallest`]. A
    /// terminal gets smaller only once nothing else can.
    pub(crate) fn fitting(room: Size<Pixels>, tiles: &[Holds], face: f32) -> Option<TileSize> {
        let terminals = [1.0, 0.9, 0.8, 0.7].map(wide_tile);
        let terminals = terminals.into_iter().chain([SMALLEST_TERMINAL]);
        let mut sizes = terminals.flat_map(|terminal| {
            SCALES.into_iter().map(move |scale| TileSize {
                scale,
                terminal,
                face,
                delay_line: false,
            })
        });
        sizes.find(|size| size.fits(room, tiles))
    }

    /// With a line for the delay under every face, where there's room to spare: it makes
    /// nothing smaller, and small tiles and a crowd go without.
    pub(crate) fn with_delay_line(self, room: Size<Pixels>, tiles: &[Holds]) -> TileSize {
        let with = TileSize {
            delay_line: true,
            ..self
        };
        let large = self.scale >= 0.9 && !self.in_a_crowd();
        match large && with.fits(room, tiles) {
            true => with,
            false => self,
        }
    }

    pub(crate) fn has_delay_line(self) -> bool {
        self.delay_line
    }

    /// Whether a camera's tile says the delay after the name: not a small one, nor in a
    /// crowd, as with the faces.
    pub(crate) fn camera_says_delay(self) -> bool {
        self.roomy() && !self.in_a_crowd()
    }

    fn in_a_crowd(self) -> bool {
        self.face < 56.0
    }

    pub(crate) fn largest(face: f32) -> TileSize {
        TileSize {
            scale: 1.0,
            terminal: wide_tile(1.0),
            face,
            delay_line: false,
        }
    }

    pub(crate) fn smallest(face: f32) -> TileSize {
        TileSize {
            scale: 0.25,
            terminal: SMALLEST_TERMINAL,
            face,
            delay_line: false,
        }
    }

    /// The tile of what it `holds`, width and height.
    pub(crate) fn around(self, holds: Holds) -> (f32, f32) {
        match holds {
            Holds::Picture => self.picture(),
            Holds::Terminal => self.terminal,
            Holds::Face => self.around_face(),
        }
    }

    fn fits(self, room: Size<Pixels>, tiles: &[Holds]) -> bool {
        let (wide, high) = (f32::from(room.width), f32::from(room.height));
        // The rows above, the row being filled: its width and height.
        let (mut above, mut row_wide, mut row_high) = (0.0, 0.0, 0.0_f32);
        for holds in tiles {
            let (w, h) = self.around(*holds);
            if w > wide {
                return false;
            }
            if row_wide > 0.0 && row_wide + GAP + w > wide {
                above += row_high + GAP;
                (row_wide, row_high) = (0.0, 0.0);
            }
            row_wide += w + if row_wide > 0.0 { GAP } else { 0.0 };
            row_high = row_high.max(h);
        }
        above + row_high <= high
    }

    /// A share's or a camera's tile, width and height.
    pub(crate) fn picture(self) -> (f32, f32) {
        wide_tile(self.scale)
    }

    /// A terminal's tile, width and height.
    pub(crate) fn terminal(self) -> (f32, f32) {
        self.terminal
    }

    /// Whether a picture this size has room for more than whose it is: its buttons.
    pub(crate) fn roomy(self) -> bool {
        self.scale >= 0.6
    }

    pub(crate) fn face(self) -> f32 {
        self.face * self.scale
    }

    /// A face's tile, width and height.
    pub(crate) fn around_face(self) -> (f32, f32) {
        let delay = match self.delay_line {
            true => CAPTION_LINE + self.between_lines(),
            false => 0.0,
        };
        let words = NAME_LINE + CAPTION_LINE + 2.0 * self.between_lines() + delay;
        let width = (self.face() + 96.0 * self.scale).max(NARROWEST);
        let height = self.face() + words + 2.0 * self.above_face() + EDGES;
        (width, height)
    }

    /// The space over a face, and under its words.
    pub(crate) fn above_face(self) -> f32 {
        16.0 * self.scale
    }

    pub(crate) fn between_lines(self) -> f32 {
        8.0 * self.scale
    }
}

fn wide_tile(scale: f32) -> (f32, f32) {
    let width = SHARE_TILE_WIDTH * scale;
    (width, width * 9.0 / 16.0)
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    use super::*;

    const A_SHARE_AND_TWO: [Holds; 3] = [Holds::Picture, Holds::Face, Holds::Face];

    fn fitting(wide: f32, high: f32, tiles: &[Holds]) -> Option<TileSize> {
        TileSize::fitting(size(px(wide), px(high)), tiles, 88.0)
    }

    #[test]
    fn with_room_theyre_as_large_as_they_get() {
        let size = fitting(900.0, 300.0, &A_SHARE_AND_TWO).expect("room");
        assert_eq!(size.picture(), (256.0, 144.0));
        assert_eq!(size.face(), 88.0);
    }

    #[test]
    fn with_less_theyre_smaller_until_all_are_in() {
        let mut last = f32::MAX;
        for high in [300.0, 170.0, 130.0, 100.0] {
            let size = fitting(500.0, high, &A_SHARE_AND_TWO).expect("all in");
            assert!(size.around_face().1 <= high);
            assert!(size.face() <= last);
            last = size.face();
        }
    }

    #[test]
    fn a_terminal_gets_smaller_last_and_stays_letters() {
        let tiles = [Holds::Picture, Holds::Terminal, Holds::Face, Holds::Face];
        let size = fitting(560.0, 230.0, &tiles).expect("all in");
        assert_eq!(size.terminal(), (256.0, 144.0));
        assert!(size.picture() < (256.0, 144.0));
        let size = fitting(400.0, 180.0, &tiles).expect("all in");
        assert!(size.terminal() < (256.0, 144.0), "{size:?}");
        assert_eq!(size.picture(), TileSize::smallest(88.0).picture());
        assert_eq!(fitting(140.0, 400.0, &tiles), None, "wider than that");
    }

    #[test]
    fn rows_count_with_the_space_between_them() {
        let one = TileSize::largest(88.0).around_face();
        let two_rows = 2.0 * one.1 + GAP;
        let tiles = [Holds::Face; 2];
        assert_eq!(
            fitting(one.0, two_rows, &tiles).map(TileSize::face),
            Some(88.0)
        );
        assert!(fitting(one.0, two_rows - 1.0, &tiles).map(TileSize::face) < Some(88.0));
    }

    #[test]
    fn a_line_for_the_delay_makes_nothing_smaller() {
        let tiles = [Holds::Face; 2];
        let with_line = |high: f32, face: f32| {
            let room = size(px(500.0), px(high));
            let before = TileSize::fitting(room, &tiles, face).expect("room");
            let after = before.with_delay_line(room, &tiles);
            assert_eq!(after.face(), before.face());
            assert_eq!(after.around_face().0, before.around_face().0);
            assert!(after.around_face().1 <= high);
            after.has_delay_line()
        };
        let whole = TileSize::largest(88.0).around_face().1;
        assert!(with_line(300.0, 88.0));
        assert!(!with_line(whole, 88.0), "just room for the tile itself");
        assert!(!with_line(100.0, 88.0), "small ones");
        assert!(!with_line(300.0, 44.0), "a crowd's");
    }

    #[test]
    fn a_crowd_in_a_corner_doesnt_fit_at_all() {
        assert_eq!(fitting(200.0, 100.0, &[Holds::Face; 40]), None);
    }
}
