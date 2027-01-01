//! How the dots move while an agent works, searches, waits and so on: the movements of
//! Thinking Orbs, written anew in Rust for our own dots. From `orb-core.ts` in
//! https://github.com/yogesharc/thinking-orbs (commit 55fd590), which is under the MIT License:
//!
//! Copyright (c) 2026 Yogesh
//!
//! The whole licence is beside this file, in `LICENSE-thinking-orbs`.
//!
//! What's ours: every movement is a function of the time alone, so it can be left and come back
//! to anywhere; the arrow and the text are made of dots that go there, where theirs lights up a
//! thousand that lie there already; the dots lie in the agent's own pattern; who waits comes to
//! rest; and what switched on at once comes in within a few hundredths of a second.
//!
//! As in theirs, y goes up in here, and times are in milliseconds.

use std::cell::OnceCell;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::patterns::Pattern;
use super::{Dot, Dots, State, V, mix, smooth};

/// What the movements need to know of a ball's dots, found once for each pattern and number.
pub(super) struct Form {
    pub n: usize,
    pub pattern: Pattern,
    /// Where they lie at rest, y up.
    dots: Vec<V>,
    /// Three quarters as many, for when a quarter writes.
    most: Vec<V>,
    /// Half as many, for when the other half draws something in front of them.
    fewer: Vec<V>,
    /// A quarter as many, drawn larger.
    few: Vec<V>,
    arms: Vec<V>,
    arrow: Vec<[f32; 2]>,
    letters: Vec<Letter>,
    /// The ways light hops while an agent thinks, which take a moment to find.
    walks: OnceCell<[Vec<usize>; 2]>,
}

fn up([x, y, z]: V) -> V {
    [x, -y, z]
}

impl Form {
    pub fn new(pattern: Pattern, n: usize) -> Form {
        let homes = |n| pattern.homes(n).into_iter().map(up).collect();
        let arms = (1..=n).rev().map(arms).find(|a| a.len() <= n);
        Form {
            n,
            pattern,
            dots: homes(n),
            most: homes(n - n / 4),
            fewer: homes(n / 2),
            few: homes(n / 4),
            arms: arms.unwrap_or_default(),
            arrow: arrow(n / 2),
            letters: letters(n),
            walks: OnceCell::new(),
        }
    }

    fn walks(&self) -> &[Vec<usize>; 2] {
        self.walks.get_or_init(|| walks(&self.dots))
    }

    /// Where dot `i` lies at rest, y down.
    pub fn home(&self, i: usize) -> V {
        up(self.dots[i])
    }

    /// Dot `i` of the ball at rest, and that of a ball of three quarters and of half
    /// as many.
    pub fn rests(&self, i: usize) -> Dot {
        Seen::of(seen(self.dots[i], REST, TILT)).dot()
    }

    pub fn rests_in_most(&self, i: usize) -> Dot {
        Seen::of(seen(self.most[i], REST, TILT)).dot()
    }

    pub fn rests_in_half(&self, i: usize) -> Dot {
        self.behind(i, REST, 1.0).dot()
    }

    /// Dot `i` of half as many, behind what the others draw. In a list the ball stays as full
    /// as it is at rest, or the agent would be gone.
    fn behind(&self, i: usize, yaw: f32, light: f32) -> Seen {
        let mut dot = Seen::of(seen(self.fewer[i], yaw, TILT));
        dot.r *= if self.small() { 1.35 } else { 1.0 };
        dot.a *= self.dims(light);
        dot
    }

    /// How much light is left of a dot that steps back: in a list never so little that only
    /// the others are seen.
    fn dims(&self, to: f32) -> f32 {
        if self.small() { to.max(0.6) } else { to }
    }

    /// At this size a dot is about a pixel, so growing alone hardly shows.
    fn small(&self) -> bool {
        self.n < 100
    }
}

/// How far `t` is into a lap of `long`, from 0 to 1. Right after days, too.
fn lap(t: f64, long: f64) -> f32 {
    (t / long).rem_euclid(1.0) as f32
}

fn ease(x: f32) -> f32 {
    (1.0 - (PI * x).cos()) / 2.0
}

fn hash(n: f32) -> f32 {
    ((n * 127.1).sin() * 43758.547).rem_euclid(1.0)
}

