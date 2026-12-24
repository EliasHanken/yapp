//! Your voice, near the microphone, and the people around you, further off. After noise
//! suppression, which keeps speech and so keeps theirs too:
//! - **A steady volume.** One level says how loud you usually are at this microphone. You
//!   are turned up from it, by the same amount in every pause, so nothing pumps. It's
//!   kept for the next call ([`yapp_client_core::call::VoiceLevel`]): one number.
//! - **With Strong, talk from further off is turned down**, softly and never to silence:
//!   by at most [`judge::DOWN`] dB. Two things must both say it's not you: it's well below
//!   your level, and it echoes as a voice across a room does ([`echo`]). When either
//!   isn't sure, it stays as it is. [`judge`] decides.
//! - **A little of the raw voice under yours** while you talk ([`UNDER`]), which fills in
//!   what the model takes out of a voice by mistake.
//! - **A line you set yourself** instead of all that judging ([`line`]), with any preset:
//!   under it you send silence.
//!
//! It adds no delay: Strong's result comes 30 ms after the microphone's sound, and what
//! the microphone hears opens it that much ahead. It works in place, on the audio thread,
//! and doesn't allocate but in [`Near::configure`].
//!
//! Measured in docs/research/only-your-voice.md.

mod echo;
mod judge;
mod levels;
mod line;

use yapp_client_core::call::VoiceLevel;

use crate::even::{Hearing, Turn};
use echo::Echo;
use judge::{Heard, Judge};
use line::Line;

/// The most a call turns you up, in dB: with the listener's levelling (`crate::even`),
/// enough for a very quiet microphone (-40 dBFS). More would lift the room with it.
pub(crate) const IN_A_CALL: f32 = 12.0;
/// The most a recording does: whoever plays it has no levelling to do the rest.
pub(crate) const RECORDED: f32 = 20.0;

/// How loud you go out, in dBFS, as [`levels`] measures you: your louder moments, so that
/// your voice as a whole is where the listener's levelling wants it.
const AIM: f32 = -18.0;
/// How fast you are turned up and down, in dB for each frame of your voice: about 3 dB
/// for each second of talking up, and quickly down, as too loud is worse.
const UP: f32 = 0.06;
const DOWN: f32 = 0.3;
/// How much of the raw voice goes under yours: 24 dB down.
const UNDER: f32 = 0.063;
/// How much of the way to that, or back, it goes for each 48 kHz sample: about 10 ms.
const UNDER_EASE: f32 = 0.002;
/// Turning someone down again takes about 30 ms: this much of the way for each frame.
/// Turning up takes one frame, or a word's start would be lost.
const EASE_DOWN: f32 = 0.3;

/// This many frames of nothing at all, not even noise, and the microphone was shut or
/// muted: 0.3 s.
const SHUT: u32 = 30;

/// How a frame is to be treated.
#[derive(Debug, Clone, Copy)]
pub(crate) struct How {
    /// Turn down the people around you: with Strong.
    pub(crate) only_you: bool,
    /// Send silence under this, in dBFS, instead.
    pub(crate) silent_below: Option<i8>,
    /// How much later than what the microphone heard the frame is, in samples; `None` if
    /// that isn't known to the sample, and then no raw voice goes under it.
    pub(crate) late: Option<usize>,
}

pub(crate) struct Near {
    /// The most it turns you up, in dB.
    most: f32,
    rate: u32,
    hearing: Hearing,
    echo: Echo,
    judge: Judge,
    /// How much you're turned up, in dB.
    volume: f32,
    /// The gain the last frame ended at.
    gain: f32,
    turn: Turn,
    /// What the microphone heard lately, the newest last: as much as a frame can be late.
    past: Vec<f32>,
    /// The share of it under the voice now.
    under: f32,
    line: Line,
    /// Frames of nothing at all until now.
    shut: u32,
    /// One frame as 16-bit PCM.
    pcm: Vec<i16>,
}

impl Near {
    /// Turns you up by at most `most` dB, once it's [configured](Self::configure).
    pub(crate) fn new(most: f32) -> Self {
        Near {
            most,
            rate: 0,
            hearing: Hearing::default(),
            echo: Echo::default(),
            judge: Judge::default(),
            volume: 0.0,
            gain: 1.0,
            turn: Turn::default(),
            past: Vec::new(),
            under: 0.0,
            line: Line::default(),
            shut: 0,
            pcm: Vec::new(),
        }
    }

    /// The sound is at `rate` from now on. What's known of your level stays. Allocates:
    /// not per frame.
    pub(crate) fn configure(&mut self, rate: u32) {
        let frame = (rate / 100) as usize;
        self.rate = rate;
        self.pcm = vec![0; frame];
        self.past = vec![0.0; frame * (judge::AHEAD + 1)];
        self.under = 0.0;
        self.hearing = Hearing::default();
        self.echo = Echo::at(rate);
    }

