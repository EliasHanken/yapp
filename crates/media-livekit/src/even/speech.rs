//! Hears whether someone is speaking, and how loud, from the audio itself.
//!
//! Two things tell a voice from what else a microphone picks up, and both must hold:
//! - **It comes and goes.** Within a second, speech drops well below itself: between
//!   words, at a "p" or a "t". A fan or a hum doesn't, however loud. So a frame counts
//!   only when it stands out from the quietest moment just before ([`Hearing::floor`]).
//! - **It has a pitch.** A voiced sound repeats itself 70 to 400 times a second. Typing,
//!   wind and clatter come and go too, but don't repeat.
//!
//! Vowels decide how loud a voice seems, so measuring only them loses nothing, except
//! for real whispering, which has no pitch: it isn't measured, and the volume stays.
//!
//! A model would tell better (RNNoise has one), but costs about ten times as much for
//! each person, and mistakes here are cheap: the volume moves slowly.

/// A frame quieter than this is never speech, in dBFS.
const QUIETEST: f32 = -55.0;
/// How far a frame stands out from the quietest one lately, in dB.
const STANDS_OUT: f32 = 10.0;
/// "Lately", in frames: 0.8 s, which nobody speaks through without a gap.
const LATELY: usize = 80;
/// How many frames in a row must have a pitch: 40 ms, longer than a key's click.
const IN_A_ROW: u8 = 4;
/// What silence measures, in dBFS.
const SILENCE: f32 = -90.0;

/// The pitch is looked for at this rate, enough for voices' pitch and cheap.
const PITCH_RATE: u32 = 4_000;
/// One frame at that rate.
const PITCH_FRAME: usize = PITCH_RATE as usize / 100;
/// How far apart repeats may be, in samples at that rate: 400 Hz down to 70 Hz.
const SHORTEST: usize = 10;
const LONGEST: usize = 57;
/// The stretch compared with itself: 20 ms.
const STRETCH: usize = 2 * PITCH_FRAME;
/// How alike a stretch and its repeat are, from 0 to 1, for a pitch. Noise gets to
/// about 0.35 by chance; vowels are mostly over 0.8.
const ALIKE: f32 = 0.6;

/// Rumble below this (desk bumps, wind) isn't part of how loud a voice is, in Hz.
const LOW_CUT: f32 = 100.0;

/// Listens to one person.
#[derive(Debug)]
pub(crate) struct Hearing {
    /// The low cut's last input and output.
    last: (f32, f32),
    /// How loud the last frames were, in dBFS; the oldest is at `at`.
    levels: [f32; LATELY],
    at: usize,
    /// The latest audio at [`PITCH_RATE`], oldest first.
    recent: [f32; STRETCH + LONGEST],
    /// Frames in a row that stood out and had a pitch.
    voiced: u8,
}

impl Default for Hearing {
    fn default() -> Self {
        Hearing {
            last: (0.0, 0.0),
            // As if they'd been speaking all along: whatever is heard first doesn't
            // stand out until something quieter has been.
            levels: [0.0; LATELY],
            at: 0,
            recent: [0.0; STRETCH + LONGEST],
            voiced: 0,
        }
    }
}

impl Hearing {
    /// How loud the voice in this 10 ms frame is, in dBFS, or `None` if there isn't one.
    pub(crate) fn hear(&mut self, rate: u32, channels: usize, samples: &[i16]) -> Option<f32> {
        let per_channel = samples.len() / channels;
        // How many samples make one for the pitch.
        let every = per_channel / PITCH_FRAME;
        if every == 0 {
            return None;
        }
        let keep = 1.0 / (1.0 + std::f32::consts::TAU * LOW_CUT / rate as f32);
        let scale = 1.0 / (32_768.0 * channels as f32);
        self.recent.copy_within(PITCH_FRAME.., 0);
        let (older, newest) = self.recent.split_at_mut(STRETCH + LONGEST - PITCH_FRAME);
        debug_assert_eq!(older.len() + PITCH_FRAME, STRETCH + LONGEST);
        newest.fill(0.0);
        let mut power = 0.0;
        for (i, frame) in samples.chunks_exact(channels).enumerate() {
            let x = frame.iter().map(|s| f32::from(*s)).sum::<f32>() * scale;
            let y = keep * (self.last.1 + x - self.last.0);
            self.last = (x, y);
            power += y * y;
            if let Some(slot) = newest.get_mut(i / every) {
                *slot += y;
            }
        }
        let level = (10.0 * (power / per_channel as f32).log10()).max(SILENCE);
        let stands_out = level > QUIETEST && level > self.floor() + STANDS_OUT;
        self.levels[self.at] = level;
        self.at = (self.at + 1) % LATELY;
        // The costly question only when the cheap one says yes.
        self.voiced = if stands_out && self.has_pitch() {
            self.voiced.saturating_add(1)
        } else {
            0
        };
        (self.voiced >= IN_A_ROW).then_some(level)
    }

    /// Whether the last frame had a pitch and stood out, for however short.
    pub(crate) fn is_pitched(&self) -> bool {
        self.voiced > 0
    }

    /// The quietest of the last frames, in dBFS.
    fn floor(&self) -> f32 {
        self.levels.iter().copied().fold(f32::INFINITY, f32::min)
    }

    /// Whether the latest audio repeats itself as a voice does.
    fn has_pitch(&self) -> bool {
        let now = &self.recent[LONGEST..];
        let power = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>();
        let ours = power(now);
        (SHORTEST..=LONGEST).any(|lag| {
            let before = &self.recent[LONGEST - lag..][..STRETCH];
            let both: f32 = now.iter().zip(before).map(|(a, b)| a * b).sum();
            // Compared squared, to spare the root.
            both > 0.0 && both * both > ALIKE * ALIKE * ours * power(before)
        })
    }
}
