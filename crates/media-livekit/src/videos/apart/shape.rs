//! Making of what a decoder gives what is shown and heard. Sums only: they're tested on
//! every system, though only Windows needs them.

#[cfg(any(test, windows))]
use std::time::Duration;

/// A pixel is blue, green, red and one that isn't used.
pub(crate) const PIXEL: usize = 4;

/// The shape a pixel has in a picture of the size `wanted` that shows what one of `size` does
/// whose pixels are shaped like `pixels`: width to height.
#[cfg(any(test, windows))]
pub(crate) fn pixel_shape(size: (u32, u32), pixels: (u32, u32), wanted: (u32, u32)) -> (u32, u32) {
    let times =
        |a: u32, b: u32, c: u32| u128::from(a.max(1)) * u128::from(b.max(1)) * u128::from(c.max(1));
    let (mut wide, mut high) = (
        times(size.0, pixels.0, wanted.1),
        times(size.1, pixels.1, wanted.0),
    );
    let (mut a, mut b) = (wide, high);
    while b > 0 {
        (a, b) = (b, a % b);
    }
    (wide, high) = (wide / a, high / a);
    // Near enough, where they're still too large to be said.
    while wide.max(high) > u32::MAX.into() {
        (wide, high) = (wide >> 1, high >> 1);
    }
    (wide.max(1) as u32, high.max(1) as u32)
}

/// The picture in `bytes`, its topmost row first; `None` if they're too few for one.
#[cfg(any(test, windows))]
pub(crate) fn top_down(bytes: &[u8], width: u32, height: u32, bottom_up: bool) -> Option<Vec<u8>> {
    let row = width as usize * PIXEL;
    let picture = bytes.get(..row * height as usize)?;
    Some(match bottom_up {
        true => picture.rchunks_exact(row).flatten().copied().collect(),
        false => picture.to_vec(),
    })
}

/// Media Foundation counts time in these: how many nanoseconds one is.
#[cfg(windows)]
pub(crate) const TICK: u128 = 100;

/// `ticks` as a time from the beginning on.
#[cfg(any(test, windows))]
pub(crate) fn since_start(ticks: i64) -> Duration {
    let ticks = u64::try_from(ticks).unwrap_or(0);
    Duration::from_micros(ticks / 10) + Duration::from_nanos(ticks % 10 * 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_shape_in_another_size() {
        assert_eq!(pixel_shape((1920, 1080), (1, 1), (960, 540)), (1, 1));
        // Rounded to an even side it's a little wider than it was.
        assert_eq!(pixel_shape((100, 75), (1, 1), (100, 76)), (76, 75));
        // Pixels twice as wide as high, shown at the size they're meant to have.
        assert_eq!(pixel_shape((720, 576), (2, 1), (1440, 576)), (1, 1));
        assert_eq!(pixel_shape((0, 0), (0, 0), (2, 2)), (1, 1));
        let huge = pixel_shape((u32::MAX, 3), (u32::MAX - 1, 1), (2, 4096));
        assert!(huge.0 > 0 && huge.1 > 0);
    }

    #[test]
    fn the_topmost_row_comes_first() {
        let two = [[1; 8], [2; 8]].concat();
        assert_eq!(top_down(&two, 2, 2, false), Some(two.clone()));
        assert_eq!(top_down(&two, 2, 2, true), Some([[2; 8], [1; 8]].concat()));
        // Some are longer than their picture, and none may be shorter.
        assert_eq!(top_down(&two, 2, 1, false), Some(vec![1; 8]));
        assert_eq!(top_down(&two, 2, 3, true), None);
    }

    #[test]
    fn ticks_are_times() {
        let nanos = Duration::from_nanos;
        assert_eq!(since_start(12_345_678), nanos(1_234_567_800));
        assert_eq!(since_start(-1), Duration::ZERO);
    }
}