fn held(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn bell(x: f32, wide: f32) -> f32 {
    (-(x / wide).powi(2)).exp()
}

fn angle(a: V, b: V) -> f32 {
    let long = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-6);
    ((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / long)
        .clamp(-1.0, 1.0)
        .acos()
}

fn far2(a: V, b: V) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// Seen from a little above, in radians.
const TILT: f32 = 20.0 * PI / 180.0;
/// How far round a ball at rest is turned.
const REST: f32 = 0.35;

fn seen([x, y, z]: V, yaw: f32, tilt: f32) -> V {
    let ((sy, cy), (st, ct)) = (yaw.sin_cos(), tilt.sin_cos());
    let back = z * cy - x * sy;
    [x * cy + z * sy, y * ct - back * st, y * st + back * ct]
}

/// A dot on its way through a movement: where it's seen, its size and its light.
#[derive(Clone, Copy)]
struct Seen {
    at: V,
    /// How near it is, 0 to 1.
    near: f32,
    r: f32,
    a: f32,
}

impl Seen {
    fn of(at: V) -> Seen {
        let near = (at[2] + 1.0) / 2.0;
        // From nothing just behind the rim to full at the front, so the back leaves no haze.
        let a = ((near - 0.3) / 0.7).max(0.0);
        let r = (0.5 + 1.4 * near) / 1.9;
        Seen { at, near, r, a }
    }

    fn pull(&mut self, by: f32) {
        self.at[0] *= 1.0 - by;
        self.at[1] *= 1.0 - by;
    }

    /// Towards full light.
    fn lit(&mut self, by: f32) {
        self.a += (1.0 - self.a) * by;
    }

    fn dot(self) -> Dot {
        Dot {
            at: up(self.at),
            size: self.r,
            light: self.a,
        }
    }
}

// --- where dots lie -----------------------------------------------------------------------

/// Eight arms wound from pole to pole. Towards the poles every other one stops, then every
/// other of those, so they don't clot. From top to bottom, as the dots of the ball are, so each
/// has a short way there.
fn arms(count: usize) -> Vec<V> {
    let gap = (4.0 * PI / count as f32).sqrt();
    let (n, along) = (8usize, 0.6 * gap);
    let mut all = vec![];
    for m in 0..n {
        let room = if m > 0 { m.isolate_lowest_one() } else { n };
        let crowded = (gap * n as f32 / (TAU * room as f32)).min(1.0).acos();
        let end = crowded.min(85f32.to_radians());
        let mut lat = -end + (m as f32 * 0.618).fract() * along;
        while lat <= end {
            let lon = m as f32 / n as f32 * TAU - lat;
            all.push([lat.cos() * lon.cos(), lat.sin(), lat.cos() * lon.sin()]);
            lat += along / (1.0 + lat.cos().powi(2)).sqrt();
        }
    }
    all.sort_by(|a, b| b[1].total_cmp(&a[1]));
    all
}

/// The classic arrow's outline from its tip, x right and y down, a little taller than half the
/// ball.
const ARROW: [[f32; 2]; 7] = [
    [0.0, 0.0],
    [0.0, 16.0],
    [4.0, 12.0],
    [7.0, 18.0],
    [9.0, 17.0],
    [6.0, 11.0],
    [11.0, 11.0],
];
const ARROW_HIGH: f32 = 1.15;

fn inside(x: f32, y: f32) -> bool {
    let mut hit = false;
    for (i, &[xi, yi]) in ARROW.iter().enumerate() {
        let [xj, yj] = ARROW[(i + ARROW.len() - 1) % ARROW.len()];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            hit = !hit;
        }
    }
    hit
}

/// `n` places that fill the arrow: the closest even rows that have as many, and its outline's
/// corners made sharp by starting right at the edge.
fn arrow(n: usize) -> Vec<[f32; 2]> {
    let filled = |gap: f32| {
        let mut all = vec![];
        for row in 0..(18.0 / (gap * 0.87)) as usize + 1 {
            let y = 0.3 + row as f32 * gap * 0.87;
            let shift = if row % 2 == 1 { gap / 2.0 } else { 0.0 };
            for col in 0..(12.0 / gap) as usize + 1 {
                let x = 0.05 + shift + col as f32 * gap;
                if inside(x, y) {
                    all.push([x, y]);
                }
            }
        }
        all
    };
    let mut gap = 6.0;
    let mut best = filled(gap);
    while gap > 0.2 {
        gap -= 0.02;
        let next = filled(gap);
        if next.len() > n {
            break;
        }
        best = next;
    }
    let scale = ARROW_HIGH / 18.0;
    best.iter().map(|p| p.map(|v| v * scale)).collect()
}

