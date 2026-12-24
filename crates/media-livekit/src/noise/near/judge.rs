//! Decides, frame by frame, whether talk is yours or from the people around you, and how
//! far to turn it down.
//!
//! Being unsure always means: leave it as it is. A frame is turned down only when it's
//! well under your level, and over the level others were heard at by no more than a
//! little, and it echoes, and nothing lately said it might be you after all. Any one of
//! these opens it again at once: loud enough; the microphone hears something loud coming
//! (Strong's result is [`AHEAD`] frames late); talk without a pitch, as whispering is;
//! talk that sounds dry.
//!
//! What it learned can be wrong. It mends itself:
//! - your level too low: it rises within about two seconds of your talking;
//! - too high (you moved, or the system's volume changed): after [`SOFTER`] frames of dry
//!   talk under it, about ten seconds of yours, it falls to that;
//! - you moved so far off that you echo as the others do: after [`FORGET`] frames without
//!   a near voice, some minutes of talk, your level is forgotten, for the next call too,
//!   and nobody is turned down until there is one. Not sooner, as people may go on around
//!   you while you only listen; and they aren't taken for you before as long again. The
//!   same goes, for either reason, where nothing tells how talk echoes;
//! - someone else spoke first: they're taken for you only after a while ([`FIRST`]), and
//!   once you talk it rises.

use super::echo::{Echo, Room};
use super::levels::{Crowd, Loudness, SILENCE};

/// How many frames earlier the microphone hears what Strong gives.
pub(super) const AHEAD: usize = 3;

/// The most others are turned down, in dB: clearly softer, and still there if it was you.
pub(super) const DOWN: f32 = 12.0;
/// How much further down each dB under the threshold goes, and where that starts.
const RATIO: f32 = 2.0;
const AT_ONCE: f32 = 2.0;

/// Talk this little under your level, in dB, is as loud as you.
const NEAR: f32 = 5.0;
/// While you talk, and this long after in frames, softer talk is you too: this much
/// softer at most, in dB.
const GOING_ON: u32 = 80;
const SOFTER_WORDS: f32 = 12.0;
/// Others are listened for only this long after you, in frames.
const AFTER_YOU: u32 = 100;
/// Frames of others until it's sure how loud they are.
const SURE: f32 = 50.0;
/// Where the threshold is between them and you: this share of the way, and this many dB
/// at least and at most.
const BETWEEN: f32 = 0.35;
const OVER_THEM: (f32, f32) = (2.0, 4.0);

/// How long it stays open after what sounded like you, in frames.
const HOLD: u32 = 80;
/// And after the microphone was opened: whoever opens it is about to talk.
const OPENED: u32 = 200;
/// And after something loud is coming, or a whisper.
const COMING: u32 = 5;
const WHISPER: u32 = 40;
/// How far over the threshold the microphone's own sound must be to open it, in dB: it
/// has the room's noise on it.
const RAW_OVER: f32 = 5.0;

/// Frames of echoing talk with an unknown microphone before it's taken for you.
const FIRST: u32 = 200;
const SOFTER: f32 = 300.0;
const FORGET: u32 = 6_000;
/// This much of your talk in between, in frames, and softer talk is counted afresh.
const YOU_AGAIN: u32 = 20;

/// Frames of your talk before your level is kept for next time: a few sentences.
const WORTH_KEEPING: f32 = 200.0;

/// Quieter than this there's nobody, in dBFS.
const NOBODY: f32 = -58.0;
/// Frames of nobody after which what was heard before says nothing about who comes, and
/// after which it's open again.
const PAUSE: u32 = 150;
const QUIET: u32 = 500;

/// One look at how dry the talk is for each so many frames of voice.
const LOOK_EVERY: u32 = 5;
/// "Lately", in frames: 0.4 s.
const LATELY: usize = 40;
/// So many of them sounding, and next to none with a pitch, is whispering.
const WHISPERED: usize = 28;
const PITCHED: usize = 2;

/// What there is to hear in a frame. Levels in dBFS.
pub(super) struct Heard {
    /// The microphone's own.
    pub(super) raw: f32,
    /// After noise suppression.
    pub(super) clean: f32,
    /// How loud the voice in it is, if there's one.
    pub(super) voice: Option<f32>,
    pub(super) pitched: bool,
}

