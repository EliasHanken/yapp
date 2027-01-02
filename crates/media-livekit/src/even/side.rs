//! Where a voice comes from: one channel becomes two, as it reaches each of your ears from
//! there. For headphones.
//!
//! The ear on the other side of your head hears it a little later, quieter, and with less
//! of the treble, which the head is in the way of. All three are worked out from the angle
//! alone, for a round head ([`Far`]); nobody's measurements are in here. The ear on the near
//! side gets the voice itself, turned up by what the other is turned down, so that both
//! together are as loud as they were. That's held back where it would clip ([`Turn`]), before
//! the two part, so the direction stays.
//!
//! In the middle there's nothing to do, and the frame stays in one channel, as it came: libwebrtc
//! plays that the same on both sides. Nobody's place being used is everybody in the middle.

use std::f32::consts::TAU;

use super::turn::Turn;

/// The farthest to one side, in degrees from straight ahead. Less than 0 is to the left.
pub(super) const WIDEST: f32 = 30.0;
/// A voice glides to a new place at most this far in a frame of 10 ms: from one side all the
/// way to the other in 0.4 s.
pub(super) const GLIDE: f32 = 1.5;

/// How much quieter the far ear is at [`WIDEST`], in dB, below the treble.
pub(super) const QUIETER_DB: f32 = 3.0;
/// How much of what the far ear hears has lost its treble, at [`WIDEST`]: up to 6 dB at
/// the very top.
const DULLER: f32 = 0.5;
/// Where the treble begins to go, in Hz.
const TREBLE: f32 = 3_000.0;

/// Half a head's width, in metres, and how fast sound goes, in metres a second.
const HEAD: f32 = 0.087_5;
const SOUND: f32 = 343.0;

/// So many samples of before are kept: more than the far ear is late by at any rate.
const BEFORE: usize = 64;
/// The longest frame, 10 ms at 192 kHz.
const LONGEST: usize = 1_920;

/// How much later the far ear hears what's `angle` degrees to the side, in seconds: the way
/// there straight on and then around a round head (Woodworth's formula).
pub(super) fn later(angle: f32) -> f32 {
    let angle = angle.to_radians();
    HEAD / SOUND * (angle + angle.sin())
}

/// What the ear away from a voice hears of what the other does.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Far {
    gain: f32,
    /// In samples. What [`Self::dull`] adds of its own isn't in it.
    late: f32,
    /// How much of it is low-passed, from 0 to 1.
    dull: f32,
}

impl Far {
    /// The ear a voice is straight in front of, or that's on its side.
    const NOT: Far = Far {
        gain: 1.0,
        late: 0.0,
        dull: 0.0,
    };

    /// A voice `angle` degrees to the other side; `follows` is the low pass's.
    fn of(angle: f32, rate: u32, follows: f32) -> Far {
        if angle <= 0.0 {
            return Far::NOT;
        }
        let part = angle.to_radians().sin() / WIDEST.to_radians().sin();
        let dull = DULLER * part;
        Far {
            gain: far_gain(part),
            late: later(angle) * rate as f32 - dull * (1.0 - follows) / follows,
            dull,
        }
    }
}

fn far_gain(part: f32) -> f32 {
    10f32.powf(-QUIETER_DB * part / 20.0)
}

/// What the near ear is turned up by, for both together to be as loud as one channel played
/// on both sides.
fn near_gain(at: f32) -> f32 {
    let far = far_gain(at.abs().to_radians().sin() / WIDEST.to_radians().sin());
    (2.0 / (1.0 + far * far)).sqrt()
}

/// One track of someone's voice, on its way to a place.
pub(super) struct Side {
    /// Where the last frame ended, in degrees.
    at: f32,
    turn: Turn,
    rate: u32,
    /// The end of the last frame, and room for this one. Made once, off the playout thread.
    line: Box<[i16; BEFORE + LONGEST]>,
    /// What the low pass of each ear holds.
    low: [f32; 2],
}

impl Side {
    /// Starts there, so that nobody is heard to glide as they come.
    pub(super) fn new(at: f32) -> Self {
        Side {
            at: at.clamp(-WIDEST, WIDEST),
            turn: Turn::default(),
            rate: 0,
            line: Box::new([0; BEFORE + LONGEST]),
            low: [0.0; 2],
        }
    }

    /// The next 10 ms, on the way `to` there. One channel is in the first half of `samples`. True
    /// if it's two now, interleaved; else it is as it was.
    pub(super) fn spread(&mut self, to: f32, rate: u32, samples: &mut [i16]) -> bool {
        let n = samples.len() / 2;
        if n == 0 || n > LONGEST || rate == 0 {
            return false;
        }
        let from = self.at;
        self.at = from + (to.clamp(-WIDEST, WIDEST) - from).clamp(-GLIDE, GLIDE);
        if from == 0.0 && self.at == 0.0 && self.turn.is_idle() {
            return false;
        }
        // What was kept is at the old rate. Starting anew can leave the far ear without sound
        // for less than 0.3 ms, which is rare enough.
        if rate != self.rate {
            self.rate = rate;
            self.line.fill(0);
            self.low = [0.0; 2];
        }
        let (near_from, near_to) = (near_gain(from), near_gain(self.at));
        self.turn.turn(near_from, near_to, 1, &mut samples[..n]);
        self.line[BEFORE..BEFORE + n].copy_from_slice(&samples[..n]);

        let follows = 1.0 - (-TAU * TREBLE / rate as f32).exp();
        for (ear, away) in [1.0, -1.0].into_iter().enumerate() {
            let of = |at: f32| Far::of(at * away, rate, follows);
            let out = samples[ear..].iter_mut().step_by(2).take(n);
            self.hear(ear, of(from), of(self.at), follows, out);
        }
        self.line.copy_within(n..n + BEFORE, 0);
        true
    }

    /// What one ear hears of the line, going evenly `from` one way of hearing it `to` another.
    fn hear<'a>(
        &mut self,
        ear: usize,
        from: Far,
        to: Far,
        follows: f32,
        out: impl ExactSizeIterator<Item = &'a mut i16>,
    ) {
        let n = out.len();
        if from == Far::NOT && to == Far::NOT {
            for (out, heard) in out.zip(&self.line[BEFORE..]) {
                *out = *heard;
            }
            self.low[ear] = f32::from(self.line[BEFORE + n - 1]);
            return;
        }
        let each = |from: f32, to: f32| (to - from) / n as f32;
        let (gain, late, dull) = (
            each(from.gain, to.gain),
            each(from.late, to.late),
            each(from.dull, to.dull),
        );
        let mut low = self.low[ear];
        for (i, out) in out.enumerate() {
            let by = i as f32;
            let late = from.late + late * by;
            // Between two samples, as far as it's between them.
            let whole = late as usize;
            let (this, before) = (
                f32::from(self.line[BEFORE + i - whole]),
                f32::from(self.line[BEFORE + i - whole - 1]),
            );
            let heard = this + (before - this) * (late - whole as f32);
            low += (heard - low) * follows;
            let heard = heard + (low - heard) * (from.dull + dull * by);
            // Never more than the loudest the near ear hears, so always in range.
            *out = (heard * (from.gain + gain * by)).round() as i16;
        }
        // All the way to nothing in silence: numbers next to it are slow to reckon with.
        self.low[ear] = if low.abs() < 1e-3 { 0.0 } else { low };
    }
}
