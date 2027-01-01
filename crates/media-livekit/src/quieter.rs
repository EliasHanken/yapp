//! What someone shares steps back while people talk, and so does the room while someone talks
//! aside to you; both come back once they're done
//! (docs/plans/2026-12-26-listen-together.md, section 3). On your side only: nobody else
//! hears a difference, and nothing is asked of whoever shares or talks.
//!
//! Two ends, both in libwebrtc's playout, so they're in step with what you hear:
//! - [`Talk`], on each voice you hear, says that someone talks. It goes by the voice itself
//!   ([`crate::even`] listens for it anyway), so typing or a fan don't count, and it needs
//!   [`ENOUGH`] of it, so a cough doesn't. Whoever is silent for you doesn't either.
//! - [`StepBack`], on each share you hear, turns it down by [`BACK`], and up again
//!   [`WAITS`] after the last word. It only ever turns down, on top of the volume you chose.
//!   [`MakeRoom`], on each voice that speaks to the room, does the same by [`ROOM_BACK`], and
//!   only for what's said aside to you. What's said aside is never turned down.
//!
//! Nobody says that they stopped talking: what steps back counts its own frames since it last
//! heard that somebody did. So someone who leaves in the middle of a word keeps nothing down.
//!
//! Whoever plays their music through loudspeakers has it in their microphone too, and it
//! would turn itself down for everyone. So the voice of who shares counts only if it isn't
//! much fainter than what they share ([`FAINTER`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How far a share steps back, in dB: to a quarter of your volume for it. Still there, and
/// out of the way.
const BACK: f32 = -12.0;
/// How far the room's voices step back for what's said aside to you, in dB: to half. You still
/// follow the room, and the one who leans over to you is the louder.
const ROOM_BACK: f32 = -6.0;
/// How fast it goes down and comes back, in dB for each frame of 10 ms: all of a share's in
/// 0.15 s and in 1.5 s, and the room's in half of that.
const DOWN: f32 = 0.8;
const UP: f32 = 0.08;
/// How long after the last word it begins to come back, in frames: 1.5 s, longer than most
/// people take between two sentences, so it doesn't pump. It's all back 3 s after.
const WAITS: u32 = 150;

/// Without a frame for this long, a share or a voice was closed, or paused: what was said meanwhile, or
/// before, is nothing to step back for once it's there again.
const AWAY: Duration = Duration::from_millis(500);

/// How many frames of a voice make talking. The first is heard after 40 ms of voice
/// ([`crate::even`]), so this is 0.1 s.
const ENOUGH: u8 = 7;
/// So many frames without a voice take back one of those with: what's said in short words
/// adds up, and what's heard now and then doesn't.
const FORGETS: u8 = 5;
/// After so many frames of theirs without one of a share, nobody listens for a voice.
const UNHEARD: u8 = 50;

/// The voice of who shares counts down to so far below their share, in dB. What a
/// microphone hears of loudspeakers in the room is fainter.
const FAINTER: f32 = 14.0;
/// How long that share counts after it was that loud, in dB for each frame: it reaches the
/// microphone, and us, at another moment than what's shared.
const FADES: f32 = 0.2;
/// What silence measures, in dBFS.
const SILENCE: f32 = -90.0;

/// What everyone's voices and shares in a call know of each other.
#[derive(Debug, Default)]
pub(crate) struct Quieter {
    on: AtomicBool,
    /// Goes up with each frame in which someone you hear talks.
    talked: AtomicU32,
    /// Goes up with each frame in which someone talks aside to you.
    aside: AtomicU32,
    /// Goes up with each frame of a share you hear.
    shared: AtomicU32,
    /// By the sharer's identity.
    shares: Mutex<HashMap<String, Arc<Sent>>>,
}

impl Quieter {
    /// Shares step back from now on, or no longer; at once, in a call too.
    pub(crate) fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Another call: nobody shares yet.
    pub(crate) fn start_afresh(&self) {
        self.lock().clear();
    }

