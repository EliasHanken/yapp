//! One person's volume.

use super::limiter::{Limiter, STEPS, ceiling};
use super::speech::Hearing;

/// How loud everyone's speech ends up, in dBFS (as [`Hearing`] measures it).
const TARGET: f32 = -22.0;
/// The most anyone is turned up, in dB. Their room's noise comes up with them, so more
/// would trade a faint voice for a loud room.
const MOST_UP: f32 = 12.0;
/// The most anyone is turned down, in dB.
const MOST_DOWN: f32 = 12.0;

// These count frames measured as voice (`super::speech`): about a third to half of the
// frames while someone speaks.

/// How much voice decides how loud someone is: 3 s of it, so about their last ten
/// seconds of talking.
const REMEMBERS: f32 = 300.0;
/// How much voice it takes to start at all: 0.3 s, about their first sentence.
const FIRST_WORDS: f32 = 30.0;
/// How fast the volume goes up and down, in dB a frame: about 3 and 6 dB for each
/// second of talking. Down is faster, as too loud is worse than too quiet.
const UP: f32 = 0.08;
const DOWN: f32 = 0.16;

/// How fast evening out eases in and out when it's turned on or off, in dB a frame:
/// 12 dB in 0.12 s.
const EASE: f32 = 1.0;

/// Evens out one person's voice, 10 ms at a time.
#[derive(Debug, Default)]
pub(super) struct Leveller {
    hearing: Hearing,
    /// How loud they speak, as power (full scale is 1), and how many frames that comes
    /// from.
    power: f32,
    heard: f32,
    /// Their volume as learned, in dB.
    gain_db: f32,
    /// The volume in use, in dB: the learned one, once eased in.
    playing_db: f32,
    limiter: Limiter,
}

impl Leveller {
    /// Their volume as learned, in dB: over 0 is turned up.
    #[cfg(test)]
    pub(super) fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// One 10 ms frame at `rate`, in place, its `channels` interleaved. Off, the frame
    /// stays exactly as it came (once eased out), and nothing is learned from it.
    pub(super) fn process(&mut self, on: bool, rate: u32, channels: usize, samples: &mut [i16]) {
        if channels == 0 || samples.len() < STEPS * channels {
            return;
        }
        if on && let Some(level) = self.hearing.hear(rate, channels, samples) {
            self.learn(level);
        }
        let from = self.playing_db;
        let to = if on { self.gain_db } else { 0.0 };
        self.playing_db = from + (to - from).clamp(-EASE, EASE);
        if from == 0.0 && self.playing_db == 0.0 && self.limiter.is_idle() {
            return;
        }
        self.turn(gain(from), gain(self.playing_db), channels, samples);
    }

    /// A frame of their voice was this loud, in dBFS.
    fn learn(&mut self, level: f32) {
        self.heard = (self.heard + 1.0).min(REMEMBERS);
        self.power += (10_f32.powf(level / 10.0) - self.power) / self.heard;
        if self.heard >= FIRST_WORDS {
            let loudness = 10.0 * self.power.log10();
            let wanted = (TARGET - loudness).clamp(-MOST_DOWN, MOST_UP);
            self.gain_db += (wanted - self.gain_db).clamp(-DOWN, UP);
        }
    }

    /// Turns the frame's volume evenly from one gain to the other, holding back peaks.
    fn turn(&mut self, from: f32, to: f32, channels: usize, samples: &mut [i16]) {
        let per_channel = samples.len() / channels;
        let edge = |step: usize| step * per_channel / STEPS;
        let volume = |step: usize| from + (to - from) * step as f32 / STEPS as f32;
        let (mut peaks, mut boosts) = ([0.0; STEPS], [0.0; STEPS]);
        for step in 0..STEPS {
            let part = &samples[edge(step) * channels..edge(step + 1) * channels];
            let peak = part.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            peaks[step] = f32::from(peak) / 32_768.0;
            boosts[step] = volume(step).max(volume(step + 1));
        }
        let held = self.limiter.follow(&peaks, &boosts);
        for step in 0..STEPS {
            let part = &mut samples[edge(step) * channels..edge(step + 1) * channels];
            let (first, last) = (volume(step) * held[step], volume(step + 1) * held[step + 1]);
            let slope = (last - first) / (part.len() / channels) as f32;
            let most = ceiling(peaks[step]) * 32_768.0;
            for (i, frame) in part.chunks_exact_mut(channels).enumerate() {
                let gain = first + slope * i as f32;
                for sample in frame {
                    // In range, but for full scale itself, which the cast saturates.
                    *sample = (f32::from(*sample) * gain).clamp(-most, most).round() as i16;
                }
            }
        }
    }
}

/// Decibels as a factor.
fn gain(db: f32) -> f32 {
    10_f32.powf(db / 20.0)
}
