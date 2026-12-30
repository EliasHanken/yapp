//! What a device gives, as the call takes it: 48 kHz, left and right in turn. The device runs
//! at the rate of whatever the computer plays on, and that can change while it runs.

use super::Part;
use crate::capture::sound::CHANNELS;
use crate::headless::SAMPLE_RATE;
use crate::noise::resample::Resampler;

/// 10 ms on one side, as the call takes it.
const FRAME: usize = SAMPLE_RATE as usize / 100;

/// The left and the right of a piece, whatever channels it has. The first of all its parts is
/// left, and the next right; a single one is both. `None` if it has none.
pub(super) fn left_and_right<'a>(
    parts: &'a [Part<'a>],
) -> Option<impl Iterator<Item = [f32; CHANNELS]> + 'a> {
    let mut channels = parts.iter().flat_map(|part| {
        let of = |first| part.samples.iter().skip(first).step_by(part.channels);
        (0..part.channels).map(of)
    });
    let left = channels.next()?;
    let right = channels.next().unwrap_or_else(|| left.clone());
    Some(left.zip(right).map(|(left, right)| [*left, *right]))
}

/// Makes one piece after another so.
#[derive(Debug, Default)]
pub(super) struct Forming {
    /// Of what comes; 0 before anything did.
    rate: u32,
    /// Left and right each have one, unless it comes as it's to go.
    resamplers: Option<[Resampler; CHANNELS]>,
    /// What came and doesn't fill 10 ms yet.
    waiting: [Vec<f32>; CHANNELS],
}

impl Forming {
    /// `samples` come at `rate`, left and right in turn. Perhaps nothing yet; `None` if they
    /// can't be made so.
    pub(super) fn take(&mut self, rate: u32, samples: &[f32]) -> Option<Vec<i16>> {
        if rate == 0 {
            return None;
        }
        if rate != self.rate {
            let resamplers = match rate {
                SAMPLE_RATE => None,
                _ => Some([
                    Resampler::new(rate, SAMPLE_RATE)?,
                    Resampler::new(rate, SAMPLE_RATE)?,
                ]),
            };
            *self = Forming {
                rate,
                resamplers,
                waiting: Default::default(),
            };
        }
        let Some(resamplers) = &mut self.resamplers else {
            return Some(samples.iter().copied().map(whole).collect());
        };
        for (side, waiting) in self.waiting.iter_mut().enumerate() {
            waiting.extend(samples.iter().skip(side).step_by(CHANNELS));
        }
        let frame_in = (rate / 100) as usize;
        let frames = self.waiting[0].len().min(self.waiting[1].len()) / frame_in;
        let mut out = vec![0; frames * FRAME * CHANNELS];
        let mut made = [0.0; FRAME];
        for (side, (waiting, resampler)) in self.waiting.iter_mut().zip(resamplers).enumerate() {
            for frame in 0..frames {
                resampler.process(&waiting[frame * frame_in..][..frame_in], &mut made);
                let to = out[frame * FRAME * CHANNELS + side..].iter_mut();
                for (to, made) in to.step_by(CHANNELS).zip(made) {
                    *to = whole(made);
                }
            }
            waiting.drain(..frames * frame_in);
        }
        Some(out)
    }
}

/// In range: a number past the end stays at the end, and one that is none is 0.
fn whole(sample: f32) -> i16 {
    (sample * 32_767.0).round() as i16
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;

    fn part(channels: usize, samples: &[f32]) -> Part<'_> {
        Part { channels, samples }
    }

    #[test]
    fn left_and_right_come_in_turn_however_many_channels_there_are() {
        let mut forming = Forming::default();
        let mut take = |parts: &[Part<'_>]| {
            let both: Vec<_> = left_and_right(parts)?.flatten().collect();
            forming.take(48_000, &both)
        };
        let in_turn = part(2, &[0.0, -0.5, 1.0, -2.0]);
        assert_eq!(take(&[in_turn]), Some(vec![0, -16_384, 32_767, -32_768]));
        let apart = [part(1, &[0.0, 1.0]), part(1, &[-0.5, 0.5])];
        assert_eq!(take(&apart), Some(vec![0, -16_384, 32_767, 16_384]));
        let one = part(1, &[0.0, 1.0]);
        assert_eq!(take(&[one]), Some(vec![0, 0, 32_767, 32_767]), "both sides");
        let six = part(6, &[1.0, -0.5, 0.1, 0.1, 0.1, 0.1]);
        assert_eq!(take(&[six]), Some(vec![32_767, -16_384]), "the first two");
        assert_eq!(take(&[part(2, &[])]), Some(vec![]));
        assert_eq!(take(&[]), None, "no sound at all");
    }

    /// A tone of `hz` on the left, and one an octave higher on the right.
    fn tones(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        let count = (f64::from(rate) * seconds) as usize;
        let at = |hz: f64, n: usize| (2.0 * PI * hz * n as f64 / f64::from(rate)).sin() as f32;
        (0..count)
            .flat_map(|n| [at(hz, n) * 0.5, at(hz * 2.0, n) * 0.5])
            .collect()
    }

    /// The pitch of one side, from how often it goes up through zero in a second.
    fn pitch(samples: &[i16], side: usize) -> f64 {
        let side: Vec<_> = samples.iter().skip(side).step_by(CHANNELS).collect();
        let ups = side.windows(2).filter(|w| *w[0] < 0 && *w[1] >= 0).count();
        ups as f64 * f64::from(SAMPLE_RATE) / side.len() as f64
    }

    #[test]
    fn it_sounds_the_same_from_any_rate_an_output_runs_at() {
        let mut forming = Forming::default();
        // One after the other in the same capture, in pieces of a size that fits none.
        for rate in [44_100, 48_000, 16_000, 96_000, 88_200, 192_000, 24_000] {
            let mut out = Vec::new();
            for piece in tones(500.0, rate, 1.0).chunks(512 * CHANNELS) {
                out.extend(forming.take(rate, piece).expect("a known rate"));
            }
            let long = out.len() as f64 / f64::from(SAMPLE_RATE) / CHANNELS as f64;
            assert!((0.98..=1.0).contains(&long), "{long} s from {rate}");
            for (side, hz) in [(0, 500.0), (1, 1_000.0)] {
                let heard = pitch(&out, side);
                assert!((heard - hz).abs() < hz * 0.02, "{heard} Hz from {rate}");
            }
            let loudest = out.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!((15_500..17_500).contains(&loudest), "{loudest} from {rate}");
        }
    }

    #[test]
    fn a_rate_that_cant_be_followed_is_said() {
        let mut forming = Forming::default();
        assert_eq!(forming.take(0, &[0.0, 0.0]), None);
        assert_eq!(forming.take(12_345, &[0.0, 0.0]), None);
        assert_eq!(forming.take(48_000, &[0.0, 0.0]), Some(vec![0, 0]));
    }
}
