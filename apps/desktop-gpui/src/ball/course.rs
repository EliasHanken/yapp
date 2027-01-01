//! What a ball shows over time: one state after another, each long enough to be seen, and the
//! way between them.

use std::time::{Duration, Instant};

use gpui::{SpringConfig, SpringState};

use super::orbs::Form;
use super::{Dot, Dots, State, movement};

/// Each kind of work is shown for at least so long. What came and went meanwhile isn't shown.
pub(super) const SHOWN: Duration = Duration::from_millis(600);
/// How long done is shown before the ball is at rest, ready again.
pub(super) const DONE: Duration = Duration::from_millis(2200);
/// A frame while a ball does one thing, and while it turns into another, which is quicker.
/// Each has the whole window drawn, so no more than it takes to look smooth.
const FRAME: Duration = Duration::from_micros(33_333);
const TURNING: Duration = Duration::from_micros(16_667);
/// A frame that comes later than this goes on from where the ball was.
const LATE: Duration = Duration::from_millis(100);
/// How a state takes over: quickly, and hardly beyond.
const TURNS: SpringConfig = SpringConfig::new(260.0, 25.0, 1.0);
const SETTLED: f32 = 0.002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pace {
    Moves,
    /// Nobody would see it move, or nothing may. What it shows is as true.
    Still,
}

/// A state that's seen: how much of it, and for how long it has been going on.
struct Part {
    state: State,
    much: SpringState,
    t: f64,
}

pub(super) struct Course {
    shown: State,
    since: Instant,
    /// The last frame.
    at: Instant,
    /// What's shown, last, and before it what it still turns from.
    parts: Vec<Part>,
    /// Done was shown, or was so before anyone looked.
    done_seen: bool,
}

impl Course {
    pub fn new(state: State, now: Instant) -> Course {
        let done = state == State::Done;
        let shown = if done { State::Idle } else { state };
        Course {
            shown,
            since: now,
            at: now,
            parts: vec![whole(shown)],
            done_seen: done,
        }
    }

    /// Lets the time go on until `now`, with the agent doing `state`. When the next frame is
    /// due, if there's one.
    pub fn go_on(&mut self, state: State, now: Instant, pace: Pace) -> Option<Instant> {
        let passed = now.saturating_duration_since(self.at).min(LATE);
        self.at = now;
        // The time of what begins now begins with this frame.
        self.pass(passed, pace);
        let changes = self.turn_to(state, now);
        if pace == Pace::Still {
            self.parts = vec![whole(self.shown)];
            return changes;
        }
        [changes, self.moves().map(|every| next(now, every))]
            .into_iter()
            .flatten()
            .min()
    }

    /// Show `state` if what's shown had its time. When to look again, if it hasn't.
    fn turn_to(&mut self, state: State, now: Instant) -> Option<Instant> {
        let is_done = state == State::Done;
        self.done_seen &= is_done;
        if is_done && self.shown == State::Done && now >= self.since + DONE {
            self.done_seen = true;
        }
        let wanted = if self.done_seen { State::Idle } else { state };
        // Who rests can begin at once.
        let until = self.since + SHOWN;
        if wanted != self.shown {
            if self.shown != State::Idle && now < until {
                return Some(until);
            }
            (self.shown, self.since) = (wanted, now);
            // It may still be on its way out.
            let back = self.parts.iter().position(|part| part.state == wanted);
            let part = match back {
                Some(nth) => self.parts.remove(nth),
                None => Part {
                    state: wanted,
                    much: SpringState::default(),
                    t: 0.0,
                },
            };
            self.parts.push(part);
        }
        (self.shown == State::Done).then(|| self.since + DONE)
    }

    fn pass(&mut self, passed: Duration, pace: Pace) {
        if pace == Pace::Still {
            return;
        }
        let shown = self.shown;
        for part in &mut self.parts {
            let to = if part.state == shown { 1.0 } else { 0.0 };
            part.t += passed.as_secs_f64();
            part.much = TURNS.step(part.much, to, passed.as_secs_f32());
            if TURNS.is_settled(part.much, to, SETTLED) {
                part.much = SpringState {
                    position: to,
                    velocity: 0.0,
                };
            }
        }
        self.parts
            .retain(|part| part.state == shown || part.much.position > 0.0);
    }

    /// How often it has to be drawn; `None` once it's still.
    fn moves(&self) -> Option<Duration> {
        let turning = |part: &Part| part.state != self.shown || part.much.position != 1.0;
        if self.parts.iter().any(turning) {
            return Some(TURNING);
        }
        let goes_on = |part: &Part| part.state.ends().is_none_or(|ends| part.t < ends);
        self.parts.iter().any(goes_on).then_some(FRAME)
    }

    #[cfg(test)]
    pub fn shows(&self) -> State {
        self.shown
    }

    /// Its dots as they are now.
    pub fn dots<'a>(&self, form: &'a Form) -> impl Iterator<Item = Dot> + 'a {
        let parts: Vec<_> = (self.parts.iter())
            .map(|part| {
                let much = part.much.position.max(0.0);
                (movement(part.state, form, part.t), much)
            })
            .collect();
        (0..form.n).map(move |i| match &parts[..] {
            [(only, _)] => only(i),
            parts => between(parts, i),
        })
    }
}

/// `state` alone, at a moment that says what it is.
fn whole(state: State) -> Part {
    Part {
        state,
        much: SpringState {
            position: 1.0,
            velocity: 0.0,
        },
        t: state.plain_at(),
    }
}

/// The next moment after `now` that's a whole number of `every`, so that all balls are drawn
/// in the same frames, and not each in its own.
fn next(now: Instant, every: Duration) -> Instant {
    thread_local!(static BEGAN: Instant = Instant::now());
    let gone = now.saturating_duration_since(BEGAN.with(|began| *began));
    let into = gone.as_nanos() % every.as_nanos();
    now + every - Duration::from_nanos(into as u64)
}

/// A number from 0 to 1 that is always the same for a dot, and unlike its neighbours'.
fn chance(i: usize) -> f32 {
    ((i as f32 * 12.9898).sin() * 43_758.547).rem_euclid(1.0)
}

/// Dot `i` on its way: a little earlier or later than the next, and not straight.
fn between(parts: &[(Dots<'_>, f32)], i: usize) -> Dot {
    let keen = 0.6 + 1.3 * chance(i);
    let mut dot = Dot::default();
    let (mut all, mut most) = (0.0f32, 0.0f32);
    for (dots, much) in parts {
        let much = much.powf(keen);
        let one = dots(i);
        for (sum, v) in dot.at.iter_mut().zip(one.at) {
            *sum += v * much;
        }
        dot.size += one.size * much;
        dot.light += one.light * much;
        (all, most) = (all + much, most.max(much));
    }
    let all = all.max(1e-6);
    let swing = 1.0 + 0.9 * (1.0 - most / all) * (chance(i + 57) - 0.3);
    Dot {
        at: dot.at.map(|v| v / all * swing),
        size: dot.size / all,
        light: dot.light / all,
    }
}
