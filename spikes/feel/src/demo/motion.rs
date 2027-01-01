//! How things get from one place to another: springs that can be given a new goal at any moment
//! and go on from where they are, with the speed they have.

use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Feel {
    Calm,
    Alive,
    Extra,
}

/// What all movement goes by.
#[derive(Clone, Copy)]
pub struct Pace {
    pub feel: Feel,
    /// The system asks for less motion: things stand in their place at once, and only fade.
    pub less: bool,
}

impl Feel {
    /// How much the lively springs are held back: 1 never goes past its goal.
    fn held(self) -> f32 {
        [1.0, 0.74, 0.5][self as usize]
    }

    fn slow(self) -> f32 {
        [0.9, 1.0, 1.15][self as usize]
    }

    /// How far things come from.
    pub fn far(self) -> f32 {
        [0.5, 1.0, 1.8][self as usize]
    }

    pub fn glow(self) -> f32 {
        [0.7, 1.0, 1.4][self as usize]
    }

    pub fn press(self) -> f32 {
        [1.0, 2.0, 4.0][self as usize]
    }
}

/// How something goes to its goal: about how long, in seconds, whether it may go a little past
/// it, and how long it waits before it sets off.
#[derive(Clone, Copy)]
pub struct Go(pub f32, bool, f32);

/// Straight there.
pub const fn plain(long: f32) -> Go {
    Go(long, false, 0.0)
}

/// A little past it, and back.
pub const fn lively(long: f32) -> Go {
    Go(long, true, 0.0)
}

impl Go {
    pub const fn after(self, wait: f32) -> Go {
        Go(self.0, self.1, wait)
    }
}

/// One number that moves.
#[derive(Clone, Copy)]
pub struct Sp {
    pub v: f32,
    pub to: f32,
    speed: f32,
    go: Go,
    /// Fades also with less motion asked for.
    fades: bool,
    end: f32,
}

impl Sp {
    /// For a place or a size, in px.
    pub fn px(v: f32) -> Sp {
        Sp {
            v,
            to: v,
            speed: 0.0,
            go: plain(0.3),
            fades: false,
            end: 0.05,
        }
    }

    /// For a part, from 0 to 1.
    pub fn part(v: f32) -> Sp {
        Sp {
            end: 0.001,
            ..Sp::px(v)
        }
    }

    /// For how much of something is seen.
    pub fn fade(v: f32) -> Sp {
        Sp {
            fades: true,
            end: 0.004,
            ..Sp::px(v)
        }
    }

    pub fn set(&mut self, v: f32) {
        (self.v, self.to, self.speed) = (v, v, 0.0);
    }

    /// Sets a goal. The same goal again changes nothing, so it can be said at every frame.
    pub fn go(&mut self, to: f32, go: Go) {
        if (to - self.to).abs() > 1e-4 {
            (self.to, self.go) = (to, go);
        }
    }

    /// Whether it still moves.
    pub fn tick(&mut self, time: f32, pace: Pace) -> bool {
        if self.v == self.to && self.speed == 0.0 {
            return false;
        }
        if pace.less && !self.fades {
            self.set(self.to);
            return true;
        }
        let Go(long, lively, wait) = self.go;
        if wait > 0.0 {
            self.go.2 = wait - time;
            return true;
        }
        let w = TAU / (long * pace.feel.slow());
        let held = if lively && !self.fades {
            pace.feel.held()
        } else {
            1.0
        };
        let parts = (time / 0.004).ceil().max(1.0);
        let h = time / parts;
        for _ in 0..parts as usize {
            self.speed += (w * w * (self.to - self.v) - 2.0 * held * w * self.speed) * h;
            self.v += self.speed * h;
        }
        if (self.to - self.v).abs() < self.end && self.speed.abs() < self.end * 12.0 {
            self.set(self.to);
        }
        true
    }
}

/// Lets all of them go on, and says whether any still moves.
pub fn all<'a>(springs: impl IntoIterator<Item = &'a mut Sp>, time: f32, pace: Pace) -> bool {
    (springs.into_iter()).fold(false, |moves, s| s.tick(time, pace) | moves)
}

