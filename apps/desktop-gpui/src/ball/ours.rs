//! The movements of our own: reading, writing, helpers, and what comes to rest.

use std::f32::consts::{PI, TAU};

use super::orbs::Form;
use super::patterns::on_ball;
use super::{Dot, State, mix, smooth};

/// How long the ring of a question takes to come out, and a ball that's stuck to give up, in
/// seconds.
pub(super) const ASKS: f64 = 0.9;
pub(super) const GIVES_UP: f64 = 3.4;
/// When it tries to get up, and how long each time.
const TRIES: [f64; 2] = [0.5, 2.4];
const TRY: f64 = 0.9;

/// Where dot `i` is, `t` seconds after it began.
pub(super) fn movement(state: State, form: &Form, i: usize, t: f64) -> Dot {
    match state {
        State::Reading => reading(form, i, t),
        State::Editing => editing(form, i, t),
        State::Helpers => helpers(form, i, t),
        State::YourYes => your_yes(form, i, t),
        State::Stuck => stuck(form, i, t),
        State::Done => done(form, i),
        State::Finished => finished(form, i),
        _ => form.rests(i),
    }
}

/// How far `t` is into a lap of `long`, from 0 to 1. Found before it's made short, or it would
/// stutter after a few hours.
fn lap(t: f64, long: f64) -> f32 {
    (t / long).rem_euclid(1.0) as f32
}

/// A ball turned `around`, and its near side brighter.
fn turned([x, y, z]: super::V, around: f32) -> Dot {
    let (s, c) = around.sin_cos();
    let at = [x * c + z * s, y, z * c - x * s];
    let near = smooth((at[2] + 0.45) / 1.45);
    Dot {
        at,
        size: mix(0.5, 1.0, near),
        light: mix(0.07, 1.0, near),
    }
}

impl Dot {
    /// As part of a smaller ball, `at` another place.
    fn within(mut self, size: f32, at: [f32; 2]) -> Dot {
        self.at = self.at.map(|v| v * size);
        self.at[0] += at[0];
        self.at[1] += at[1];
        self
    }
}

/// Lines on a page. An eye goes along them, and what was read stays a little brighter.
fn reading(form: &Form, i: usize, t: f64) -> Dot {
    // Every second dot is enough; the others hide behind them.
    let half = form.n / 2;
    let k = (i / 2).min(half - 1);
    let rows = match form.n {
        ..100 => 4,
        100..250 => 5,
        _ => 7,
    };
    let (row, each) = (k * rows / half, half.div_ceil(rows));
    let first = (row * half).div_ceil(rows);
    // A paragraph's last line is shorter.
    let long = if row + 1 == rows { 1.05 } else { 1.56 };
    let x = (k - first) as f32 / (each - 1).max(1) as f32 * long - 0.78;
    let y = (row as f32 / (rows - 1) as f32 - 0.5) * 1.4;
    let eye = lap(t, rows as f64 / 0.9) * rows as f32;
    // It comes in before the line's start and leaves after its end, and what was read dims
    // again as the page starts over, so nothing jumps.
    let along = eye.fract() * 2.5 - 1.25;
    let here = row == eye as usize;
    let lit = match here {
        true => 1.0 - ((x - along).abs() / 0.42).min(1.0),
        false => 0.0,
    };
    let read = row < eye as usize || (here && x < along);
    let over = smooth((rows as f32 - eye) / 0.5);
    let dim = if read { 0.5 + 0.2 * over } else { 0.5 };
    let bold = if form.n < 100 { 1.3 } else { 1.0 };
    Dot {
        at: [x, y, 0.0],
        size: bold * (0.85 + 0.3 * lit),
        light: match i.is_multiple_of(2) {
            true => mix(dim, 1.0, lit),
            false => 0.0,
        },
    }
}

/// The agent writes: a quarter of its dots run out into a line below it, which is taken up
/// again from its start. The others stay the ball.
fn editing(form: &Form, i: usize, t: f64) -> Dot {
    let now = lap(t, 3.0);
    let part = |from: f32, to: f32| smooth((now - from) / (to - from));
    if i % 4 != 3 {
        // It leans over what it writes.
        let lean = 0.06 * (now * TAU).sin();
        return form.rests_in_most(i - i / 4).within(0.74, [lean, -0.24]);
    }
    let own = (i / 4) as f32 / (form.n / 4 - 1) as f32;
    let (head, tail, back) = (part(0.0, 0.55), part(0.66, 0.9), part(0.9, 1.0));
    let s = own.clamp(tail, head);
    let wave = -0.07 * (s * TAU * 3.0).sin();
    // What's just been written is brightest.
    let fresh = 1.0 - ((head - s) / 0.25).min(1.0) * (1.0 - tail);
    Dot {
        // On its way back the pen goes below the line.
        at: [
            -0.8 + 1.6 * s - 1.6 * back,
            0.84 + wave + 0.1 * (back * PI).sin(),
            0.0,
        ],
        size: 0.85 + 0.3 * fresh,
        light: mix(0.65, 1.0, fresh),
    }
}