    /// For one track of the voice of `identity`, which says things `aside` to you or speaks to
    /// the room.
    pub(crate) fn talk(self: &Arc<Self>, identity: &str, aside: bool) -> Talk {
        Talk {
            aside,
            quieter: self.clone(),
            theirs: Theirs::new(self.sent_by(identity)),
            shared: self.shared.load(Ordering::Relaxed),
            unheard: UNHEARD,
            voiced: 0,
            without: 0,
        }
    }

    /// For the sound of a share of `identity`.
    pub(crate) fn step_back(self: &Arc<Self>, identity: &str) -> StepBack {
        StepBack {
            sent: self.sent_by(identity),
            down: Down::by(BACK, self.talked.load(Ordering::Relaxed)),
            quieter: self.clone(),
        }
    }

    /// For one track of a voice that speaks to the room.
    pub(crate) fn make_room(self: &Arc<Self>) -> MakeRoom {
        MakeRoom {
            down: Down::by(ROOM_BACK, self.aside.load(Ordering::Relaxed)),
            quieter: self.clone(),
        }
    }

    fn sent_by(&self, identity: &str) -> Arc<Sent> {
        self.lock().entry(identity.to_owned()).or_default().clone()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<Sent>>> {
        self.shares.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Notices that someone you hear talks.
#[derive(Debug)]
pub(crate) struct Talk {
    quieter: Arc<Quieter>,
    /// They say it aside to you.
    aside: bool,
    theirs: Theirs,
    /// [`Quieter::shared`] as of the last frame, and how many there were since it went up.
    shared: u32,
    unheard: u8,
    /// Frames of voice lately, up to [`ENOUGH`].
    voiced: u8,
    /// Frames without since.
    without: u8,
}

impl Talk {
    /// Whether anyone needs to know of the next frame, as you hear a share, or it's said aside
    /// to you: if not, nothing has to listen for a voice. To be asked once for each frame.
    pub(crate) fn is_wanted(&mut self) -> bool {
        if self.aside {
            return true;
        }
        let shared = self.quieter.shared.load(Ordering::Relaxed);
        self.unheard = match std::mem::replace(&mut self.shared, shared) == shared {
            true => self.unheard.saturating_add(1),
            false => 0,
        };
        if self.unheard == UNHEARD {
            self.voiced = 0;
        }
        self.quieter.is_on() && self.unheard < UNHEARD
    }

    /// One frame of them that you hear, with a voice this loud in it (in dBFS), if any.
    pub(crate) fn hear(&mut self, voice: Option<f32>) {
        let theirs = self.theirs.next();
        if voice.is_some_and(|loud| loud > theirs - FAINTER) {
            self.voiced = (self.voiced + 1).min(ENOUGH);
            self.without = 0;
            if self.voiced == ENOUGH {
                self.quieter.talked.fetch_add(1, Ordering::Relaxed);
                if self.aside {
                    self.quieter.aside.fetch_add(1, Ordering::Relaxed);
                }
            }
        } else {
            self.without += 1;
            if self.without == FORGETS {
                self.without = 0;
                self.voiced = self.voiced.saturating_sub(1);
            }
        }
    }
}

/// Turns one share down while people talk.
#[derive(Debug)]
pub(crate) struct StepBack {
    quieter: Arc<Quieter>,
    sent: Arc<Sent>,
    down: Down,
}

impl StepBack {
    /// How much of your volume the frame played `now`, that came as `samples`, ends at, from 0
    /// to 1.
    pub(crate) fn next(&mut self, now: Instant, samples: &[i16]) -> f32 {
        let on = self.quieter.is_on();
        // Off too: their microphone may hear it while they talk aside.
        self.sent.frame(loudness(samples));
        if on {
            self.quieter.shared.fetch_add(1, Ordering::Relaxed);
        }
        let talked = self.quieter.talked.load(Ordering::Relaxed);
        self.down.next(now, on, talked)
    }
}

/// Turns one voice that speaks to the room down while someone talks aside to you.
#[derive(Debug)]
pub(crate) struct MakeRoom {
    quieter: Arc<Quieter>,
    down: Down,
}

impl MakeRoom {
    /// How much of your volume for them the frame played `now` ends at, from 0 to 1.
    pub(crate) fn next(&mut self, now: Instant) -> f32 {
        let aside = self.quieter.aside.load(Ordering::Relaxed);
        self.down.next(now, true, aside)
    }
}

/// How far down something is, and when it comes back.
#[derive(Debug)]
struct Down {
    /// How far it steps back, in dB.
    by: f32,
    /// How many frames of talk there had been as of its last one.
    talked: u32,
    /// Frames until it may come back.
    waits: u32,
    /// How far it's down now, in dB.
    at: f32,
    /// When its last frame was.
    played: Option<Instant>,
}

impl Down {
    fn by(by: f32, talked: u32) -> Self {
        Down {
            by,
            talked,
            waits: 0,
            at: 0.0,
            played: None,
        }
    }

    /// The gain at the end of the frame played `now`, from 0 to 1: there have been `talked`
    /// frames of talk, and it steps back for them if it's `on`.
    fn next(&mut self, now: Instant, on: bool, talked: u32) -> f32 {
        let last = self.played.replace(now);
        if last.is_none_or(|last| now.saturating_duration_since(last) > AWAY) {
            (self.talked, self.waits, self.at) = (talked, 0, 0.0);
        }
        let talks = std::mem::replace(&mut self.talked, talked) != talked;
        self.waits = match (on, talks) {
            (false, _) => 0,
            (true, true) => WAITS,
            (true, false) => self.waits.saturating_sub(1),
        };
        let to = if self.waits > 0 { self.by } else { 0.0 };
        self.at += (to - self.at).clamp(-DOWN, UP);
        10_f32.powf(self.at / 20.0)
    }
}

/// How loud what one person shares comes: written by the share's frames, read by their
/// voice's.
#[derive(Debug, Default)]
struct Sent(AtomicU64);

impl Sent {
    /// One more frame, this loud, in dBFS.
    fn frame(&self, loud: f32) {
        let frames = (self.0.load(Ordering::Relaxed) >> 32) as u32;
        let next = u64::from(frames.wrapping_add(1)) << 32 | u64::from(loud.to_bits());
        self.0.store(next, Ordering::Relaxed);
    }

    /// How many frames there were, and how loud the last one was.
    fn last(&self) -> (u32, f32) {
        let last = self.0.load(Ordering::Relaxed);
        ((last >> 32) as u32, f32::from_bits(last as u32))
    }
}

/// What someone shares, as their own voice sees it.
#[derive(Debug)]
struct Theirs {
    sent: Arc<Sent>,
    /// The frames there had been when it last looked.
    frames: u32,
    /// How loud it was lately, in dBFS.
    lately: f32,
}

impl Theirs {
    fn new(sent: Arc<Sent>) -> Self {
        Theirs {
            frames: sent.last().0,
            sent,
            lately: SILENCE,
        }
    }

    /// How loud it was lately, one frame later. A share that's closed or over sends no more
    /// frames, and is forgotten.
    fn next(&mut self) -> f32 {
        let (frames, loud) = self.sent.last();
        let now = match std::mem::replace(&mut self.frames, frames) == frames {
            true => SILENCE,
            false => loud,
        };
        self.lately = (self.lately - FADES).max(now).max(SILENCE);
        self.lately
    }
}

/// How loud `samples` are, in dBFS.
fn loudness(samples: &[i16]) -> f32 {
    let power: f32 = samples.iter().map(|s| f32::from(*s).powi(2)).sum();
    let mean = power / samples.len().max(1) as f32;
    (10.0 * (mean / 32_768_f32.powi(2)).log10()).max(SILENCE)
}

#[cfg(test)]
mod tests;
