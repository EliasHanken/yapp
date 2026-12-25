//! Turning a decoded picture the way its file says it's shown: phones film on their side.
//! It's done here, for every system the same, on the pictures as they were encoded.

use yapp_video_file::Turn;

/// The side of the squares it goes by, in pixels: what's near in one picture is far apart in
/// the other, and the processor has only so much of either at hand.
const TILE: usize = 16;

/// Rows of pixels in memory, each `row` bytes after the one before.
pub(super) struct Rows<T> {
    pub(super) bytes: T,
    pub(super) row: usize,
}

/// Writes the picture in `from`, whose pixels have `N` bytes each, to `to` as `turn` says.
/// It's `width` by `height` there. `None` if one of them holds less than that.
pub(super) fn turned<const N: usize>(
    from: &Rows<&[u8]>,
    to: &mut Rows<&mut [u8]>,
    (width, height): (usize, usize),
    turn: Turn,
) -> Option<()> {
    let (wide, high) = match turn.on_its_side {
        true => (height, width),
        false => (width, height),
    };
    // A row's end, and the last one's.
    let holds = |length: usize, row: usize, wide: usize, high: usize| {
        let line = wide.checked_mul(N)?;
        let last = high.checked_sub(1)?.checked_mul(row)?;
        (line <= row && last.checked_add(line)? <= length).then_some(())
    };
    holds(from.bytes.len(), from.row, wide, high)?;
    holds(to.bytes.len(), to.row, width, height)?;
    let mut tile = [[[0; N]; TILE]; TILE];
    for top in (0..height).step_by(TILE) {
        let rows = TILE.min(height - top);
        for left in (0..width).step_by(TILE) {
            let columns = TILE.min(width - left);
            // Where the tile is in the old picture.
            let x = if turn.right_to_left {
                width - left - columns
            } else {
                left
            };
            let y = if turn.upside_down {
                height - top - rows
            } else {
                top
            };
            let (x, y, across, down) = match turn.on_its_side {
                true => (y, x, rows, columns),
                false => (x, y, columns, rows),
            };
            for (n, line) in tile[..down].iter_mut().enumerate() {
                let at = (y + n) * from.row + x * N;
                read(line, &from.bytes[at..at + across * N]);
            }
            if turn.on_its_side {
                tile = on_its_side(tile);
            }
            if turn.right_to_left {
                for line in &mut tile {
                    match columns {
                        TILE => line.reverse(),
                        few => line[..few].reverse(),
                    }
                }
            }
            if turn.upside_down {
                tile[..rows].reverse();
            }
            for (n, line) in tile[..rows].iter().enumerate() {
                let at = (top + n) * to.row + left * N;
                let (pixels, _) = to.bytes[at..at + columns * N].as_chunks_mut();
                match pixels.as_mut_array() {
                    Some(whole) => *whole = *line,
                    None => pixels.copy_from_slice(&line[..columns]),
                }
            }
        }
    }
    Some(())
}

/// Rows made columns. Each round deals the rows of one half between those of the other, which
/// the processor does with many pixels at once: twice as fast as one by one.
fn on_its_side<const N: usize>(mut tile: [[[u8; N]; TILE]; TILE]) -> [[[u8; N]; TILE]; TILE] {
    const HALF: usize = TILE / 2;
    for _ in 0..TILE.ilog2() {
        let mut dealt = [[[0; N]; TILE]; TILE];
        for (y, two) in dealt.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let (a, b) = (&tile[y], &tile[y + HALF]);
            for x in 0..HALF {
                two[0][2 * x] = a[x];
                two[0][2 * x + 1] = b[x];
                two[1][2 * x] = a[x + HALF];
                two[1][2 * x + 1] = b[x + HALF];
            }
        }
        tile = dealt;
    }
    tile
}

