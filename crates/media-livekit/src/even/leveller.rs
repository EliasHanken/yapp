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
/// And down while it's more than this many dB too loud, as when the people around them
/// were heard first.
const MUCH_TOO_LOUD: f32 = 3.0;
const DOWN_QUICKLY: f32 = 0.5;

/// Voice this much softer than they are, in dB, is someone further off, and says nothing
/// about how loud they are.
const FURTHER_OFF: f32 = 10.0;
/// How loud they're taken to be until they're heard, in dBFS: about as their own app sends
/// them. So whoever is heard before them, from further off, isn't turned up in their place.
const AT_FIRST: f32 = -24.0;
/// But this much of it without a louder word is them: some minutes of talk, as people may
/// go on around someone who only listens; or, before they were ever heard, their first few
/// sentences.
const THEM_AFTER_ALL: u32 = 6_000;
const THEM_AT_FIRST: u32 = 150;
/// Each frame of their own takes this many of the softer ones off the count.
const A_WORD_OF_THEIRS: u32 = 10;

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
    /// Frames of softer voice, less those of theirs ([`FURTHER_OFF`]).
    softer: u32,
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
        if from == 0.0 && self.playing_db == 0.0 && self.turn.is_idle() {
            return;
        }
        let to = gain(self.playing_db);
        self.turn.turn(gain(from), to, channels, samples);
    }

    /// A frame of a voice was this loud, in dBFS: theirs, or of someone further off.
    fn learn(&mut self, level: f32) {
        let known = self.heard >= FIRST_WORDS;
        let (theirs, enough) = match known {
            true => (loudness(self.power), THEM_AFTER_ALL),
            false => (AT_FIRST, THEM_AT_FIRST),
        };
        if level < theirs - FURTHER_OFF && self.softer < enough {
            self.softer += 1;
            if self.softer < enough {
                return;
            }
            self.heard = 0.0;
        } else if known {
            self.softer = self.softer.saturating_sub(A_WORD_OF_THEIRS);
        }
        self.heard = (self.heard + 1.0).min(REMEMBERS);
        self.power += (10_f32.powf(level / 10.0) - self.power) / self.heard;
        if self.heard >= FIRST_WORDS {
            let wanted = (TARGET - loudness(self.power)).clamp(-MOST_DOWN, MOST_UP);
            let down = match wanted < self.gain_db - MUCH_TOO_LOUD {
                true => DOWN_QUICKLY,
                false => DOWN,
            };
            self.gain_db += (wanted - self.gain_db).clamp(-down, UP);
        }
    }
}

/// Power (full scale is 1) in dBFS.
fn loudness(power: f32) -> f32 {
    10.0 * power.log10()
}

/// Decibels as a factor.
fn gain(db: f32) -> f32 {
    10_f32.powf(db / 20.0)
}