    /// Another microphone, at which you're usually this loud, if that's known: right from
    /// its first word, then. What was learned at the last one is forgotten.
    pub(crate) fn new_microphone(&mut self, level: Option<VoiceLevel>) {
        let level = level.map(|l| f32::from(l.db()));
        self.judge = Judge::knowing(level);
        self.volume = level.map_or(0.0, |level| self.wanted(level));
        self.gain = 10_f32.powf(self.volume / 20.0);
    }

    /// How loud you are at this microphone, in dBFS, once that's worth keeping.
    pub(crate) fn level(&self) -> Option<f32> {
        self.judge.sure_level()
    }

    /// The loudest of the last frame before the line you set, in PCM: what a meter with
    /// that line on it should show.
    pub(crate) fn before_the_line(&self) -> f32 {
        self.line.heard()
    }

    /// The microphone was shut, or stopped, until now: what comes next is you, as nobody
    /// opens it for someone else.
    pub(crate) fn opened(&mut self) {
        self.judge.opened();
    }

    /// One 10 ms mono frame, scaled as 16-bit PCM, in place: `heard` as the microphone
    /// gave it, `samples` after noise suppression. A frame that isn't 10 ms passes as it is.
    pub(crate) fn process(&mut self, heard: &[f32], samples: &mut [f32], how: How) {
        let frame = self.pcm.len();
        if frame == 0 || samples.len() != frame || heard.len() != frame {
            return;
        }
        self.past.copy_within(frame.., 0);
        let newest = self.past.len() - frame;
        self.past[newest..].copy_from_slice(heard);
        to_pcm(samples, &mut self.pcm);
        if heard.iter().all(|s| *s == 0.0) {
            self.shut = self.shut.saturating_add(1);
        } else if std::mem::take(&mut self.shut) >= SHUT {
            self.opened();
        }

        let voice = self.hearing.hear(self.rate, 1, &self.pcm);
        let echo = how.only_you.then(|| {
            self.echo.hear(samples);
            &self.echo
        });
        let heard = Heard {
            raw: level(heard),
            clean: level(samples),
            voice,
            pitched: self.hearing.is_pitched(),
        };
        let said = self.judge.hear(heard, echo);
        if said.is_yours
            && let Some(level) = self.judge.level()
        {
            self.volume += (self.wanted(level) - self.volume).clamp(-DOWN, UP);
        }
        let down = match how.only_you && how.silent_below.is_none() {
            true => said.down,
            false => 0.0,
        };
        let talking = how.only_you && said.you_talk && down == 0.0;
        self.put_under(if talking { how.late } else { None }, how.late);

        let wanted = 10_f32.powf((self.volume - down) / 20.0);
        let to = match wanted > self.gain {
            true => wanted,
            false => self.gain + (wanted - self.gain) * EASE_DOWN,
        };
        self.turn.turn(self.gain, to, 1, &mut self.pcm);
        self.gain = to;
        for (s, p) in samples.iter_mut().zip(&self.pcm) {
            *s = f32::from(*p);
        }
        self.line.hold(how.silent_below, samples);
    }

    /// Puts a little of what the microphone heard, `late` samples ago, under the frame:
    /// eased in while `on`, and out when not.
    fn put_under(&mut self, on: Option<usize>, late: Option<usize>) {
        let to = if on.is_some() { UNDER } else { 0.0 };
        let frame = self.pcm.len();
        let Some(from) = late.and_then(|late| (self.past.len() - frame).checked_sub(late)) else {
            self.under = 0.0;
            return;
        };
        if to == 0.0 && self.under < UNDER / 100.0 {
            self.under = 0.0;
            return;
        }
        for (p, raw) in self.pcm.iter_mut().zip(&self.past[from..]) {
            self.under += (to - self.under) * UNDER_EASE;
            *p = pcm(f32::from(*p) + raw * self.under);
        }
    }

    /// How much someone at `level` is turned up, in dB.
    fn wanted(&self, level: f32) -> f32 {
        (AIM - level).clamp(0.0, self.most)
    }

    /// One that panics on every 48 kHz frame.
    #[cfg(test)]
    pub(crate) fn that_panics() -> Self {
        let mut near = Near::new(IN_A_CALL);
        near.configure(48_000);
        near.past.clear();
        near
    }
}

fn pcm(sample: f32) -> i16 {
    sample.round().clamp(-32_768.0, 32_767.0) as i16
}

fn to_pcm(samples: &[f32], to: &mut [i16]) {
    for (p, s) in to.iter_mut().zip(samples) {
        *p = pcm(*s);
    }
}

/// How loud a frame scaled as 16-bit PCM is, in dBFS.
fn level(samples: &[f32]) -> f32 {
    let power = samples.iter().map(|s| (s / 32_768.0).powi(2)).sum::<f32>();
    (10.0 * (power / samples.len() as f32).log10()).max(levels::SILENCE)
}
