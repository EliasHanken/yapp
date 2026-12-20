//! The delay rig's sound and its onsets, to the sample: tests/mouth_to_ear.rs over
//! LiveKit, and each preset's processing on its own (src/noise/delay_tests.rs, which
//! includes this file). The standard library only, so both can.
//!
//! The sound is silence with a burst of a held vowel now and then: a 160 Hz buzz with
//! its first twelve harmonics, about -9 dBFS at its peak. Voiced, so noise suppression
//! keeps it as it would a voice (a pure tone or a click is what Strong is made to take
//! out). An onset is the first sample louder than [`LOUD`] after at least 100 ms
//! without one, so a reading is as fine as one sample (21 µs), not a 10 ms frame. Each
//! burst starts at a different place in its frame, so a reading that only ever saw
//! whole frames would show it as spread.
#![allow(dead_code)] // Each user takes part of it.

/// Samples a second, and in a 10 ms frame.
pub const RATE: usize = 48_000;
pub const FRAME: usize = RATE / 100;
/// A sample louder than this is the burst: not silence, comfort noise, or what noise
/// suppression leaves of either.
pub const LOUD: u16 = 2_000;
/// Quiet for this long ends a burst: the next loud sample is a new onset.
const REARM: usize = RATE / 10;
const FUNDAMENTAL: f64 = 160.0;
const HARMONICS: u32 = 12;
/// Each harmonic's amplitude is this over its number: about 12,000 at the peak.
const AMPLITUDE: f64 = 6_500.0;

/// Silence, and a burst every `every` frames, each `length` frames long.
#[derive(Debug, Clone, Copy)]
pub struct Bursts {
    pub every: usize,
    pub length: usize,
}

impl Bursts {
    /// The sample (counted from the first frame sent) burst `k` starts at: `k * 137`
    /// samples into its frame, wrapping, so bursts start all over the frame.
    pub fn start(&self, k: usize) -> usize {
        k * self.every * FRAME + (k * 137) % FRAME
    }

    /// The sample burst `k` is first louder than [`LOUD`] at. It starts from zero, so
    /// that's a couple of samples after [`Bursts::start`].
    pub fn onset(&self, k: usize) -> usize {
        let start = self.start(k);
        let rise = (0..FRAME)
            .find(|&i| vowel(i).unsigned_abs() > LOUD)
            .expect("the vowel is loud within a frame");
        start + rise
    }

    /// Sample `i` of what is sent.
    pub fn sample(&self, i: usize) -> i16 {
        let period = self.every * FRAME;
        let k = i / period;
        let start = self.start(k);
        if i >= start && i - start < self.length * FRAME {
            vowel(i - start)
        } else {
            0
        }
    }

    /// Frame `n` (from 0) of what is sent.
    pub fn fill(&self, n: u64, frame: &mut [i16]) {
        let first = n as usize * FRAME;
        for (i, s) in frame.iter_mut().enumerate() {
            *s = self.sample(first + i);
        }
    }
}

/// Sample `i` of the vowel, from its start.
fn vowel(i: usize) -> i16 {
    let t = i as f64 / RATE as f64;
    let x: f64 = (1..=HARMONICS)
        .map(|h| {
            let h = f64::from(h);
            (std::f64::consts::TAU * h * FUNDAMENTAL * t).sin() * AMPLITUDE / h
        })
        .sum();
    // In range: at most AMPLITUDE times the 12th harmonic number, about 20,200.
    x as i16
}

/// Finds onsets in audio handed over in pieces, as it is heard.
#[derive(Debug)]
pub struct Onsets {
    /// Samples since the last loud one.
    quiet: usize,
}

impl Default for Onsets {
    fn default() -> Self {
        Onsets { quiet: REARM }
    }
}

impl Onsets {
    /// Where in `samples` a new onset is, if one is: at most one a piece of up to
    /// 100 ms.
    pub fn feed(&mut self, samples: &[i16]) -> Option<usize> {
        let mut found = None;
        for (i, s) in samples.iter().enumerate() {
            if s.unsigned_abs() > LOUD {
                if self.quiet >= REARM && found.is_none() {
                    found = Some(i);
                }
                self.quiet = 0;
            } else {
                self.quiet += 1;
            }
        }
        found
    }
}

/// Milliseconds, for reports.
pub fn ms(samples: f64) -> f64 {
    samples * 1_000.0 / RATE as f64
}

/// The middle, spread and tail of some readings, in ms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub median: f64,
    pub min: f64,
    pub p90: f64,
    pub max: f64,
}

impl Summary {
    /// `None` for no readings.
    pub fn of(readings: &[f64]) -> Option<Summary> {
        let mut sorted = readings.to_vec();
        sorted.sort_by(f64::total_cmp);
        let n = sorted.len();
        (n > 0).then(|| Summary {
            count: n,
            median: if n % 2 == 1 {
                sorted[n / 2]
            } else {
                (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
            },
            min: sorted[0],
            p90: sorted[((n - 1) as f64 * 0.9).round() as usize],
            max: sorted[n - 1],
        })
    }
}
