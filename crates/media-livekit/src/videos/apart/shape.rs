//! Making of what a decoder gives what is shown and heard. Sums only: they're tested on
//! every system, though only Windows needs them.

#[cfg(any(test, windows))]
use std::time::Duration;

#[cfg(any(test, windows))]
use crate::videos::Sound;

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
#[cfg(any(test, windows))]
pub(crate) const TICK: u128 = 100;

/// `ticks` as a time in the video; `None` before its beginning.
#[cfg(any(test, windows))]
pub(crate) fn since_start(ticks: i64) -> Option<Duration> {
    let ticks = u64::try_from(ticks).ok()?;
    Some(Duration::from_micros(ticks / 10) + Duration::from_nanos(ticks % 10 * 100))
}

/// What's left from `from` on of `samples` at `rate`, whose first is due at `ticks`. That can be
/// before the beginning: what an encoder needs to get going, which isn't to be heard.
#[cfg(any(test, windows))]
pub(crate) fn heard(ticks: i64, mut samples: Vec<f32>, from: Duration, rate: u32) -> Option<Sound> {
    let early = from.as_nanos() as i128 - i128::from(ticks) * TICK as i128;
    if early <= 0 {
        let at = since_start(ticks)?;
        return (!samples.is_empty()).then_some(Sound { at, samples });
    }
    let early = early.unsigned_abs() * u128::from(rate) / 1_000_000_000;
    let early = usize::try_from(early * 2).unwrap_or(usize::MAX);
    samples.drain(..early.min(samples.len()));
    (!samples.is_empty()).then_some(Sound { at: from, samples })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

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
    fn sound_begins_where_it_is_asked_for() {
        // Ten frames of 1 ms.
        let from = |ticks: i64, from| {
            let samples = (0..20).map(|n| n as f32).collect();
            let sound = heard(ticks, samples, from, 1_000)?;
            Some((sound.at, sound.samples[0], sound.samples.len()))
        };
        assert_eq!(from(50_000, MS(3)), Some((MS(5), 0.0, 20)));
        assert_eq!(from(0, MS(0)), Some((MS(0), 0.0, 20)));
        assert_eq!(from(0, MS(4)), Some((MS(4), 8.0, 12)));
        assert_eq!(from(0, MS(10)), None);
        assert_eq!(from(0, Duration::MAX), None);
        // Before the beginning: silence that an encoder puts there.
        assert_eq!(from(-40_000, MS(0)), Some((MS(0), 8.0, 12)));
        assert_eq!(from(-40_000, MS(2)), Some((MS(2), 12.0, 8)));
        assert_eq!(from(-100_000, MS(0)), None);
        assert_eq!(from(i64::MIN, Duration::MAX), None);
        assert_eq!(
            since_start(12_345_678),
            Some(Duration::from_nanos(1_234_567_800))
        );
        assert_eq!(since_start(-1), None);
    }
}
