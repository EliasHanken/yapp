//! One person's volume.

use super::limiter::STEPS;
use super::speech::Hearing;
use super::turn::Turn;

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
    turn: Turn,
}

impl Leveller {
    /// Their volume as learned, in dB: over 0 is turned up.
    #[cfg(test)]
    pub(super) fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// One 10 ms frame at `rate`, in place, its `channels` interleaved. Off, the frame
    /// stays exactly as it came (once eased out), and nothing is learned from it. Returns
    /// how loud the voice in it is as it came, in dBFS, if there's one: on, or if asked to
    /// `listen`.
    pub(super) fn process(
        &mut self,
        on: bool,
        listen: bool,
        rate: u32,
        channels: usize,
        samples: &mut [i16],
    ) -> Option<f32> {
        if channels == 0 || samples.len() < STEPS * channels {
            return None;
        }
        let voice = match on || listen {
            true => self.hearing.hear(rate, channels, samples),
            false => None,
        };
        if on && let Some(level) = voice {
            self.learn(level);
        }
        let from = self.playing_db;
        let to = if on { self.gain_db } else { 0.0 };
        self.playing_db = from + (to - from).clamp(-EASE, EASE);
        if from == 0.0 && self.playing_db == 0.0 && self.turn.is_idle() {
            return voice;
        }
        let to = gain(self.playing_db);
        self.turn.turn(gain(from), to, channels, samples);
        voice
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
}

/// Decibels as a factor.
fn gain(db: f32) -> f32 {
    10_f32.powf(db / 20.0)
}