/// A short paragraph, "x" a letter, so words are bars with gaps between.
const TEXT: [&str; 3] = ["xxxx xxx xx", "xxxxx xx xxxx", "xxx xxxxx"];
const CELL: f32 = 0.115;
const LEAD: f32 = 0.38;
const TOP: f32 = 0.38;
const LEFT: f32 = -0.72;

struct Key {
    row: usize,
    col: usize,
    at: f32,
    letter: bool,
}

/// Every key with when it lands: 70 to 130 ms a letter, longer after a word and at a line's end.
fn keys() -> Vec<Key> {
    let mut at = 0.0;
    let mut all = vec![];
    for (row, line) in TEXT.iter().enumerate() {
        for (col, c) in line.chars().enumerate() {
            all.push(Key {
                row,
                col,
                at,
                letter: c == 'x',
            });
            at += match c {
                ' ' => 200.0,
                _ if col + 1 == line.len() => 350.0,
                _ => 70.0 + 60.0 * hash((row * 31 + col) as f32),
            };
        }
    }
    all
}

/// A dot of a letter: where, and when its key lands.
struct Letter {
    at: [f32; 2],
    when: f32,
}

/// How long the whole paragraph stands, goes and the caret returns.
const READ: f32 = 1500.0;

fn letters(n: usize) -> Vec<Letter> {
    let (across, down) = match n {
        ..100 => (1, 1),
        100..250 => (1, 2),
        _ => (2, 3),
    };
    let mut all = vec![];
    for key in keys().iter().filter(|k| k.letter) {
        for i in 0..across * down {
            let (x, y) = (i % across, i / across);
            let at = [
                LEFT + (key.col as f32 + (x as f32 + 0.5) / across as f32) * CELL,
                TOP - key.row as f32 * LEAD - (y as f32 - (down - 1) as f32 / 2.0) * 0.065,
            ];
            all.push(Letter { at, when: key.at });
        }
    }
    all
}

// --- reasoning's walk ---------------------------------------------------------------------

/// The ball's turn, and the hops in it: a whole number, so that a walk fits whole turns.
const THINKS: f64 = 6500.0;
const HOPS: usize = 30;
/// How many turns a walk goes on before it starts over, where it began.
const TURNS: usize = 4;
const TAIL: usize = 5;
const REACH: usize = 24;

fn nearest(dots: &[V], i: usize) -> Vec<usize> {
    let mut all: Vec<usize> = (0..dots.len()).filter(|j| *j != i).collect();
    all.sort_by(|a, b| far2(dots[i], dots[*a]).total_cmp(&far2(dots[i], dots[*b])));
    all.truncate(REACH);
    all
}

/// From neighbour to neighbour, always towards those that face you, with a little chance in it.
/// Two push each other away. At its end a walk is drawn back to where it began.
fn walks(dots: &[V]) -> [Vec<usize>; 2] {
    let near: Vec<Vec<usize>> = (0..dots.len()).map(|i| nearest(dots, i)).collect();
    let long = HOPS * TURNS;
    let facing = |k: usize, hop: usize| {
        let yaw = (hop % HOPS) as f32 / HOPS as f32 * TAU;
        seen(dots[k], yaw, TILT)[2]
    };
    let most = |score: &dyn Fn(usize) -> f32| {
        (0..dots.len())
            .max_by(|a, b| score(*a).total_cmp(&score(*b)))
            .unwrap_or(0)
    };
    let first = most(&|k| facing(k, 0));
    let second = most(&|k| facing(k, 0) + far2(dots[k], dots[first]));
    let mut walks = [vec![first], vec![second]];
    for hop in 0..long - 1 {
        for w in 0..2 {
            let (walk, other) = (&walks[w], walks[1 - w][walks[1 - w].len() - 1]);
            let (from, began) = (walk[walk.len() - 1], walk[0]);
            let recent = &walk[walk.len().saturating_sub(8)..];
            let home = ((hop + 10) as f32 - long as f32).max(0.0) * 0.3;
            let score = |j: usize, k: usize| {
                let apart = 1.2 * far2(dots[k], dots[other]).sqrt().min(0.8);
                facing(k, hop) + 0.35 * hash((hop * 31 + j + w * 977) as f32) + apart
                    - home * far2(dots[k], dots[began]).sqrt()
            };
            let next = (near[from].iter().enumerate())
                .filter(|(_, k)| !recent.contains(k))
                .max_by(|a, b| score(a.0, *a.1).total_cmp(&score(b.0, *b.1)))
                .map_or(near[from][0], |(_, k)| *k);
            walks[w].push(next);
        }
    }
    walks
}