fn read<const N: usize>(line: &mut [[u8; N]; TILE], bytes: &[u8]) {
    let (pixels, _) = bytes.as_chunks();
    match pixels.as_array() {
        Some(whole) => *line = *whole,
        None => line[..pixels.len()].copy_from_slice(pixels),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPRIGHT: Turn = Turn {
        on_its_side: false,
        right_to_left: false,
        upside_down: false,
    };
    /// To the right, as from a phone held upright, then the other two.
    const QUARTER: Turn = Turn {
        on_its_side: true,
        right_to_left: true,
        upside_down: false,
    };
    const HALF: Turn = Turn {
        on_its_side: false,
        right_to_left: true,
        upside_down: true,
    };
    const THREE_QUARTERS: Turn = Turn {
        on_its_side: true,
        right_to_left: false,
        upside_down: true,
    };

    /// `picture`, `width` pixels wide, turned. There's something after each row, in both.
    fn turn_it<const N: usize>(picture: &[[u8; N]], width: usize, turn: Turn) -> Vec<[u8; N]> {
        let height = picture.len() / width;
        let mut from = Vec::new();
        for row in picture.chunks(width) {
            from.extend(row.as_flattened());
            from.extend([0xEE; 3]);
        }
        let from = Rows {
            bytes: &from[..from.len() - 3],
            row: width * N + 3,
        };
        let size = match turn.on_its_side {
            true => (height, width),
            false => (width, height),
        };
        let row = size.0 * N + 5;
        let mut out = vec![0xDD; row * size.1];
        let mut to = Rows {
            bytes: &mut out[..],
            row,
        };
        turned::<N>(&from, &mut to, size, turn).expect("turned");
        let mut whole = Vec::new();
        for row in out.chunks(row) {
            let (pixels, after) = row.split_at(size.0 * N);
            assert_eq!(after, [0xDD; 5], "what's between its rows isn't touched");
            whole.extend_from_slice(pixels.as_chunks().0);
        }
        whole
    }

    /// 1 2 3 above 4 5 6, so a mirrored one is never the same.
    #[test]
    fn a_picture_is_turned_and_not_mirrored() {
        fn all<const N: usize>() {
            let picture: [[u8; N]; 6] = std::array::from_fn(|n| [n as u8 + 1; N]);
            let shown = |turn| turn_it(&picture, 3, turn).iter().map(|p| p[0]).collect();
            let shown: [Vec<u8>; 4] = [UPRIGHT, QUARTER, HALF, THREE_QUARTERS].map(shown);
            assert_eq!(shown[0], [1, 2, 3, 4, 5, 6]);
            assert_eq!(shown[1], [4, 1, 5, 2, 6, 3]);
            assert_eq!(shown[2], [6, 5, 4, 3, 2, 1]);
            assert_eq!(shown[3], [3, 6, 2, 5, 1, 4]);
        }
        // Light, colours for two by two pixels, and all of a pixel at once.
        all::<1>();
        all::<2>();
        all::<4>();
    }

    #[test]
    fn a_mirrored_picture_is_mirrored() {
        let picture = [[1], [2], [3], [4], [5], [6]];
        let shown = |on_its_side, right_to_left, upside_down| {
            let turn = Turn {
                on_its_side,
                right_to_left,
                upside_down,
            };
            turn_it(&picture, 3, turn).as_flattened().to_vec()
        };
        assert_eq!(shown(false, true, false), [3, 2, 1, 6, 5, 4]);
        assert_eq!(shown(false, false, true), [4, 5, 6, 1, 2, 3]);
        assert_eq!(shown(true, false, false), [1, 4, 2, 5, 3, 6]);
        assert_eq!(shown(true, true, true), [6, 3, 5, 2, 4, 1]);
    }

    /// Four quarters are the picture itself, whatever doesn't fit its blocks.
    #[test]
    fn odd_sizes_lose_nothing() {
        for (width, height) in [(1, 1), (1, 7), (33, 5), (67, 31), (64, 65)] {
            let picture: Vec<[u8; 2]> = (0..width * height)
                .map(|n| (n as u16 + 1).to_le_bytes())
                .collect();
            let once = turn_it(&picture, width, QUARTER);
            // The first row is the last column from the top.
            let column: Vec<_> = once.iter().skip(height - 1).step_by(height).collect();
            assert_eq!(column, picture[..width].iter().collect::<Vec<_>>());
            let twice = turn_it(&once, height, QUARTER);
            assert_eq!(twice, turn_it(&picture, width, HALF));
            assert_eq!(turn_it(&twice, width, HALF), picture);
            assert_eq!(turn_it(&once, height, THREE_QUARTERS), picture);
        }
    }

    #[test]
    fn nothing_is_read_or_written_beyond_a_picture() {
        let try_it = |from: usize, from_row, to: usize, to_row, size| {
            let (from, mut to) = (vec![0; from], vec![0; to]);
            let from = Rows {
                bytes: &from[..],
                row: from_row,
            };
            let mut to = Rows {
                bytes: &mut to[..],
                row: to_row,
            };
            turned::<2>(&from, &mut to, size, QUARTER)
        };
        // Four by three from three by four.
        assert_eq!(try_it(24, 6, 24, 8, (4, 3)), Some(()));
        assert_eq!(try_it(23, 6, 24, 8, (4, 3)), None);
        assert_eq!(try_it(24, 6, 23, 8, (4, 3)), None);
        assert_eq!(try_it(24, 5, 24, 8, (4, 3)), None);
        assert_eq!(try_it(24, 6, 24, 7, (4, 3)), None);
        assert_eq!(try_it(24, 6, 24, 8, (4, 0)), None);
        assert_eq!(try_it(24, 6, 24, 8, (4, usize::MAX)), None);
    }
}
