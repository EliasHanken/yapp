//! What moves of an agent's work: a number on a spring of [`crate::motion`], words that change, and
//! a count whose digits roll. All of it goes by the moment that's drawn.

use std::time::Instant;

use crate::motion::{Movement, Moving, plain};

/// The moment that's drawn, and whether the system asks for less motion: then things just change.
#[derive(Clone, Copy)]
pub(super) struct Moment {
    pub now: Instant,
    pub less: bool,
}

/// One number that moves, and where it is at the moment that's drawn.
pub(super) struct Sp {
    moving: Moving,
    pub v: f32,
    pub to: f32,
    /// It sets off only then.
    waits: Option<(Instant, Movement)>,
}

impl Sp {
    /// For a place or a size, in points.
    pub fn px(v: f32, at: Moment) -> Sp {
        Sp::of(Moving::points(v, at.now), v)
    }

    /// For a part, from 0 to 1.
    pub fn part(v: f32, at: Moment) -> Sp {
        Sp::of(Moving::share(v, at.now), v)
    }

    fn of(moving: Moving, v: f32) -> Sp {
        Sp {
            moving,
            v,
            to: v,
            waits: None,
        }
    }

    /// Sets a goal. The same goal again changes nothing, so it can be said at every frame.
    pub fn go(&mut self, to: f32, by: Movement, at: Moment) {
        if (to - self.to).abs() > 1e-4 {
            self.to = to;
            self.waits = None;
            self.moving.go(to, by, at.now);
        }
    }

    /// The same, but it sets off a little later.
    pub fn go_later(&mut self, to: f32, by: Movement, ms: u64, at: Moment) {
        if (to - self.to).abs() > 1e-4 {
            self.to = to;
            let then = at.now + std::time::Duration::from_millis(ms);
            self.waits = Some((then, by));
        }
    }

    /// It's at its goal.
    pub fn stand(&mut self, at: Moment) {
        self.moving.stand(self.to, at.now);
        (self.v, self.waits) = (self.to, None);
    }

    /// Goes on to the moment, and says whether it still moves.
    pub fn tick(&mut self, at: Moment) -> bool {
        if at.less && (self.v != self.to || self.waits.is_some()) {
            self.stand(at);
        }
        if let Some((_, by)) = self.waits.take_if(|(then, _)| *then <= at.now) {
            self.moving.go(self.to, by, at.now);
        }
        self.v = self.moving.at(at.now);
        self.waits.is_some() || self.moving.moves(at.now)
    }
}

/// Lets all of them go on, and says whether any still moves.
pub(super) fn all<'a>(springs: impl IntoIterator<Item = &'a mut Sp>, at: Moment) -> bool {
    (springs.into_iter()).fold(false, |moves, spring| spring.tick(at) | moves)
}

/// Words that change: the old go up and fade as the new come from below.
#[derive(Default)]
pub(super) struct Swap(Vec<Words>);

struct Words {
    words: String,
    seen: Sp,
    y: Sp,
}

impl Swap {
    pub fn set(&mut self, words: &str, far: f32, at: Moment) {
        if self.0.last().is_some_and(|last| last.words == words) {
            return;
        }
        for old in &mut self.0 {
            old.seen.go(0.0, plain(160.0), at);
            old.y.go(-far, plain(160.0), at);
        }
        // One that is just leaving turns round.
        let back = self.0.iter().position(|old| old.words == words);
        let mut new = match back {
            Some(i) => self.0.remove(i),
            None => {
                let first = self.0.is_empty();
                Words {
                    words: words.to_owned(),
                    seen: Sp::part(if first { 1.0 } else { 0.0 }, at),
                    y: Sp::px(if first { 0.0 } else { far }, at),
                }
            }
        };
        new.seen.go(1.0, plain(260.0), at);
        new.y.go(0.0, plain(260.0), at);
        self.0.push(new);
        // Words that change faster than they can go don't pile up.
        if self.0.len() > 3 {
            self.0.remove(0);
        }
    }

    pub fn tick(&mut self, at: Moment) -> bool {
        let springs = self.0.iter_mut().flat_map(|w| [&mut w.seen, &mut w.y]);
        let moves = all(springs, at);
        self.0.retain(|w| w.seen.to > 0.5 || w.seen.v > 0.004);
        moves
    }

    /// The words, how much of them is seen, and how far down they are.
    pub fn seen(&self) -> impl Iterator<Item = (&str, f32, f32)> {
        let seen = |w: &Words| w.seen.v.clamp(0.0, 1.0);
        (self.0.iter()).map(move |w| (w.words.as_str(), seen(w), w.y.v))
    }
}

/// A count whose digits roll, each like a wheel.
pub(super) struct Roll {
    /// From the last digit to the first: where it stands, and how wide it is.
    wheels: Vec<(Sp, Sp)>,
    n: u32,
    changed: Option<Instant>,
}

impl Roll {
    pub fn new(n: u32, at: Moment) -> Roll {
        let mut roll = Roll {
            wheels: Vec::new(),
            n,
            changed: None,
        };
        roll.turn(n, at);
        for (turn, wide) in &mut roll.wheels {
            turn.stand(at);
            wide.stand(at);
        }
        roll
    }

    pub fn n(&self) -> u32 {
        self.n
    }

    pub fn set(&mut self, n: u32, at: Moment) {
        if n == self.n {
            return;
        }
        // What changes this fast can only be read if it doesn't roll.
        let before = self.changed.replace(at.now);
        let fast = before.is_some_and(|then| (at.now - then).as_millis() < 200);
        self.turn(n, at);
        if fast {
            self.wheels.iter_mut().for_each(|(turn, _)| turn.stand(at));
        }
    }

    fn turn(&mut self, n: u32, at: Moment) {
        self.n = n;
        let digits = n.checked_ilog10().unwrap_or(0) as usize + 1;
        while self.wheels.len() < digits {
            self.wheels.push((Sp::part(0.0, at), Sp::part(0.0, at)));
        }
        for (i, (turn, wide)) in self.wheels.iter_mut().enumerate() {
            turn.go((n / 10u32.pow(i as u32)) as f32, plain(300.0), at);
            wide.go(f32::from(i < digits), plain(300.0), at);
        }
    }

    pub fn tick(&mut self, at: Moment) -> bool {
        all(self.wheels.iter_mut().flat_map(|(a, b)| [a, b]), at)
    }

    /// From the left: where each wheel stands, and how wide it is from 0 to 1.
    pub fn seen(&self) -> impl Iterator<Item = (f32, f32)> {
        (self.wheels.iter().rev()).map(|(turn, wide)| (turn.v.max(0.0), wide.v.clamp(0.0, 1.0)))
    }

    pub fn wide(&self) -> f32 {
        self.seen().map(|(_, wide)| wide).sum()
    }
}
