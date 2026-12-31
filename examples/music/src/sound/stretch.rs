//! Brings sound of another rate to the room's 48 kHz, with a windowed sinc: what's too high for
//! either rate is taken out, so nothing of it comes back as a whistle.

use std::f64::consts::PI;

use yapp_bot_voice::RATE;

/// How many samples on each side count for one, where the rate goes up.
const SIDE: usize = 16;
/// Where the filter begins, as a part of the highest tone the lower rate can have.
const CUT: f64 = 0.95;

pub struct Stretch {
    /// One step out is `from / to` steps in, without a common divisor.
    from: usize,
    to: usize,
    /// How many samples in count for one out, half of them before it.
    taps: usize,
    /// The weights, for each of the `to` places between two samples in.
    weights: Vec<f32>,
    /// The samples in that still count, a left and a right one in turn.
    recent: Vec<[f32; 2]>,
    /// Where the next one out is, in steps of `1 / to` from the first of `recent`.
    at: usize,
}

impl Stretch {
    pub fn new(rate: u32) -> Stretch {
        let shared = divisor(rate, RATE);
        let (from, to) = ((rate / shared) as usize, (RATE / shared) as usize);
        let slower = (f64::from(RATE) / f64::from(rate)).min(1.0);
        let side = (SIDE as f64 / slower).ceil() as usize;
        let taps = 2 * side;
        let mut weights = Vec::with_capacity(to * taps);
        for place in 0..to {
            let between = place as f64 / to as f64;
            let weight = |tap: usize| {
                let away = tap as f64 - (side - 1) as f64 - between;
                let window = (PI * away / (2 * side) as f64).cos().powi(2);
                sinc(away * slower * CUT) * window
            };
            let some: Vec<f64> = (0..taps).map(weight).collect();
            // Each place as loud as the others.
            let all: f64 = some.iter().sum();
            weights.extend(some.iter().map(|weight| (weight / all) as f32));
        }
        Stretch {
            from,
            to,
            taps,
            weights,
            // Silence before the first.
            recent: vec![[0.0; 2]; side - 1],
            at: 0,
        }
    }

    /// Takes `samples` in, and adds what comes out of them to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<i16>) {
        if self.from == self.to {
            return out.extend(samples.iter().map(|sample| whole(*sample)));
        }
        self.recent.extend_from_slice(samples.as_chunks().0);
        while let Some(near) = (self.recent).get(self.at / self.to..self.at / self.to + self.taps) {
            let place = self.at % self.to * self.taps;
            let weights = &self.weights[place..place + self.taps];
            let mut sum = [0.0; 2];
            for (weight, [left, right]) in weights.iter().zip(near) {
                sum[0] += weight * left;
                sum[1] += weight * right;
            }
            out.extend(sum.map(whole));
            self.at += self.from;
        }
        let done = (self.at / self.to).min(self.recent.len());
        self.recent.drain(..done);
        self.at -= done * self.to;
    }

    /// What's still on its way out at the end.
    pub fn finish(&mut self, out: &mut Vec<i16>) {
        self.push(&vec![0.0; self.taps], out);
    }
}

fn whole(sample: f32) -> i16 {
    (sample * 32_767.0) as i16
}

fn sinc(x: f64) -> f64 {
    match x == 0.0 {
        true => 1.0,
        false => (PI * x).sin() / (PI * x),
    }
}

fn divisor(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { divisor(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of a tone at `rate`, brought to 48 kHz in uneven pieces: the left ear's.
    fn tone(rate: u32, hertz: f64) -> Vec<f64> {
        let sample = |n: u32| (f64::from(n) / f64::from(rate) * hertz * 2.0 * PI).sin() * 0.5;
        let samples: Vec<f32> = (0..rate).flat_map(|n| [sample(n) as f32, 0.0]).collect();
        let (mut stretch, mut out) = (Stretch::new(rate), Vec::new());
        for piece in samples.chunks(2 * 577) {
            stretch.push(piece, &mut out);
        }
        stretch.finish(&mut out);
        assert!(out.iter().skip(1).step_by(2).all(|right| *right == 0));
        let left = out.iter().step_by(2);
        left.map(|s| f64::from(*s) / 32_767.0).collect()
    }

    #[test]
    fn a_tone_stays_the_same_tone_at_every_rate() {
        for rate in super::super::RATES {
            let out = tone(rate, 1_000.0);
            assert!(
                (48_000..48_100).contains(&out.len()),
                "{rate}: {}",
                out.len()
            );
            for (n, sample) in out.iter().enumerate().skip(500).take(47_000) {
                let right = (n as f64 / 48_000.0 * 1_000.0 * 2.0 * PI).sin() * 0.5;
                assert!(
                    (sample - right).abs() < 0.01,
                    "{rate}, {n}: {sample}, {right}"
                );
            }
        }
    }

    #[test]
    fn what_is_too_high_is_silent() {
        let loudest = tone(96_000, 30_000.0).into_iter().skip(500).take(47_000);
        let loudest = loudest.fold(0.0, |most: f64, s| most.max(s.abs()));
        assert!(loudest < 0.01, "{loudest}");
    }
}