/// How lit each of the last dots of a walk is.
fn trail(walk: &[usize], t: f64) -> [(usize, f32); TAIL] {
    let hops = (t / (THINKS / HOPS as f64)).rem_euclid(walk.len() as f64);
    let (head, part) = (hops as usize, hops.fract() as f32);
    std::array::from_fn(|j| {
        let light = match j {
            0 => ease((part * 2.0).min(1.0)),
            _ => 1.0 - (j as f32 - 1.0 + part) / (TAIL - 1) as f32,
        };
        (walk[(head + walk.len() - j) % walk.len()], light)
    })
}

// --- how the time goes --------------------------------------------------------------------

/// Settles from 0 to 1, shooting over, and lands on 1 at 1.
fn spring(x: f32) -> f32 {
    1.0 - (-4.5 * x).exp() * (3.0 * PI * x).cos() - x * (-4.5f32).exp()
}

/// Turns for 2 s, brakes, springs back more than half of it, and goes on. `w` in radians a ms.
fn rewind(t: f64, w: f32) -> f32 {
    const LONG: f64 = 3200.0;
    let u = lap(t, LONG) * LONG as f32;
    let back = 0.6 * 2100.0 * w;
    let gained = 2200.0 * w - back;
    let now = match u {
        ..2000.0 => u * w,
        2000.0..2200.0 => {
            let x = (u - 2000.0) / 200.0;
            (2000.0 + 200.0 * (x - x * x / 2.0)) * w
        }
        2200.0..3000.0 => 2100.0 * w - back * spring((u - 2200.0) / 800.0),
        _ => 2100.0 * w - back + 100.0 * ((u - 3000.0) / 200.0).powi(2) * w,
    };
    let before = (t / LONG).floor() * gained as f64;
    before.rem_euclid(TAU as f64) as f32 + now
}

/// The places a lens or a pointer goes to, one after the other, never at the rim.
fn spot(k: usize) -> V {
    let k = (k % 64) as f32;
    let (phi, theta) = (
        k * 2.45 + hash(k) * 1.5,
        (15.0 + 30.0 * hash(k + 0.5)).to_radians(),
    );
    [
        theta.sin() * phi.cos(),
        theta.sin() * phi.sin(),
        theta.cos(),
    ]
}

fn glide(a: V, b: V, e: f32) -> V {
    let v: V = std::array::from_fn(|i| mix(a[i], b[i], e));
    let long = far2(v, [0.0; 3]).sqrt();
    v.map(|v| v / long)
}

/// Which lap of `long` it is, in a round of 64, and how far into it.
fn step(t: f64, long: f64) -> (usize, f32) {
    ((t / long).rem_euclid(64.0) as usize, lap(t, long))
}

const TAP: f64 = 1400.0;

/// A pointer glides to the next place, settles, and clicks halfway.
struct Tap {
    at: V,
    click: V,
    /// Milliseconds since the click.
    since: f32,
}

fn tap(t: f64) -> Tap {
    let (k, u) = step(t, TAP);
    let gone = if u < 0.35 { ease(u / 0.35) } else { 1.0 };
    Tap {
        at: glide(spot(k), spot(k + 1), gone),
        click: spot(if u < 0.5 { k } else { k + 1 }),
        since: (if u < 0.5 { u + 0.5 } else { u - 0.5 }) * TAP as f32,
    }
}

impl Tap {
    /// In within 60 ms, out again in 240.
    fn press(&self) -> f32 {
        match self.since {
            s if s < 60.0 => s / 60.0,
            s => (1.0 - (s - 60.0) / 240.0).max(0.0).powi(2),
        }
    }

    /// A click dents what's under it, and a ring runs out from it. Gives how lit the ring is.
    fn clicked(&self, d: &mut Seen) -> f32 {
        let off = angle(d.at, self.click);
        let dent = self.press()
            * match off < 0.5 {
                true => (1.0 - (off / 0.5).powi(2)).powi(2),
                false => 0.0,
            };
        let run = (self.since / 600.0).min(1.0);
        let out = 0.15 + 1.3 * (1.0 - (1.0 - run).powi(2));
        d.pull(0.14 * dent);
        d.r *= 1.0 - 0.35 * dent;
        bell(off - out, 0.18) * (1.0 - run).powi(2) * (self.since / 40.0).min(1.0)
    }
}

