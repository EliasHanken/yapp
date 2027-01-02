//! How things move: every movement in the app has a name here, and nobody makes up their own.
//! The rules are in `docs/design/motion.md`.
//!
//! - An element that changes: `.with_spring("its-id", motion::SMALL.to(open), |el, at| …)`.
//!   It goes on from where it is, as fast as it is, when `open` changes on its way.
//! - Something that comes once: [`Movement::once`], from 0 to 1 as it's first drawn.
//! - Something that paints itself: keep a [`Moving`], and ask for a frame while it
//!   [`moves`](Moving::moves).
//!
//! What is drawn is on its way; what counts is there from the first frame: a click, a key and
//! a test find the new state at once. With less motion asked for ([`less`]) GPUI's springs
//! begin at their end, and whoever keeps a [`Moving`] asks
//! [`reduce_motion`](gpui::App::reduce_motion) and lets it [`stand`](Moving::stand).

use std::f32::consts::TAU;
use std::time::Instant;

use gpui::{Hsla, Rgba, SpringAnimation, SpringConfig, SpringState, SpringTarget};

#[cfg(test)]
pub(crate) mod frames;
pub(crate) mod less;
#[cfg(test)]
mod tests;

/// One way to move: a spring, told by how long it takes and how far it goes past its goal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Movement {
    /// After this it's there for the eye, 99 % of the way. The rest is soft: a long trip's last
    /// points take half as long again, and nobody waits for them.
    ms: f32,
    /// 1 stops at its goal; less goes past it and comes back.
    damping: f32,
}

/// Goes 3 % past its goal.
const LIVELY: f32 = 0.74;
/// Stops at it.
const CALM: f32 = 1.0;

/// A button going down, and coming up again.
pub(crate) const PRESS: Movement = Movement::new(60.0, CALM);
pub(crate) const LET_GO: Movement = Movement::new(220.0, CALM);
/// A colour, together with the shape it's on.
pub(crate) const COLOUR: Movement = Movement::new(160.0, CALM);
/// Menus, toolbars, a row that settles: whatever is small.
pub(crate) const SMALL: Movement = Movement::new(280.0, LIVELY);
/// What glides from one choice to the next: the edge in front is there before the one behind.
pub(crate) const FRONT: Movement = Movement::new(220.0, LIVELY);
pub(crate) const BACK: Movement = Movement::new(340.0, LIVELY);
/// A number that rolls to the next.
pub(crate) const NUMBER: Movement = Movement::new(300.0, CALM);
/// The message field that becomes the one for AI, and back.
pub(crate) const FIELD: Movement = Movement::new(380.0, LIVELY);
pub(crate) const FIELD_BACK: Movement = Movement::new(380.0, CALM);
/// What the field has to choose from as it opens, one after the other.
pub(crate) const CHOICE: Movement = Movement::new(400.0, LIVELY);
/// A card that grows into its page.
pub(crate) const OPENS: Movement = Movement::new(480.0, LIVELY);
/// What makes room for a page: it never goes past its goal.
pub(crate) const MAKES_ROOM: Movement = Movement::new(440.0, CALM);
/// A page on its way back into the card it came from.
pub(crate) const GOES_BACK: Movement = Movement::new(400.0, CALM);
/// Words that come in place of others.
pub(crate) const WORDS: Movement = Movement::new(260.0, CALM);
/// An agent's ball, from the field that asks it to where it works in the chat.
pub(crate) const BALL: Movement = Movement::new(500.0, LIVELY);
/// What you wrote, on its way from the field to its row, and the row that makes room for it.
pub(crate) const FLIGHT: Movement = Movement::new(420.0, LIVELY);
pub(crate) const ROOM: Movement = Movement::new(340.0, CALM);
/// The light that runs round the message field as it comes.
pub(crate) const LIGHT: Movement = Movement::new(900.0, CALM);
/// Whatever goes away: always quicker than it came.
pub(crate) const LEAVING: Movement = Movement::new(150.0, CALM);

/// A way of this many points: the further, the longer, up to 0.6 s.
pub(crate) fn trip(far: f32) -> Movement {
    Movement::new((240.0 + 0.5 * far.abs()).min(600.0), CALM)
}

/// For an agent at work (`at_work.rs`), whose many parts each have a time of their own: straight to
/// its goal, in `ms`.
pub(crate) const fn plain(ms: f32) -> Movement {
    Movement::new(ms, CALM)
}

/// The same, a little past its goal and back.
pub(crate) const fn lively(ms: f32) -> Movement {
    Movement::new(ms, LIVELY)
}

/// How near is there, for what goes from 0 to 1.
const NEAR: f32 = 0.004;
/// The same in points.
const NEAR_POINTS: f32 = 0.1;

impl Movement {
    const fn new(ms: f32, damping: f32) -> Self {
        Movement { ms, damping }
    }

    /// As GPUI has it.
    pub(crate) const fn spring(self) -> SpringConfig {
        let speed = TAU / (self.ms / 1000.0);
        SpringConfig::new(speed * speed, 2.0 * self.damping * speed, 1.0)
    }