/// Parts into four, which circle and come back.
fn helpers(form: &Form, i: usize, t: f64) -> Dot {
    let apart = smooth((0.5 - 0.5 * (lap(t, 4.6) * TAU).cos()) * 1.5);
    let a = (i % 4) as f32 * TAU / 4.0 + lap(t, 7.9) * TAU;
    // Each a ball of its own, evenly spread.
    let (whole, own) = (form.home(i), on_ball(i / 4, form.n.div_ceil(4)));
    let spin = lap(t, 4.8) * TAU;
    let at = std::array::from_fn(|a| mix(whole[a], own[a], apart));
    let middle = [0.6 * a.cos() * apart, 0.6 * a.sin() * apart];
    let mut dot = turned(at, spin).within(mix(1.0, 0.38, apart), middle);
    dot.size *= mix(1.0, 0.8, apart);
    dot
}

/// A ring comes out of the ball and stands round it: it's somebody's turn.
fn your_yes(form: &Form, i: usize, t: f64) -> Dot {
    let out = 1.0 - (1.0 - (t / ASKS).min(1.0) as f32).powi(3);
    if i.is_multiple_of(2) {
        return form.rests_in_half(i / 2).within(0.6, [0.0; 2]);
    }
    // From the top round, as the ball's dots are from the top down.
    let a = (i / 2) as f32 / (form.n / 2) as f32 * TAU;
    let far = mix(0.5, 0.97, out);
    Dot {
        at: [far * a.sin(), -far * a.cos(), 0.0],
        size: 0.75,
        light: 0.85 * out,
    }
}

/// How light each dot is at least: 3 to 1 in amber on what's behind it, light or dark.
const STUCK_AT_LEAST: f32 = 0.76;

/// Sunk together. It tries to get up twice, and stays down.
fn stuck(form: &Form, i: usize, t: f64) -> Dot {
    let up: f32 = (TRIES.iter())
        .map(|from| ((t - from) / TRY).clamp(0.0, 1.0) as f32)
        .map(|part| (part * PI).sin().max(0.0))
        .sum();
    let rests = form.rests(i);
    let [x, y, _] = rests.at;
    let shake = up * 0.035 * ((t * 46.0) as f32 + y * 9.0).sin();
    let tall = mix(0.44, 0.62, up);
    Dot {
        at: [x * mix(0.98, 0.9, up) + shake, 0.95 - tall + y * tall, 0.0],
        size: rests.size,
        // Dimmer than at rest, and still to be seen in amber on white.
        light: (rests.light * mix(0.8, 0.95, up)).max(STUCK_AT_LEAST),
    }
}

/// One large check out of all that's seen of the ball, as in the first demo.
fn finished(form: &Form, i: usize) -> Dot {
    const START: [f32; 2] = [-0.70, 0.04];
    const CORNER: [f32; 2] = [-0.22, 0.52];
    const END: [f32; 2] = [0.74, -0.56];
    // Few enough dots to see that it's made of them, where there's room.
    let (lanes, skip) = match form.n {
        ..100 => (1, 1),
        100..250 => (2, 1),
        _ => (3, 2),
    };
    let k = i / 2;
    let each = form.n / 2 / lanes / skip;
    let s = (k / skip / lanes) as f32 / (each - 1).max(1) as f32;
    let off = ((k / skip % lanes) as f32 - (lanes - 1) as f32 / 2.0) * 0.12;
    // Side by side across the stroke; at the corner halfway between its two directions.
    let across = |from: [f32; 2], to: [f32; 2]| {
        let (x, y) = (to[0] - from[0], to[1] - from[1]);
        [-y / x.hypot(y), x / x.hypot(y)]
    };
    let (one, two) = (across(START, CORNER), across(CORNER, END));
    let bend = [0, 1].map(|a| (one[a] + two[a]) * 0.62);
    let (from, to, first, last, s) = match s < 0.36 {
        true => (START, CORNER, one, bend, s / 0.36),
        false => (CORNER, END, bend, two, ((s - 0.36) / 0.64).min(1.0)),
    };
    let [x, y] = [0, 1].map(|a| mix(from[a], to[a], s) + off * mix(first[a], last[a], s));
    let seen = i.is_multiple_of(2) && k.is_multiple_of(skip);
    Dot {
        at: [x, y, 0.0],
        size: 0.95,
        light: if seen { 1.0 } else { 0.0 },
    }
}

/// A small check on the quiet ball.
fn done(form: &Form, i: usize) -> Dot {
    const CORNER: [f32; 2] = [-0.12, 0.3];
    const ENDS: [[f32; 2]; 2] = [[-0.42, 0.0], [0.44, -0.32]];
    if !i.is_multiple_of(2) {
        let mut dot = form.rests_in_half(i / 2);
        dot.light *= 0.4;
        return dot;
    }
    // As close as they look like one stroke; the others stay under the last.
    let stroke = match form.n {
        ..100 => 13,
        100..250 => 19,
        _ => 27,
    };
    let s = (i / 2).min(stroke - 1) as f32 / (stroke - 1) as f32;
    let [x, y] = match s < 0.34 {
        true => [0, 1].map(|a| mix(ENDS[0][a], CORNER[a], s / 0.34)),
        false => [0, 1].map(|a| mix(CORNER[a], ENDS[1][a], (s - 0.34) / 0.66)),
    };
    Dot {
        at: [x, y, 0.9],
        size: 0.95,
        light: if i / 2 < stroke { 1.0 } else { 0.0 },
    }
}