/// Carries the front of the ball `by` radians in the direction `way` on the screen.
fn pan([x, y, z]: V, way: f32, by: f32) -> V {
    let (ax, ay) = (-way.sin(), way.cos());
    let (s, c) = by.sin_cos();
    let v = 1.0 - c;
    [
        (c + ax * ax * v) * x + ax * ay * v * y + ay * s * z,
        ax * ay * v * x + (c + ay * ay * v) * y - ax * s * z,
        -ay * s * x + ax * s * y + c * z,
    ]
}

/// The ways a page is scrolled, in degrees. Together they lead back to where they began.
const PANS: [f32; 6] = [90.0, 270.0, 45.0, 180.0, 0.0, 225.0];
const FLICK: f64 = 1500.0;
const SNAP: [f64; 2] = [2600.0, 2100.0];

/// How long the light of who waits takes for a round.
const WAITS: f64 = 8_000.0;

// --- the movements ------------------------------------------------------------------------

/// What's done to a dot of the turning ball.
type Each<'a> = Box<dyn Fn(&mut Seen, usize) + 'a>;

/// Where each dot is in `state` at `t` ms. What's the same for all dots is found here, and the
/// rest for each.
pub(super) fn movement<'a>(state: State, form: &'a Form, t: f64) -> Dots<'a> {
    let turning = |long: f64| lap(t, long) * TAU;
    // Most are the turning ball, and something done to each dot of it.
    let ball = |yaw: f32, each: Each<'a>| -> Dots<'a> {
        Box::new(move |i| {
            let mut d = Seen::of(seen(form.dots[i], yaw, TILT));
            each(&mut d, i);
            d.dot()
        })
    };
    match state {
        State::Working => {
            // A ring of light runs down it, leaning. What it has passed pulls in, and lets go.
            let u = lap(t, 1700.0) * 1700.0;
            let at = 1.5 - 3.0 * ease((u / 1200.0).min(1.0));
            let on = if u < 1200.0 { 1.0 } else { 0.0 };
            let hold = 1.0 - ((u - 1200.0) / 500.0).clamp(0.0, 1.0);
            let ((ts, tc), (rs, rc)) = (30f32.to_radians().sin_cos(), 10f32.to_radians().sin_cos());
            let axis = [-rs * tc, rc * tc, ts];
            ball(
                turning(3000.0),
                Box::new(move |d, _| {
                    let q = (0..3).map(|i| d.at[i] * axis[i]).sum::<f32>();
                    let (g, w) = (bell(q - at, 0.2) * on, held((q - at) / 0.2) * hold);
                    d.lit(g);
                    d.r *= (1.0 + 0.6 * g) * (1.0 - 0.15 * w);
                    d.pull(0.08 * w);
                }),
            )
        }
        State::Gyro => {
            // Its axis goes round like a spinning top's, and its ends twist against each other.
            let round = turning(5000.0);
            let (yaw, twist) = (turning(3000.0), 0.7 * turning(2600.0).sin());
            let tilt = TILT + 10f32.to_radians() * round.cos();
            let (sr, cr) = (12f32.to_radians() * round.sin()).sin_cos();
            Box::new(move |i| {
                let p = form.dots[i];
                let mut d = Seen::of(seen(p, yaw + twist * p[1], tilt));
                let [x, y, z] = d.at;
                d.at = [x * cr - y * sr, x * sr + y * cr, z];
                d.dot()
            })
        }
        State::Reasoning | State::Twins => {
            // Light hops from dot to dot over the dim ball.
            let walks = &form.walks()[..if state == State::Twins { 2 } else { 1 }];
            let lit: Vec<_> = walks.iter().flat_map(|walk| trail(walk, t)).collect();
            ball(
                turning(THINKS),
                Box::new(move |d, i| {
                    let on = lit.iter().filter(|(k, _)| *k == i);
                    let spark = on.fold(0.0f32, |most, (_, light)| most.max(*light));
                    d.a *= form.dims(0.5);
                    d.lit(spark);
                    d.r *= 1.0 + 0.8 * spark;
                }),
            )
        }
        State::Searching => {
            // A lens goes from place to place over the side you see.
            let (k, u) = step(t, 1800.0);
            let lens = glide(
                spot(k),
                spot(k + 1),
                if u < 0.4 { ease(u / 0.4) } else { 1.0 },
            );
            let small = form.small();
            ball(
                turning(13_000.0),
                Box::new(move |d, _| {
                    let off = angle(d.at, lens) / 0.6;
                    let w = (1.0 - off * off).max(0.0).powi(2);
                    d.a *= mix(form.dims(0.45), 1.0, w);
                    d.lit(w);
                    d.r *= (1.0 + 0.9 * w) * if small { 1.0 + 0.4 * w } else { 1.0 };
                    for a in 0..2 {
                        d.at[a] *= 1.0 + 0.12 * w;
                        d.at[a] += (d.at[a] - lens[a]) * 0.35 * w;
                    }
                }),
            )
        }
        State::Lighthouse => {
            // A leaning beam goes round, with a trail behind it.
            let beam = turning(2500.0) - PI;
            let ((lr, lc), (st, ct)) = (30f32.to_radians().sin_cos(), TILT.sin_cos());
            ball(
                turning(13_000.0),
                Box::new(move |d, _| {
                    let [x, y, z] = d.at;
                    let across = x * lc - y * lr;
                    let toward = ct * z - st * (x * lr + y * lc);
                    let off = (across.atan2(toward) - beam + PI).rem_euclid(TAU) - PI;
                    let on = match off < 0.0 {
                        true => (1.0 + off / FRAC_PI_2).max(0.0),
                        false => bell(off, 0.45),
                    };
                    // Right at the beam's own axis it would be everywhere at once.
                    let on = on * smooth(across.hypot(toward) / 0.3);
                    let g = on * (0.25 + 0.75 * held((d.near - 0.4) / 0.3));
                    d.a *= form.dims(0.5);
                    d.lit(g);
                    d.r *= 1.0 + 0.6 * g;
                }),
            )
        }
        State::Background => {
            // A quarter of the dots, twice as large: the others lie behind them.
            let yaw = turning(20_000.0);
            Box::new(move |i| {
                let mut d = Seen::of(seen(form.few[i / 4], yaw, TILT));
                d.r *= 1.9;
                d.a *= if i.is_multiple_of(4) { 1.0 } else { 0.0 };
                d.dot()
            })
        }
        State::Spiral => {
            let yaw = turning(20_000.0);
            Box::new(move |i| {
                let at = form.arms.get(i).copied();
                let mut d = Seen::of(seen(at.unwrap_or(form.dots[i]), yaw, TILT));
                d.a *= if at.is_some() { 1.0 } else { 0.0 };
                d.dot()
            })
        }
        State::Using => {
            // Half the dots are the arrow, the others the dim ball it clicks on.
            let tap = tap(t);
            let on_face = |p: V| {
                let (x, y) = (-0.28 + 0.35 * p[0], 0.56 + 0.35 * p[1]);
                [x, y, (1.0 - x * x - y * y).max(0.0).sqrt()]
            };
            let tap = Tap {
                at: on_face(tap.at),
                click: on_face(tap.click),
                ..tap
            };
            let (yaw, pressed) = (turning(13_000.0), 1.0 - 0.15 * tap.press());
            // Close enough for an arrow, with its dots still to be seen where there's room.
            let size = if form.small() { 0.95 } else { 0.58 };
            Box::new(move |i| {
                if i % 2 == 0 {
                    let lies = form.arrow.get(i / 2);
                    let [x, y] = lies.copied().unwrap_or_default().map(|v| v * pressed);
                    return Dot {
                        at: [tap.at[0] + x, y - tap.at[1], 0.9],
                        size,
                        light: if lies.is_some() { 1.0 } else { 0.0 },
                    };
                }
                let mut d = form.behind(i / 2, yaw, 0.35);
                let ring = tap.clicked(&mut d);
                d.lit(ring * 0.8);
                d.r *= 1.0 + 0.7 * ring;
                d.dot()
            })
        }
        State::Tap => {
            let tap = tap(t);
            ball(
                turning(13_000.0),
                Box::new(move |d, _| {
                    let off = angle(d.at, tap.at) / 0.45;
                    let on = (1.0 - off * off).max(0.0).powi(2);
                    let ring = tap.clicked(d);
                    d.a *= form.dims(0.5);
                    d.lit(on.max(ring));
                    d.r *= 1.0 + 0.7 * ring.max(on * (1.0 - tap.press()));
                }),
            )
        }
        State::Scroll => {
            // Flicked one way after the other, fast at first and coasting to a stop.
            const FLING: f32 = 1.1;
            let flicks = (t / FLICK).rem_euclid(PANS.len() as f64);
            let (k, x) = (flicks as usize, (flicks.fract() as f32 / 0.75).min(1.0));
            let (by, pace) = ((1.0 - (1.0 - x).powi(3)) * FLING, (1.0 - x).powi(2));
            // It starts from a stop within a few frames, and so does its light.
            let pace = pace * (x / 0.05).min(1.0);
            // What the flicks so far did to each direction.
            let moved = |v: V| {
                let before = PANS[..k]
                    .iter()
                    .fold(v, |v, way| pan(v, way.to_radians(), FLING));
                pan(before, PANS[k].to_radians(), by)
            };
            let [a, b, c] = [
                moved([1.0, 0.0, 0.0]),
                moved([0.0, 1.0, 0.0]),
                moved([0.0, 0.0, 1.0]),
            ];
            Box::new(move |i| {
                let [x, y, z] = seen(form.dots[i], 0.4, TILT);
                let at = std::array::from_fn(|i| a[i] * x + b[i] * y + c[i] * z);
                let mut d = Seen::of(at);
                d.a *= mix(form.dims(0.55), 1.0, pace);
                d.dot()
            })
        }
        State::Type => {
            // A paragraph is typed onto the dim ball, stands, and goes.
            let keys = keys();
            let typed = keys[keys.len() - 1].at;
            let long = typed + READ;
            let now = lap(t, long as f64) * long;
            let stays = 1.0 - smooth((now - typed - 900.0) / 300.0);
            // The caret is on its way to where the next key lands.
            let end = [LEFT + TEXT[2].len() as f32 * CELL + 0.04, TOP - 2.0 * LEAD];
            let place = |k: usize| match keys.get(k) {
                Some(key) => [
                    LEFT + key.col as f32 * CELL + 0.04,
                    TOP - key.row as f32 * LEAD,
                ],
                None => end,
            };
            let n = keys.iter().filter(|k| k.at <= now).count();
            let since = now - keys[n.max(1) - 1].at;
            let (from, to) = (place(n.max(1) - 1), place(n));
            let gone = smooth(since / if from[1] == to[1] { 60.0 } else { 220.0 });
            let mut caret = [mix(from[0], to[0], gone), mix(from[1], to[1], gone)];
            // And back to the start, unseen.
            let back = smooth((now - typed - 1200.0) / 300.0);
            caret = [
                mix(caret[0], place(0)[0], back),
                mix(caret[1], place(0)[1], back),
            ];
            let blink = match since > 400.0 {
                true => 0.5 + 0.5 * ((since - 400.0) / 450.0 * PI).cos(),
                false => 1.0,
            };
            let carets = (form.n / 20).min(form.n / 2 - form.letters.len());
            let yaw = turning(13_000.0);
            let size = if form.small() { 0.85 } else { 0.72 };
            Box::new(move |i| {
                let k = i / 2;
                if i % 2 == 1 {
                    let d = form.behind(k, yaw, 0.22);
                    return d.dot();
                }
                let (at, light) = if let Some(letter) = form.letters.get(k) {
                    let old = now - letter.when;
                    let new = 0.25 * (-old.max(0.0) / 120.0).exp();
                    (letter.at, smooth(old / 50.0) * (0.75 + new) * stays)
                } else if k - form.letters.len() < carets {
                    let up = (k - form.letters.len()) as f32 / (carets - 1).max(1) as f32;
                    (
                        [caret[0], caret[1] + (up - 0.5) * 0.2],
                        blink * stays * smooth(now / 60.0),
                    )
                } else {
                    (caret, 0.0)
                };
                Dot {
                    at: [at[0], -at[1], 0.6],
                    size,
                    light,
                }
            })
        }
        State::Zoom => {
            // The side you see swells towards you, holds, and eases back.
            let u = lap(t, 2600.0);
            let zoom = match u {
                ..0.25 => ease(u / 0.25),
                0.25..0.5 => 1.0,
                0.5..0.75 => 1.0 - ease((u - 0.5) / 0.25),
                _ => 0.0,
            };
            ball(
                turning(13_000.0),
                Box::new(move |d, _| {
                    let w = zoom * d.at[2].max(0.0);
                    d.pull(-0.45 * w);
                    d.r *= 1.0 + 0.8 * w;
                    d.a *= held((1.05 - d.at[0].hypot(d.at[1])) / 0.1);
                }),
            )
        }
        State::Snap => {
            // Turns, stops dead, and flashes: caught.
            let [long, spin] = SNAP;
            let (gone, u) = ((t / long).floor() * spin, t.rem_euclid(long));
            let still = (u - spin).max(0.0) as f32;
            let flash = (-still / 220.0).exp() * (still / 35.0).min(1.0) * (1.0 - still / 500.0);
            let yaw = ((gone + u.min(spin)) / 13_000.0).rem_euclid(1.0) as f32 * TAU;
            ball(
                yaw,
                Box::new(move |d, _| {
                    d.a *= form.dims(0.55);
                    d.r *= 1.0 + 0.25 * flash;
                    d.lit(flash);
                }),
            )
        }
        State::Record => {
            let on = (1.0 - 2.0 * lap(t, 1200.0)).abs();
            ball(
                turning(13_000.0),
                Box::new(move |d, _| {
                    d.pull(0.08 * (1.0 - on));
                    d.a *= mix(form.dims(0.3), 1.0, on);
                }),
            )
        }
        State::Retrying => ball(rewind(2.0 * t, TAU / 9000.0), Box::new(|_, _| {})),
        State::Surge => {
            let u = lap(t, 3250.0);
            ball((1.0 - (1.0 - u).powi(3)) * TAU, Box::new(|_, _| {}))
        }
        State::Compacting | State::Fuse => {
            // A line goes over it and packs what it has passed, then all of it lets go.
            let fuse = state == State::Fuse;
            let u = lap(t, 2800.0);
            let s = (u - 0.7) / 0.3;
            let hold = match (u < 0.7, fuse) {
                (true, _) => 1.0,
                (_, true) => (1.0 - s).powi(3),
                _ if s < 0.45 => 1.0 - 1.25 * ease(s / 0.45),
                _ if s < 0.7 => -0.25 * (1.0 - (s - 0.45) / 0.25).powi(2),
                _ => 0.0,
            };
            let packs = if form.small() { 0.12 } else { 0.3 };
            let line = -1.25 + 2.5 * (u / 0.7).min(1.0);
            ball(
                turning(10_000.0),
                Box::new(move |d, _| {
                    let q = d.at[0];
                    let w = held((line - q) / 0.2) * hold;
                    let much = if fuse { 1.0 } else { 1.5 };
                    d.pull(0.2 * much * w);
                    d.r *= 1.0 - packs * much * w;
                    if fuse {
                        let burns = bell(q - line, 0.08) * hold.max(0.0);
                        let g = burns * (d.near / 0.5).min(1.0);
                        d.a *= mix(1.0, form.dims(0.5), w);
                        d.lit(g);
                        d.r *= 1.0 + 0.8 * g;
                    }
                }),
            )
        }
        State::Squeeze => {
            let (yaw, twist) = (turning(10_000.0), 1.4 * turning(2600.0).sin());
            Box::new(move |i| {
                let p = form.dots[i];
                Seen::of(seen(p, yaw + twist * p[1], TILT)).dot()
            })
        }
        State::Waiting => {
            // A light goes round and slowly down, with a long tail, over the dim ball.
            const DOWN: f64 = 3.0 * WAITS;
            let yaw = REST;
            let head = turning(WAITS) + yaw;
            let ahead = TAU / WAITS as f32;
            let down = lap(t, DOWN);
            let glow = (3.0 * (PI * down).sin()).min(1.0);
            ball(
                yaw,
                Box::new(move |d, i| {
                    let [x, y, z] = form.dots[i];
                    let (lat, lon) = (y.asin(), z.atan2(x));
                    let off = (lon - head + PI).rem_euclid(TAU) - PI;
                    let then = down + off / ahead / DOWN as f32;
                    let path = 70f32.to_radians() * (1.0 - 2.0 * then);
                    let wide = if off > 0.0 { 0.12 } else { 1.0 };
                    let end = 1.0 - (off / PI).powi(2);
                    let g = bell(lat - path, 0.28) * bell(off * lat.cos(), wide) * end;
                    let w = glow * g.powf(0.6);
                    d.a *= form.dims(0.5);
                    d.lit(w);
                    d.r *= 1.0 + 1.1 * w;
                }),
            )
        }
        // At rest, and what has no movement in here.
        _ => ball(REST, Box::new(|_, _| {})),
    }
}
