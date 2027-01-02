//! How an agent's dots lie on its ball while it does nothing: each agent has a pattern of its
//! own, so it's known without a colour. What it does moves the same dots.

use std::f32::consts::{PI, TAU};

use yapp_domain::{UserId, spread};

use super::V;

/// The turn from one dot to the next that never lines them up.
const GOLDEN: f32 = 2.399_963_2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Pattern {
    Even,
    /// Wound from pole to pole.
    Ribbons,
    /// Straight from pole to pole.
    Meridians,
    Rings,
    /// Many small groups.
    Groups,
    /// One on each side, above and below.
    Clumps,
    Cube,
    /// Left and right, with a gap between.
    Halves,
    /// The same, above and below.
    Bowls,
    /// A band round the middle and a cap on each end.
    Belt,
    /// Three circles that cross.
    Circles,
}

impl Pattern {
    pub(crate) const ALL: [Pattern; 11] = {
        use Pattern::*;
        [
            Even, Ribbons, Meridians, Rings, Groups, Clumps, Cube, Halves, Bowls, Belt, Circles,
        ]
    };

    /// Those that are a full round ball also at the size of a line of text, at rest. The others
    /// fall apart there into lines and lumps, and are only for what's at work.
    pub(crate) const FULL: [Pattern; 5] = {
        use Pattern::*;
        [Even, Ribbons, Cube, Halves, Bowls]
    };

    /// That of `agent`, the same on everyone's computer. Two agents can have the same one.
    pub(crate) fn of(agent: UserId) -> Pattern {
        let (nth, all) = (spread(agent.as_uuid()), Self::ALL.len() as u64);
        let one = Self::ALL[(nth % all) as usize];
        match Self::FULL.contains(&one) {
            true => one,
            false => Self::FULL[(nth / all % Self::FULL.len() as u64) as usize],
        }
    }

    /// Another one, for those who help it.
    pub(crate) fn of_helpers(agent: UserId) -> Pattern {
        let own = Self::of(agent);
        let nth = Self::ALL.iter().position(|one| *one == own).unwrap_or(0);
        Self::ALL[(nth + 4) % Self::ALL.len()]
    }

    /// Where its `n` dots lie, from top to bottom, so that each has a short way to where it
    /// lies in another order.
    pub(super) fn homes(self, n: usize) -> Vec<V> {
        let mut dots: Vec<V> = (0..n).map(|i| self.home(i, n)).collect();
        dots.sort_by(|a, b| a[1].total_cmp(&b[1]));
        dots
    }

    fn home(self, i: usize, n: usize) -> V {
        match self {
            Pattern::Even => on_ball(i, n),
            Pattern::Ribbons => line(i, n, 7, 2.6),
            Pattern::Meridians => line(i, n, 8, 0.0),
            Pattern::Rings => ring(i, n),
            Pattern::Groups => group(i, n, 14, 0.24),
            Pattern::Clumps => {
                let (axis, side) = (i % 3, if i % 6 < 3 { 1.0 } else { -1.0 });
                let mut middle = [0.0; 3];
                middle[axis] = side;
                around(middle, i / 6, n.div_ceil(6), 0.5)
            }
            // With fewer, the sides would be empty.
            Pattern::Cube if n >= 24 => cube(i, n),
            Pattern::Cube => on_ball(i, n),
            Pattern::Halves => half(i, n),
            Pattern::Bowls => {
                let [x, y, z] = half(i, n);
                [y, x, z]
            }
            Pattern::Belt => belt(i, n),
            Pattern::Circles => {
                let a = (i / 3) as f32 / n.div_ceil(3) as f32 * TAU + PI / 8.0;
                let (s, c) = a.sin_cos();
                [[c, 0.0, s], [0.0, c, s], [c, s, 0.0]][i % 3]
            }
        }
    }
}

/// The `i`th of `n` places spread evenly over a ball, from top to bottom.
pub(super) fn on_ball(i: usize, n: usize) -> V {
    let y = (2.0 * (i as f32 + 0.5) / n as f32 - 1.0).clamp(-1.0, 1.0);
    let (s, c) = (i as f32 * GOLDEN).sin_cos();
    let r = (1.0 - y * y).sqrt();
    [r * c, y, r * s]
}