/// Words that change: the old go up and fade as the new come from below.
#[derive(Default)]
pub struct Swap {
    words: Vec<(String, Sp, Sp)>,
}

impl Swap {
    pub fn new(words: &str) -> Swap {
        Swap {
            words: vec![(words.to_owned(), Sp::fade(1.0), Sp::px(0.0))],
        }
    }

    pub fn now(&self) -> &str {
        self.words.last().map_or("", |(words, ..)| words)
    }

    pub fn set(&mut self, words: &str, far: f32) {
        if self.now() == words {
            return;
        }
        for (_, seen, y) in &mut self.words {
            seen.go(0.0, plain(0.16));
            y.go(-far, plain(0.16));
        }
        // One that is just leaving turns round.
        let back = self.words.iter().position(|(old, ..)| old == words);
        let mut new = match back {
            Some(i) => self.words.remove(i),
            None => {
                let from = if self.words.is_empty() { 0.0 } else { far };
                (words.to_owned(), Sp::fade(0.0), Sp::px(from))
            }
        };
        new.1.go(1.0, plain(0.26));
        new.2.go(0.0, plain(0.26));
        self.words.push(new);
        // Words that change faster than they can go don't pile up.
        if self.words.len() > 3 {
            self.words.remove(0);
        }
    }

    pub fn tick(&mut self, time: f32, pace: Pace) -> bool {
        let moves = all(
            self.words.iter_mut().flat_map(|(_, a, b)| [a, b]),
            time,
            pace,
        );
        let last = self.words.len().saturating_sub(1);
        let mut i = 0;
        self.words.retain(|(_, seen, _)| {
            i += 1;
            i > last || seen.v > 0.004
        });
        moves
    }

    /// The words, how much of them is seen, and how far down they are.
    pub fn seen(&self) -> impl Iterator<Item = (&str, f32, f32)> {
        (self.words.iter()).map(|(words, seen, y)| (words.as_str(), seen.v.clamp(0.0, 1.0), y.v))
    }
}

/// A count whose digits roll, each like a wheel.
pub struct Roll {
    wheels: Vec<(Sp, Sp)>,
    pub n: u32,
    /// Since it last changed, in seconds.
    since: f32,
}

impl Roll {
    pub fn new(n: u32) -> Roll {
        let mut roll = Roll {
            wheels: vec![],
            n,
            since: 1.0,
        };
        roll.set(n);
        for (turn, wide) in &mut roll.wheels {
            turn.set(turn.to);
            wide.set(wide.to);
        }
        roll
    }

    pub fn set(&mut self, n: u32) {
        if n == self.n && !self.wheels.is_empty() {
            return;
        }
        // What changes this fast can only be read if it doesn't roll.
        let fast = std::mem::take(&mut self.since) < 0.2;
        self.n = n;
        let digits = n.checked_ilog10().unwrap_or(0) as usize + 1;
        while self.wheels.len() < digits {
            self.wheels.push((Sp::part(0.0), Sp::part(0.0)));
        }
        for (i, (turn, wide)) in self.wheels.iter_mut().enumerate() {
            let to = (n / 10u32.pow(i as u32)) as f32;
            match fast {
                true => turn.set(to),
                false => turn.go(to, plain(0.3)),
            }
            wide.go((i < digits) as u8 as f32, plain(0.3));
        }
    }

    pub fn tick(&mut self, time: f32, pace: Pace) -> bool {
        self.since += time;
        all(self.wheels.iter_mut().flat_map(|(a, b)| [a, b]), time, pace)
    }

    /// From the left: where each wheel stands, and how wide it is from 0 to 1.
    pub fn seen(&self) -> impl Iterator<Item = (f32, f32)> {
        (self.wheels.iter().rev()).map(|(turn, wide)| (turn.v.max(0.0), wide.v.clamp(0.0, 1.0)))
    }

    pub fn wide(&self) -> f32 {
        self.seen().map(|(_, wide)| wide).sum()
    }
}