/// What was decided on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Said {
    /// It's your voice, at a known level: the volume may follow it.
    pub(super) is_yours: bool,
    /// The talk echoes as someone's across the room does.
    pub(super) echoes: bool,
    /// You're in the middle of talking.
    pub(super) you_talk: bool,
    /// Turn it down by this much, in dB.
    pub(super) down: f32,
}

/// How a frame sounded.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Sounded {
    #[default]
    Silent,
    /// Without a pitch.
    Breathy,
    Pitched,
}

#[derive(Debug)]
pub(super) struct Judge {
    you: Loudness,
    others: Crowd,
    /// Dry talk under your level: you, if it goes on.
    softer: Loudness,
    /// Frames of yours since `softer` was started.
    you_again: u32,
    room: Room,
    /// Frames of voice, for [`LOOK_EVERY`].
    voiced: u32,
    /// Frames since you were last heard, and frames of others' voice since.
    since: u32,
    away: u32,
    /// Frames of echoing talk before anything was known.
    unsure: u32,
    /// Your level was known, and forgotten.
    forgotten: bool,
    /// Frames of nobody.
    nobody: u32,
    /// The last frames' levels, averaged over [`AHEAD`] of them to compare.
    clean: [f32; LATELY],
    raw: [f32; AHEAD],
    sounded: [Sounded; LATELY],
    at: usize,
    /// Frames it still stays open.
    open: u32,
    /// How far it's turned down now, in dB.
    down: f32,
}

impl Default for Judge {
    fn default() -> Self {
        Judge::knowing(None)
    }
}

impl Judge {
    /// Of someone who usually is at `level` dBFS, if that's known.
    pub(super) fn knowing(level: Option<f32>) -> Judge {
        Judge {
            you: level.map_or(Loudness::UNKNOWN, Loudness::known),
            others: Crowd::default(),
            softer: Loudness::UNKNOWN,
            you_again: 0,
            room: Room::default(),
            voiced: 0,
            since: u32::MAX,
            away: 0,
            unsure: 0,
            forgotten: false,
            nobody: 0,
            clean: [SILENCE; LATELY],
            raw: [SILENCE; AHEAD],
            sounded: [Sounded::Silent; LATELY],
            at: 0,
            open: 0,
            down: 0.0,
        }
    }

    /// How loud you are, in dBFS, once that's known.
    pub(super) fn level(&self) -> Option<f32> {
        self.you.is_known().then(|| self.you.db())
    }

    /// The same once it comes from enough talk to be worth keeping.
    pub(super) fn sure_level(&self) -> Option<f32> {
        (self.you.frames() >= WORTH_KEEPING).then(|| self.you.db())
    }

    /// Whether your level was forgotten, and nothing is known instead yet.
    pub(super) fn has_forgotten(&self) -> bool {
        self.forgotten && self.you.frames() < WORTH_KEEPING
    }

    /// Nobody near was heard for long: what was known says nothing of who is here now.
    fn forget(&mut self) {
        *self = Judge {
            forgotten: true,
            clean: self.clean,
            raw: self.raw,
            sounded: self.sounded,
            at: self.at,
            ..Judge::knowing(None)
        };
    }

    /// Whoever talks now opened the microphone to do so: it stays open for a while.
    pub(super) fn opened(&mut self) {
        self.room.forget_looks();
        self.open = self.open.max(OPENED);
        self.down = 0.0;
    }

    /// One frame. Without `echo` nobody is told apart by it: then all talk is taken for
    /// yours, as nothing is turned down either.
    pub(super) fn hear(&mut self, heard: Heard, echo: Option<&Echo>) -> Said {
        self.at = (self.at + 1) % LATELY;
        self.clean[self.at] = heard.clean;
        self.raw[self.at % AHEAD] = heard.raw;
        let now = self.now();
        self.sounded[self.at] = match (heard.pitched, now > NOBODY) {
            (true, _) => Sounded::Pitched,
            (false, true) => Sounded::Breathy,
            (false, false) => Sounded::Silent,
        };
        self.nobody = match now > NOBODY {
            true => 0,
            false => self.nobody.saturating_add(1),
        };
        if echo.is_none() || self.nobody > PAUSE {
            self.room.forget_looks();
        }
        let is_yours = self.learn(heard.voice, echo);
        self.judge(now, heard.voice.is_some());
        Said {
            is_yours,
            echoes: self.room.echoes(6),
            you_talk: self.since < GOING_ON,
            down: self.down,
        }
    }