fn long([x, y, z]: V) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

/// On one of `lines` from pole to pole, which go `turn` radians round on their way.
fn line(i: usize, n: usize, lines: usize, turn: f32) -> V {
    let down = ((i / lines) as f32 + 0.5) / n.div_ceil(lines) as f32;
    let (r, y) = (down * PI).sin_cos();
    let (s, c) = ((i % lines) as f32 / lines as f32 * TAU + down * turn).sin_cos();
    [r * c, -y, r * s]
}

/// On one of a few rings above each other, each with as many dots as it has room for.
fn ring(i: usize, n: usize) -> V {
    let rings = ((n as f32).sqrt() * 0.62).round().max(5.0) as usize;
    let wide = |ring: usize| ((ring as f32 + 0.5) / rings as f32 * PI).sin();
    let all: f32 = (0..rings).map(wide).sum();
    // Where each begins, rounded from the sum, so that no dot is left over.
    let begins = |ring: usize| {
        let before: f32 = (0..ring).map(wide).sum();
        (before / all * n as f32).round() as usize
    };
    let on = (0..rings).rev().find(|r| begins(*r) <= i).unwrap_or(0);
    let (first, next) = (begins(on), begins(on + 1));
    let a = (i - first) as f32 / (next - first) as f32 * TAU + on as f32;
    let y = -((on as f32 + 0.5) / rings as f32 * PI).cos();
    [wide(on) * a.cos(), y, wide(on) * a.sin()]
}

/// The `i`th of `n` close around `middle`, at most `far` from it.
fn around(middle: V, i: usize, n: usize, far: f32) -> V {
    let out = ((i as f32 + 0.3) / n as f32).sqrt() * far;
    let (s, c) = (i as f32 * GOLDEN).sin_cos();
    // Two directions along the ball.
    let [x, y, z] = middle;
    let flat = x.hypot(z);
    let (one, two) = match flat > 0.01 {
        true => (
            [z / flat, 0.0, -x / flat],
            [-x * y / flat, flat, -y * z / flat],
        ),
        false => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    };
    let at: V = std::array::from_fn(|a| middle[a] + out * (c * one[a] + s * two[a]));
    at.map(|v| v / long(at))
}

fn group(i: usize, n: usize, groups: usize, far: f32) -> V {
    let middle = on_ball(i % groups, groups);
    around(middle, i / groups, n.div_ceil(groups), far)
}

/// On the six sides of a cube, blown up to the ball. What the sides can't share is on the first.
fn cube(i: usize, n: usize) -> V {
    let across = ((n as f32 / 6.0).sqrt() as usize).max(2);
    let each = across * across;
    let (side, nth) = ((i / each) % 6, i % each);
    let at = |k: usize| (2.0 * (k as f32 + 0.5) / across as f32 - 1.0) * 0.78;
    let (u, v) = (at(nth % across), at(nth / across));
    let out = if side < 3 { 1.0 } else { -1.0 };
    let at = [[out, u, v], [u, out, v], [u, v, out]][side % 3];
    at.map(|v| v / long(at))
}

fn half(i: usize, n: usize) -> V {
    let side = if i.is_multiple_of(2) { -1.0 } else { 1.0 };
    let out = ((i / 2) as f32 + 0.5) / n.div_ceil(2) as f32;
    let x = 0.22 + 0.78 * out;
    let (s, c) = ((i / 2) as f32 * GOLDEN).sin_cos();
    let r = (1.0 - x * x).max(0.0).sqrt();
    [side * x, r * c, r * s]
}

fn belt(i: usize, n: usize) -> V {
    let in_band = n * 3 / 5;
    if i < in_band {
        let (row, each) = (i % 3, in_band.div_ceil(3));
        let a = ((i / 3) as f32 + row as f32 / 2.0) / each as f32 * TAU;
        let y = (row as f32 - 1.0) * 0.17;
        let r = (1.0 - y * y).sqrt();
        return [r * a.cos(), y, r * a.sin()];
    }
    let (k, caps) = (i - in_band, n - in_band);
    let end = if k.is_multiple_of(2) { -1.0 } else { 1.0 };
    around([0.0, end, 0.0], k / 2, caps.div_ceil(2), 0.75)
}