    /// To `target`, whenever that changes: for `with_spring`. What's drawn for the first time
    /// is there already.
    #[track_caller]
    pub(crate) fn to<T: SpringTarget>(self, target: T) -> SpringAnimation<To<T>> {
        SpringAnimation::new(self.spring())
            .to(To::new(target))
            .with_epsilon(NEAR)
    }

    /// Once, from 0 to 1, as it's first drawn.
    #[track_caller]
    pub(crate) fn once(self) -> SpringAnimation<To<bool>> {
        self.begins(false, true)
    }

    /// The same, but what's drawn for the first time begins at `from`.
    #[track_caller]
    pub(crate) fn begins<T: SpringTarget>(self, from: T, target: T) -> SpringAnimation<To<T>> {
        self.to(target).from(To::new(from))
    }

    /// When nothing of it is left to draw.
    #[cfg(test)]
    pub(crate) fn over(self) -> std::time::Duration {
        let begins = SpringState::default();
        self.spring().settle_time(begins, 1.0, NEAR)
    }
}

/// Where a spring of ours goes. In a test it knows the line it was made at, to be named if it
/// never gets there (`at_rest.rs`).
pub(crate) struct To<T> {
    target: T,
    #[cfg(test)]
    at: &'static std::panic::Location<'static>,
}

impl<T> To<T> {
    #[track_caller]
    fn new(target: T) -> Self {
        To {
            target,
            #[cfg(test)]
            at: std::panic::Location::caller(),
        }
    }
}

impl<T: SpringTarget> SpringTarget for To<T> {
    type Output = T::Output;

    fn target(&self) -> f32 {
        self.target.target()
    }

    fn resolve(&self, value: f32) -> T::Output {
        #[cfg(test)]
        crate::at_rest::springs(self.at, value, self.target());
        self.target.resolve(value)
    }
}

/// A number on its way, for what paints itself. Given a new goal it goes on from where it is,
/// as fast as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Moving {
    by: Movement,
    /// Where it was, and how fast, `since` then.
    from: SpringState,
    since: Instant,
    to: f32,
    near: f32,
}

impl Moving {
    /// Still, at `share` of something: 0 to 1.
    pub(crate) fn share(share: f32, now: Instant) -> Self {
        Moving {
            by: SMALL,
            from: SpringState {
                position: share,
                velocity: 0.0,
            },
            since: now,
            to: share,
            near: NEAR,
        }
    }

    /// Still, at `points`.
    pub(crate) fn points(points: f32, now: Instant) -> Self {
        Moving {
            near: NEAR_POINTS,
            ..Self::share(points, now)
        }
    }

    fn state(&self, now: Instant) -> SpringState {
        let passed = now.saturating_duration_since(self.since).as_secs_f32();
        let spring = self.by.spring();
        let state = spring.step(self.from, self.to, passed);
        match spring.is_settled(state, self.to, self.near) {
            true => SpringState {
                position: self.to,
                velocity: 0.0,
            },
            false => state,
        }
    }

    pub(crate) fn at(&self, now: Instant) -> f32 {
        self.state(now).position
    }

    /// Where it's going, which is where it counts as being.
    pub(crate) fn goal(&self) -> f32 {
        self.to
    }

    pub(crate) fn moves(&self, now: Instant) -> bool {
        let state = self.state(now);
        state.position != self.to || state.velocity != 0.0
    }

    /// Goes to `to` from now on.
    pub(crate) fn go(&mut self, to: f32, by: Movement, now: Instant) {
        *self = Moving {
            by,
            from: self.state(now),
            since: now,
            to,
            near: self.near,
        };
    }

    /// Stands at `at`, at once.
    pub(crate) fn stand(&mut self, at: f32, now: Instant) {
        *self = Moving {
            near: self.near,
            ..Self::share(at, now)
        };
    }

    /// All of it moved by `by`, its goal too: what it's measured from went there.
    pub(crate) fn shift(&mut self, by: f32) {
        self.from.position += by;
        self.to += by;
    }
}

/// How far the `nth` of `many` is that come one after the other, where all of them together
/// are `at`: the first begins at once, and the last ends with the whole.
pub(crate) fn in_turn(at: f32, nth: usize, many: usize) -> f32 {
    let waits = nth as f32 / many.saturating_sub(1).max(1) as f32;
    (at * 2.0 - waits).clamp(0.0, 1.0)
}

/// From `a` to `b`, `at` of the way, or past it.
pub(crate) fn between(a: f32, b: f32, at: f32) -> f32 {
    a + (b - a) * at
}

/// From colour `a` to `b`, never past either. Something see-through lends nothing of its hue.
pub(crate) fn mix(a: Hsla, b: Hsla, at: f32) -> Hsla {
    let at = at.clamp(0.0, 1.0);
    // Hsla and back isn't quite the same colour.
    if at == 0.0 {
        return a;
    }
    if at == 1.0 {
        return b;
    }
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let alpha = between(a.a, b.a, at);
    if alpha == 0.0 {
        return gpui::transparent_black();
    }
    let part = |a_part: f32, b_part: f32| between(a_part * a.a, b_part * b.a, at) / alpha;
    Rgba {
        r: part(a.r, b.r),
        g: part(a.g, b.g),
        b: part(a.b, b.b),
        a: alpha,
    }
    .into()
}
