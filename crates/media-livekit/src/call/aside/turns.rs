//! How the room and those you talk aside to take turns with your voice.
//!
//! The one track opens before the other closes, both on silence, and what you say meanwhile
//! is held back (measured in docs/plans/2026-12-22-side-talk.md). The gate sees to it that
//! no sound is let by too early ([`crate::gate`]); here is when what is next.
//!
//! While the key is down the room hears nothing, whatever becomes of the other track: if
//! nobody can be reached, nobody hears you.

use std::time::{Duration, Instant};

use super::super::microphone::{Microphone, On, Turn};
use crate::direct::Direct;
use crate::gate::Feed;

/// The room hears you again this long after you let go, so the end of a word doesn't slip
/// out.
const AGAIN: Duration = Duration::from_millis(300);

/// A microphone that gives nothing for so long has stopped: there's no silence to wait for.
const STOPPED: Duration = Duration::from_millis(250);

/// What you say is held back this long for those who aren't ready. Then it's gone: the rest
/// of what you say would come as late.
const HELD: Duration = Duration::from_secs(1);

/// How long what you say aside may go out without looking again whether it still may. Coming
/// back after a lost connection takes longer, and only then might others get it.
const LENT: Duration = Duration::from_millis(60);

/// How often to look while waiting for silence, and while you talk.
const SOON: Duration = Duration::from_millis(2);
const LOOK: Duration = Duration::from_millis(20);

/// How it stands with the track for those you talk aside to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Way {
    /// It's in the room, and all those you chose may have it.
    pub(super) there: bool,
    /// Nobody else may have it, as the media server knows.
    pub(super) theirs_alone: bool,
    /// Someone has it.
    pub(super) taken: bool,
}

impl Way {
    pub(super) fn is_open(self) -> bool {
        self.there && self.theirs_alone
    }
}

pub(super) struct Turns {
    microphone: Microphone,
    direct: Direct,
    step: Step,
    /// The track for a few shut without enough silence in it, as the microphone had stopped:
    /// it still carries the end of what was said.
    carries: bool,
}

#[derive(Debug, Clone, Copy)]
enum Step {
    /// The room hears you, unless you're muted.
    Room,
    /// Nobody does. What you say is held back since then; `None` once that took too long.
    Held(Option<Instant>, Stopped),
    /// Those you chose do. Since when it's held up, if it is.
    Aside(Option<Instant>),
    /// What's held back still goes to them, unless they were `lost`.
    RunningOut {
        let_go: Instant,
        stopped: Stopped,
        lost: bool,
    },
    /// Nobody does, until then.
    Back(Instant),
}

/// Whether the microphone gives anything.
#[derive(Debug, Clone, Copy)]
struct Stopped {
    pieces: u64,
    since: Instant,
}

impl Stopped {
    fn from(pieces: u64, since: Instant) -> Self {
        Stopped { pieces, since }
    }

    fn is_so(&mut self, pieces: u64, now: Instant) -> bool {
        if pieces != self.pieces {
            *self = Stopped::from(pieces, now);
        }
        now.saturating_duration_since(self.since) >= STOPPED
    }
}

impl Turns {
    pub(super) fn new(microphone: Microphone, direct: Direct) -> Self {
        Turns {
            microphone,
            direct,
            step: Step::Room,
            carries: false,
        }
    }

    /// Nobody new may have the track for a few there is: it has to be another.
    pub(super) fn needs_another(&self) -> bool {
        self.carries && matches!(self.step, Step::Room | Step::Held(..) | Step::Back(_))
    }

    /// The one there was is out of use for good.
    pub(super) fn has_another(&mut self) {
        self.carries = false;
    }

    /// You're heard aside now, or would be if you said something.
    pub(super) fn is_aside(&self) -> bool {
        matches!(self.step, Step::Aside(None)) && self.microphone.is_handed_to_few()
    }

    /// The key went down: from here on the room hears nothing of you.
    pub(super) fn key_down(&mut self, now: Instant) {
        if matches!(self.step, Step::Room | Step::Back(_)) {
            self.hold(now);
        }
    }

    /// Fewer may hear what you say next: it waits until it's sure who gets it.
    pub(super) fn wait(&self) {
        self.microphone.gate().take_back();
    }

    /// Someone was chosen who wasn't before. What you said until now isn't for them: what of
    /// it is still held back is gone.
    pub(super) fn someone_new(&mut self, now: Instant) {
        match self.step {
            Step::Held(..) => self.microphone.gate().forget_line(),
            Step::Aside(_) | Step::RunningOut { lost: false, .. } => self.lose_them(now),
            Step::Room | Step::RunningOut { lost: true, .. } | Step::Back(_) => {}
        }
    }

    /// Whether nothing you said is on its way any more, so whoever gets the track now hears
    /// nothing of it.
    pub(super) fn may_let_in(&self) -> bool {
        match self.step {
            _ if self.carries || !self.microphone.is_emptied() => false,
            Step::Room | Step::Back(_) => true,
            Step::Held(..) => self.microphone.gate().is_quiet() || !self.microphone.is_open(),
            Step::Aside(_) | Step::RunningOut { .. } => false,
        }
    }