    /// How loud it's now, in dBFS: over 30 ms, so a click isn't talk.
    fn now(&self) -> f32 {
        let last = (0..AHEAD).map(|back| self.clean[(self.at + LATELY - back) % LATELY]);
        last.sum::<f32>() / AHEAD as f32
    }

    /// Learns from a frame's `voice` whose it is; whether it's yours, at a known level.
    fn learn(&mut self, voice: Option<f32>, echo: Option<&Echo>) -> bool {
        let is_near = voice.is_some_and(|v| v > self.you.db() - NEAR)
            && !(self.you.is_known() && self.room.echoes(6));
        if self.since == GOING_ON {
            // Whoever talks next may be someone else.
            self.room.forget_looks();
        }
        self.since = match is_near {
            true => 0,
            false => self.since.saturating_add(1),
        };
        let Some(voice) = voice else {
            return false;
        };
        self.voiced = self.voiced.wrapping_add(1);
        let look = echo.filter(|_| self.voiced.is_multiple_of(LOOK_EVERY));
        let look = look.map(Echo::dryness);
        if let Some(look) = look {
            self.room.look(look);
        }
        let is_yours = match self.you.is_known() {
            true => is_near || self.since < GOING_ON && voice > self.you.db() - SOFTER_WORDS,
            false => {
                // Someone across the room may talk first: wait a while for you.
                let echoes = self.room.echoes(6);
                self.unsure += u32::from(echoes);
                !echoes || self.unsure >= if self.forgotten { FORGET } else { FIRST }
            }
        };
        if is_yours {
            self.you.hear(voice);
            if let Some(look) = look
                && voice > self.you.db() - 8.0
            {
                self.room.is_yours(look);
            }
            if is_near {
                self.away = 0;
                self.you_again += 1;
                if self.you_again >= YOU_AGAIN {
                    self.softer = Loudness::UNKNOWN;
                }
            }
        } else if self.since > AFTER_YOU {
            self.away = self.away.saturating_add(1);
            if self.room.echoes_for_long() {
                self.others.hear(voice);
            } else if self.room.is_surely_dry() {
                self.you_again = 0;
                self.softer.hear(voice);
                if self.softer.frames() > SOFTER {
                    self.you = Loudness::anew(self.softer.db());
                    self.softer = Loudness::UNKNOWN;
                    self.away = 0;
                }
            }
            if self.away > FORGET {
                self.forget();
            }
        }
        is_yours && self.you.is_known()
    }

    /// Whether what sounds at `now` dBFS stays as it is, and if not, how far down it goes.
    fn judge(&mut self, now: f32, is_voice: bool) {
        self.open = self.open.saturating_sub(1);
        let Some(threshold) = self.threshold() else {
            self.open = self.open.max(HOLD);
            self.down = 0.0;
            return;
        };
        let raw = self.raw.iter().sum::<f32>() / AHEAD as f32;
        let count = |what| self.sounded.iter().filter(|s| **s == what).count();
        if now > threshold || self.room.may_be_near() {
            self.open = self.open.max(HOLD);
        }
        if raw > threshold + RAW_OVER {
            self.open = self.open.max(COMING);
        }
        if count(Sounded::Breathy) >= WHISPERED && count(Sounded::Pitched) <= PITCHED {
            self.open = self.open.max(WHISPER);
        }
        if self.open > 0 || self.nobody > QUIET {
            self.down = 0.0;
        } else if self.down > 0.0 || is_voice && self.room.echoes(3) {
            // As far as their loudest lately says, and no less until it opens: it doesn't
            // go up and down with their words.
            let loudest = self.clean.iter().copied().fold(SILENCE, f32::max);
            let down = (threshold - loudest) * RATIO + AT_ONCE;
            self.down = self.down.max(down.clamp(0.0, DOWN));
        }
    }

    /// Talk under this, in dBFS, may be others'. `None`: nobody's turned down, as it isn't
    /// known how loud you or they are, or they're as loud as you.
    fn threshold(&self) -> Option<f32> {
        if !self.you.is_known() || self.others.frames() < SURE || !self.room.can_tell() {
            return None;
        }
        let (you, others) = (self.you.db(), self.others.db());
        let over = ((you - others) * BETWEEN).clamp(OVER_THEM.0, OVER_THEM.1);
        (others < you - NEAR).then(|| (others + over).min(you - NEAR))
    }
}
