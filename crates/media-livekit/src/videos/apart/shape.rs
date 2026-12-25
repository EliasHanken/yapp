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

/// Sound counted in samples of each channel, from the beginning of the video. Media
/// Foundation's times are rounded to its ticks, so by them alone a stretch could seem to begin
/// a sample before the one before it ends, or twice at the same place.
#[cfg(any(test, windows))]
pub(crate) struct Count {
    rate: u32,
    /// The first sample that's wanted.
    from: i128,
    /// Where the next stretch begins if nothing is missing.
    next: Option<i128>,
}

#[cfg(any(test, windows))]
impl Count {
    /// This many samples off is rounding. More, and its time is taken as it's said.
    const ROUNDING: u128 = 2;

    pub(crate) fn new(from: Duration, rate: u32) -> Count {
        let from = i128::try_from(from.as_nanos() / TICK).unwrap_or(i128::MAX);
        Count {
            rate,
            from: Count::sample(from, rate),
            next: None,
        }
    }

    /// The sample nearest to a time.
    fn sample(ticks: i128, rate: u32) -> i128 {
        const SECOND: i128 = 10_000_000;
        ticks
            .saturating_mul(i128::from(rate))
            .saturating_add(SECOND / 2)
            .div_euclid(SECOND)
    }

    /// What's wanted of the next `samples`, whose first is due at `ticks`. That can be before
    /// the beginning: what an encoder needs to get going, which isn't to be heard.
    pub(crate) fn heard(&mut self, ticks: i64, mut samples: Vec<f32>) -> Option<Sound> {
        let said = Count::sample(ticks.into(), self.rate);
        let at = (self.next)
            .filter(|next| next.abs_diff(said) <= Count::ROUNDING)
            .unwrap_or(said);
        self.next = Some(at + (samples.len() / 2) as i128);
        let early = usize::try_from(self.from.saturating_sub(at).max(0)).unwrap_or(usize::MAX);
        samples.drain(..early.saturating_mul(2).min(samples.len()));
        let begins = u64::try_from(at.max(self.from)).ok()?;
        let at =
            Duration::from_micros(begins.saturating_mul(1_000_000) / u64::from(self.rate.max(1)));
        (!samples.is_empty()).then_some(Sound { at, samples })
    }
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
        // Ten samples of 1 ms.
        let from = |ticks: i64, from| {
            let samples = (0..20).map(|n| n as f32).collect();
            let sound = Count::new(from, 1_000).heard(ticks, samples)?;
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

    /// AAC in stretches of 1,024 samples, `rate` a second, after `lead` that aren't to be
    /// heard, played at 44.1 kHz: when each is due in whole ticks, and how much there is of it.
    fn as_windows_says(rate: i64, lead: i64) -> impl Iterator<Item = (i64, usize)> {
        let there = move |sample: i64| (sample * 44_100).div_euclid(rate);
        (0..40_i64).map(move |n| {
            let (begins, ends) = (n * 1_024 - lead, (n + 1) * 1_024 - lead);
            let ticks = begins * 10_000_000 / rate;
            (ticks, (there(ends) - there(begins)) as usize)
        })
    }

    /// The lead-in of other encoders and of Apple's ends between two ticks, and at another rate
    /// between two samples too. Nothing of it may be left where the sound then begins.
    #[test]
    fn sound_goes_on_without_a_step_back() {
        for (rate, lead) in [
            (48_000, 1_024),
            (44_100, 1_024),
            (44_100, 2_112),
            (48_000, 2_112),
        ] {
            for from in [MS(0), MS(1), MS(300)] {
                let mut count = Count::new(from, 44_100);
                let heard: Vec<Sound> = as_windows_says(rate, lead)
                    .filter_map(|(ticks, there)| count.heard(ticks, vec![0.5; there * 2]))
                    .collect();
                let case = format!("{lead} at {rate}, from {from:?}");
                assert!(
                    heard[0].at.abs_diff(from) < Duration::from_micros(24),
                    "{case}"
                );
                for two in heard.windows(2) {
                    let lasts = two[0].samples.len() as f64 / 2.0 / 44_100.0;
                    let ends = two[0].at.as_secs_f64() + lasts;
                    let off = (two[1].at.as_secs_f64() - ends).abs();
                    assert!(off < 2e-6, "{case}: {:?} after {ends}", two[1].at);
                }
            }
        }
    }

    /// Only rounding is evened out: a hole stays one, and what's due again is said to be, for
    /// YAPP to refuse.
    #[test]
    fn a_hole_or_a_real_step_back_is_not_hidden() {
        let mut count = Count::new(MS(0), 1_000);
        let mut at = |ticks| count.heard(ticks, vec![0.5; 20]).expect("some").at;
        assert_eq!(at(0), MS(0));
        assert_eq!(at(120_000), MS(10));
        assert_eq!(at(180_000), MS(20));
        assert_eq!(at(330_000), MS(33));
        assert_eq!(at(330_000), MS(33));
        assert_eq!(at(0), MS(0));
    }
}