    /// The `key` is down or up, and there's this `way` to them: does what's next. When to
    /// come back, unless something changes before.
    pub(super) fn go_on(&mut self, key: bool, way: Way, now: Instant) -> Option<Duration> {
        loop {
            let before = std::mem::discriminant(&self.step);
            let wait = self.step_on(key, way, now);
            if std::mem::discriminant(&self.step) == before {
                return wait;
            }
        }
    }

    fn step_on(&mut self, key: bool, way: Way, now: Instant) -> Option<Duration> {
        let gate = self.microphone.gate();
        match &mut self.step {
            Step::Room => {
                if key {
                    self.key_down(now);
                }
                None
            }
            Step::Held(..) if !key => {
                // Not for them, as they didn't get it in time, nor for the room.
                self.microphone.take_turn(Turn::silent(On::Room));
                self.step = Step::Back(now + AGAIN);
                None
            }
            Step::Held(None, _) => {
                if way.is_open() {
                    self.hold(now);
                    return Some(SOON);
                }
                Some(LOOK)
            }
            Step::Held(Some(since), stopped) => {
                let waited = now.saturating_duration_since(*since) >= HELD;
                let silent = gate.is_quiet()
                    || stopped.is_so(gate.pieces(), now)
                    || !self.microphone.is_open();
                if way.is_open() && (way.taken || waited) && silent {
                    gate.lend(LENT);
                    let turn = Turn {
                        feed: Feed::Behind,
                        on: On::Aside,
                    };
                    self.microphone.take_turn(turn);
                    self.step = Step::Aside(None);
                } else if waited && !way.is_open() {
                    self.microphone.take_turn(Turn::silent(On::Room));
                    self.step = Step::Held(None, *stopped);
                }
                Some(SOON)
            }
            Step::Aside(held_up) => {
                if !way.there {
                    self.lose_them(now);
                    return None;
                }
                if !key {
                    self.microphone.take_turn(Turn {
                        feed: Feed::RunningOut,
                        on: On::Aside,
                    });
                    self.step = Step::RunningOut {
                        let_go: now,
                        stopped: Stopped::from(gate.pieces(), now),
                        lost: false,
                    };
                    return None;
                }
                let handed = self.microphone.is_handed_to_few();
                if way.theirs_alone && handed {
                    *held_up = None;
                    gate.lend(LENT);
                    return Some(LOOK);
                }
                // Until it's sure who may have it, and that nobody else is handed it, it waits.
                gate.take_back();
                let since = *held_up.get_or_insert(now);
                if now.saturating_duration_since(since) >= HELD {
                    gate.forget_line();
                    *held_up = Some(now);
                }
                Some(if handed { LOOK } else { SOON })
            }
            Step::RunningOut {
                let_go,
                stopped,
                lost,
            } => {
                // You were told that it failed: then it doesn't come later either.
                if way.is_open() && !*lost && !self.microphone.hands_over_late() {
                    gate.lend(LENT);
                    if key {
                        let turn = Turn {
                            feed: Feed::Behind,
                            on: On::Aside,
                        };
                        self.microphone.take_turn(turn);
                        self.step = Step::Aside(None);
                        return None;
                    }
                } else if !std::mem::replace(lost, true) {
                    self.microphone.take_turn(Turn::silent(On::Aside));
                }
                // If it goes on later, the room listens: nothing is left by then. Nor is there
                // for whoever gets this track the next time.
                // What's held back for them until they're handed it isn't kept for longer than
                // while you hold the key.
                let waits = !*lost
                    && !self.microphone.is_handed_to_few()
                    && now.saturating_duration_since(*let_go) < HELD;
                let is_settled = gate.is_settled();
                if waits {
                    return Some(SOON);
                }
                if stopped.is_so(gate.pieces(), now) || is_settled {
                    self.carries = !is_settled;
                    let until = *let_go + AGAIN;
                    self.microphone.take_turn(Turn::silent(On::Room));
                    self.step = Step::Back(until);
                    return None;
                }
                Some(SOON)
            }
            Step::Back(until) => {
                if key {
                    self.key_down(now);
                    return None;
                }
                let left = until.saturating_duration_since(now);
                if !left.is_zero() {
                    return Some(left);
                }
                if !self.microphone.is_handed_to_room() {
                    return Some(SOON);
                }
                self.direct.aside(false);
                self.microphone.room_hears();
                self.step = Step::Room;
                None
            }
        }
    }

    /// Nothing more goes to them for now, not even what's held back.
    fn lose_them(&mut self, now: Instant) {
        self.microphone.take_turn(Turn::silent(On::Aside));
        self.step = Step::RunningOut {
            let_go: now,
            stopped: Stopped::from(self.microphone.gate().pieces(), now),
            lost: true,
        };
    }

    /// From here on what you say is for those you chose alone.
    fn hold(&mut self, now: Instant) {
        let gate = self.microphone.gate();
        gate.forget_line();
        self.microphone.take_turn(Turn {
            feed: Feed::HeldBack,
            on: On::Room,
        });
        self.direct.aside(true);
        self.step = Step::Held(Some(now), Stopped::from(gate.pieces(), now));
    }
}

#[cfg(test)]
mod tests;
