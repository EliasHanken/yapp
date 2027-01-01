//! The thinking ball: a few hundred dots on a ball seen in space, which move differently for
//! each kind of work. A state says where each dot is at a time, how big and how bright; what's
//! drawn is all states mixed by weight, and each weight has a spring. So any state turns into
//! any other, also while it is still turning into a third.

use std::cell::RefCell;
use std::f32::consts::{PI, TAU};
use std::rc::Rc;
use std::sync::Arc;

use gpui::*;

use crate::orbs::{self, Form};
use crate::pieces::SOFT;

/// What an agent is doing, as the ball shows it. Those up to `Blink` move as in thinking-orbs (see
/// [`crate::orbs`]), the rest are ours.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Working,
    Gyro,
    Reasoning,
    Twins,
    Searching,
    Lighthouse,
    Background,
    Spiral,
    Using,
    Tap,
    Scroll,
    Type,
    Zoom,
    Snap,
    Record,
    Retrying,
    Surge,
    Compacting,
    Squeeze,
    Fuse,
    Waiting,
    Idle,
    Blink,
    Reading,
    Editing,
    Helpers,
    YourYes,
    Stuck,
    Done,
}

pub const STATES: [State; 29] = {
    use State::*;
    [
        Working, Gyro, Reasoning, Twins, Searching, Lighthouse, Background, Spiral, Using, Tap,
        Scroll, Type, Zoom, Snap, Record, Retrying, Surge, Compacting, Squeeze, Fuse, Waiting,
        Idle, Blink, Reading, Editing, Helpers, YourYes, Stuck, Done,
    ]
};

/// What ten agents in a list are doing.
pub const TEN: [State; 10] = {
    use State::*;
    [
        Working, Reasoning, Searching, Reading, Editing, Using, Background, Compacting, YourYes,
        Idle,
    ]
};

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Working => "Working",
            State::Gyro => "Working, gyro",
            State::Reasoning => "Reasoning",
            State::Twins => "Reasoning, twins",
            State::Searching => "Searching",
            State::Lighthouse => "Searching, lighthouse",
            State::Background => "In the background",
            State::Spiral => "Background, spiral",
            State::Using => "Using the computer",
            State::Tap => "Computer, tap",
            State::Scroll => "Computer, scroll",
            State::Type => "Computer, type",
            State::Zoom => "Computer, zoom",
            State::Snap => "Computer, snap",
            State::Record => "Computer, record",
            State::Retrying => "Retrying",
            State::Surge => "Retrying, surge",
            State::Compacting => "Compacting",
            State::Squeeze => "Compacting, squeeze",
            State::Fuse => "Compacting, fuse",
            State::Waiting => "Waiting",
            State::Idle => "Idle",
            State::Blink => "Idle, blink",
            State::Reading => "Reading",
            State::Editing => "Editing",
            State::Helpers => "Helpers at work",
            State::YourYes => "Waiting for your yes",
            State::Stuck => "Stuck",
            State::Done => "Done",
        }
    }

    pub fn next(self) -> State {
        STATES[(self as usize + 1) % STATES.len()]
    }

    /// How long its next frame may wait at `t`, in seconds. Those that can stand for hours are
    /// slow enough for few frames, and only the moments when they move quickly get all.
    fn waits(self, t: f64) -> f32 {
        const ALL: f32 = 1.0 / 60.0;
        let (slow, every, quick): (f32, f64, f64) = match self {
            State::Idle => return 1.0 / 12.0,
            State::Waiting | State::YourYes => return 1.0 / 20.0,
            State::Background | State::Spiral => return 1.0 / 30.0,
            State::Blink => (1.0 / 12.0, orbs::BLINKS / 1000.0, 0.43),
            State::Stuck => (1.0 / 12.0, STUCK, TRIES),
            _ => return ALL,
        };
        let now = t.rem_euclid(every);
        match now < quick {
            true => ALL,
            false => slow.min((every - now) as f32).max(ALL),
        }
    }
}

/// How often what's stuck tries to get up, and how long that takes, in seconds.
const STUCK: f64 = 8.0;
const TRIES: f64 = 0.9;

/// One dot: where (the ball is from -1 to 1, y down, z towards you), how big and how bright.
#[derive(Clone, Copy, Default)]
pub struct Dot {
    pub at: [f32; 3],
    pub size: f32,
    pub light: f32,
}

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A number from 0 to 1 that is always the same for a dot, and unlike its neighbours'.
fn chance(i: usize) -> f32 {
    ((i as f32 * 12.9898).sin() * 43758.547).rem_euclid(1.0)
}

fn turn([x, y, z]: [f32; 3], around: f32, tilt: f32) -> [f32; 3] {
    let ((s, c), (ts, tc)) = (around.sin_cos(), tilt.sin_cos());
    let (x, z) = (x * c + z * s, z * c - x * s);
    [x, y * tc - z * ts, y * ts + z * tc]
}

/// The place of the `i`th of `n` dots spread evenly over a ball.
pub fn on_ball(i: usize, n: usize) -> [f32; 3] {
    let y = (2.0 * (i as f32 + 0.5) / n as f32 - 1.0).clamp(-1.0, 1.0);
    let (s, c) = (i as f32 * 2.399_963_2).sin_cos();
    let r = (1.0 - y * y).sqrt();
    [r * c, y, r * s]
}

/// A dot on a ball: smaller and dimmer the further back.
fn round(at: [f32; 3], light: f32) -> Dot {
    let near = smooth((at[2] + 0.45) / 1.45);
    Dot {
        at,
        size: mix(0.5, 1.0, near),
        light: light * mix(0.07, 1.0, near),
    }
}

/// Where each dot is in `state` at `t` seconds.
fn movement<'a>(state: State, form: &'a Form, t: f64) -> Box<dyn Fn(usize) -> Dot + 'a> {
    use State::*;
    match state {
        Reading | Editing | Helpers | YourYes | Stuck | Done => {
            Box::new(move |i| ours(state, i, form.n, t))
        }
        _ => orbs::movement(state, form, t * 1000.0),
    }
}

/// Where dot `i` of `n` is in one of our own states.
fn ours(state: State, i: usize, n: usize, t: f64) -> Dot {
    // For the flat shapes every second dot is enough; the others hide behind them.
    let (half, twin) = (n / 2, i % 2 == 1);
    let k = (i / 2).min(half - 1);
    // How far into a lap of so many seconds, and how far round at so much a second. Found before
    // it's made short, or it would stutter after a few hours.
    let lap = |long: f64| (t / long).rem_euclid(1.0) as f32;
    let round_at = |pace: f64| (t * pace).rem_euclid(TAU as f64) as f32;
    let p = on_ball(i, n);
    match state {
        State::Reading => {
            // Lines on a page; what's being read is bright.
            let rows = if n < 100 {
                4
            } else if n < 250 {
                5
            } else {
                7
            };
            let (row, each) = (k * rows / half, half.div_ceil(rows));
            let first = (row * half).div_ceil(rows);
            let long = 1.55 - 0.5 * chance(row * 7 + 3) * (row % 3) as f32 / 2.0;
            let x = (k - first) as f32 / (each - 1).max(1) as f32 * long - 0.78;
            let y = (row as f32 / (rows - 1) as f32 - 0.5) * 1.3;
            let eye = lap(rows as f64 / 0.9) * rows as f32;
            // It comes in before the line's start and leaves after its end, and what was read
            // dims again as the page starts over, so nothing jumps.
            let along = eye.fract() * 2.5 - 1.25;
            let here = row == eye as usize;
            let lit = match here {
                true => 1.0 - ((x - along).abs() / 0.42).min(1.0),
                false => 0.0,
            };
            let read = row < eye as usize || (here && x < along);
            let over = smooth((rows as f32 - eye) / 0.5);
            Dot {
                at: [x, y, 0.0],
                size: 0.62 + 0.38 * lit,
                light: if twin {
                    0.0
                } else {
                    mix(if read { 0.28 + 0.27 * over } else { 0.28 }, 1.0, lit)
                },
            }
        }
        State::Editing => {
            // A line is written: it runs out of a bright point, stands, and is taken up again
            // from its start. Then the point goes back and writes the next.
            let each = match n {
                ..100 => half,
                100..250 => 36,
                _ => 58,
            };
            let now = lap(3.4);
            let part = |from: f32, to: f32| smooth((now - from) / (to - from));
            let (head, tail, back) = (part(0.0, 0.55), part(0.62, 0.86), part(0.86, 1.0));
            let own = k as f32 / (each - 1) as f32;
            if twin {
                // What it's written on, so there's never only a point.
                return Dot {
                    at: [-0.86 + 1.72 * own.min(1.0), 0.62, 0.0],
                    size: 0.6,
                    light: if k < each { 0.3 } else { 0.0 },
                };
            }
            let s = own.clamp(tail, head);
            let a = s * TAU * 2.5;
            let at = [-0.86 + 1.72 * s, -0.36 * a.sin() * (1.0 - 0.3 * s)];
            // On its way back the point goes below the line.
            let home = [-1.72 * back, 0.30 * (back * PI).sin()];
            // What's just been written is brightest.
            let fresh = 1.0 - ((head - s) / 0.25).min(1.0) * (1.0 - tail);
            Dot {
                at: [at[0] + home[0], at[1] + home[1], 0.0],
                size: 0.85 + 0.35 * fresh,
                light: if k >= each {
                    0.0
                } else {
                    mix(0.55, 1.0, fresh)
                },
            }
        }
        State::Helpers => {
            // Parts into four, which circle and come back.
            let apart = smooth((0.5 - 0.5 * (lap(4.6) * TAU).cos()) * 1.5);
            let a = (i % 4) as f32 * TAU / 4.0 + round_at(0.8);
            // Each a ball of its own, evenly spread.
            let own = on_ball(i / 4, n / 4);
            let q = turn(
                std::array::from_fn(|a| mix(p[a], own[a], apart)),
                round_at(1.3),
                0.3,
            );
            let middle = [0.62 * a.cos(), 0.62 * a.sin(), 0.25 * (a * 2.0).sin()];
            let small = mix(0.95, 0.36, apart);
            let mut d = round(q, 0.9);
            d.at = std::array::from_fn(|n| q[n] * small + middle[n] * apart);
            d.size *= mix(1.0, 0.72, apart);
            d
        }
        State::YourYes => {
            // A small calm ball, and a ring that goes out from it: it's your turn.
            let out = lap(4.0);
            if i.is_multiple_of(3) {
                let a = i as f32 / n as f32 * TAU;
                let far = mix(0.5, 1.0, 1.0 - (1.0 - out).powi(2));
                let light = (1.0 - out) * smooth(out * 8.0);
                return Dot {
                    at: [far * a.cos(), far * a.sin(), 0.0],
                    size: 0.7,
                    light,
                };
            }
            let beat = 1.0 + 0.07 * (out * TAU).cos();
            let own = on_ball(i - i / 3 - 1, n - n.div_ceil(3));
            round(turn(own, round_at(0.15), 0.3).map(|v| v * 0.48 * beat), 1.0)
        }
        State::Stuck => {
            // Sunk together; it tries to get up now and then, and sinks back.
            let go = lap(STUCK) * (STUCK / TRIES) as f32;
            let up = (go.min(1.0) * PI).sin().max(0.0);
            let shake = up * 0.035 * (round_at(46.0) + p[1] * 9.0).sin();
            let [x, y, z] = turn(p, 0.25 * round_at(0.4).sin(), 0.3);
            let tall = mix(0.30, 0.52, up);
            let mut d = round([x, y, z], 0.42 + 0.4 * up);
            d.at = [
                x * mix(0.98, 0.88, up) + shake,
                0.92 - tall + y * tall,
                z * 0.9,
            ];
            d
        }
        State::Done => {
            // A check, still. Few enough dots to see it's made of them, where there's room.
            let (lanes, skip) = match n {
                ..100 => (1, 1),
                100..250 => (2, 1),
                _ => (3, 2),
            };
            let (corner, a, b) = ([-0.22, 0.52], [-0.70, 0.04], [0.74, -0.56]);
            let each = half / lanes / skip;
            let s = (k / skip / lanes) as f32 / (each - 1).max(1) as f32;
            let off = ((k / skip % lanes) as f32 - (lanes - 1) as f32 / 2.0) * 0.12;
            let (from, to, s) = match s < 0.36 {
                true => (a, corner, s / 0.36),
                false => (corner, b, ((s - 0.36) / 0.64).min(1.0)),
            };
            // Side by side across the stroke; at the corner halfway between its two directions.
            let way = |u: [f32; 2], v: [f32; 2]| {
                let (x, y) = (v[0] - u[0], v[1] - u[1]);
                [-y / x.hypot(y), x / x.hypot(y)]
            };
            let (one, two) = (way(a, corner), way(corner, b));
            let bend = [(one[0] + two[0]) * 0.62, (one[1] + two[1]) * 0.62];
            let (first, last) = if from == a { (one, bend) } else { (bend, two) };
            let at = |c: usize| mix(from[c], to[c], s) + off * mix(first[c], last[c], s);
            Dot {
                at: [at(0), at(1), 0.0],
                size: 0.95,
                light: if twin || !k.is_multiple_of(skip) {
                    0.0
                } else {
                    1.0
                },
            }
        }
        _ => unreachable!("moves as in thinking-orbs"),
    }
}

/// The most any dot that can be seen moves, or changes its light, in 1/240 s of each state's
/// first minute, and of a minute after three days. A jump shows as far more than the others.
pub fn jumps() {
    for state in STATES {
        for n in [64, 160, 400] {
            let form = Form::new(n);
            let (mut moved, mut lit) = ((0.0f32, 0.0), (0.0f32, 0.0));
            for from in [0.0, 259_200.0] {
                let at = |t: f64| -> Vec<Dot> { (0..n).map(movement(state, &form, t)).collect() };
                let mut before = at(from);
                for step in 1..240 * 60 {
                    let t = from + step as f64 / 240.0;
                    let now = at(t);
                    for (now, before) in now.iter().zip(&before) {
                        let far = (now.at[0] - before.at[0]).hypot(now.at[1] - before.at[1]);
                        if before.light.min(now.light) > 0.05 && far > moved.0 {
                            moved = (far, t);
                        }
                        if (now.light - before.light).abs() > lit.0 {
                            lit = ((now.light - before.light).abs(), t);
                        }
                    }
                    before = now;
                }
            }
            println!(
                "{state:?}, {n} dots: moves {:.3} at {:.2} s, light {:.3} at {:.2} s",
                moved.0, moved.1, lit.0, lit.1
            );
        }
    }
}

/// How the dots are put on the screen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Draw {
    /// A picture computed by us.
    Picture,
    /// One small round icon, moved and sized for each by the graphics card.
    Icons,
}

/// How many dots a ball of this width has.
fn many(side: f32) -> usize {
    match side {
        s if s < 32.0 => 64,
        s if s < 90.0 => 160,
        _ => 400,
    }
}

/// The same for all balls of one size, as its walks take a moment to find.
fn form(n: usize) -> Rc<Form> {
    thread_local!(static FORMS: RefCell<Vec<Rc<Form>>> = const { RefCell::new(vec![]) });
    FORMS.with_borrow_mut(|forms| {
        if let Some(form) = forms.iter().find(|form| form.n == n) {
            return form.clone();
        }
        forms.push(Rc::new(Form::new(n)));
        forms[forms.len() - 1].clone()
    })
}

/// One ball: its dots and the springs between its states.
pub struct Ball {
    pub side: f32,
    pub state: State,
    pub draw: Draw,
    form: Rc<Form>,
    weights: [SpringState; STATES.len()],
    last: Rc<RefCell<Option<Arc<RenderImage>>>>,
}

/// A dot on the screen: its middle and radius in px from the ball's corner, and its light.
pub type Spot = [f32; 4];

impl Ball {
    pub fn new(side: f32, state: State) -> Self {
        let mut weights = [SpringState::default(); STATES.len()];
        weights[state as usize].position = 1.0;
        Ball {
            side,
            state,
            draw: Draw::Icons,
            form: form(many(side)),
            weights,
            last: Rc::default(),
        }
    }

    fn target(&self, i: usize) -> f32 {
        (i == self.state as usize) as u8 as f32
    }

    /// Lets the springs go on for `time` seconds; straight to the end with less motion.
    pub fn pass(&mut self, time: f32, less: bool) {
        for i in 0..STATES.len() {
            let (to, now) = (self.target(i), self.weights[i]);
            self.weights[i] = match less || SOFT.is_settled(now, to, 0.002) {
                true => SpringState {
                    position: to,
                    velocity: 0.0,
                },
                false => SOFT.step(now, to, time),
            };
        }
    }

    /// How far it is `state`, 0 to 1.
    pub fn weight(&self, state: State) -> f32 {
        self.weights[state as usize].position
    }

    /// How long the next frame may wait at `t`, in seconds; none for a check that has settled.
    pub fn waits(&self, t: f64) -> Option<f32> {
        if (0..STATES.len()).any(|i| self.weights[i].position != self.target(i)) {
            return Some(1.0 / 60.0);
        }
        (self.state != State::Done).then(|| self.state.waits(t))
    }

    fn spots(&self, t: f64) -> Vec<Spot> {
        self.spots_at(self.side, t)
    }

    /// Its dots as if it were `side` wide, for a ball that grows on its way.
    pub fn spots_at(&self, side: f32, t: f64) -> Vec<Spot> {
        let n = self.form.n;
        let middle = side / 2.0;
        let ball = middle * 0.90;
        let big = ball * (4.0 * PI / n as f32).sqrt() * if n < 100 { 0.23 } else { 0.20 };
        let on: Vec<_> = (STATES.iter().zip(&self.weights))
            .filter(|(_, weight)| weight.position > 0.001)
            .map(|(state, weight)| (movement(*state, &self.form, t), weight.position))
            .collect();
        let mut spots = Vec::with_capacity(n);
        for i in 0..n {
            let mut d = Dot::default();
            if let [(only, _)] = &on[..] {
                d = only(i);
            } else {
                // Each dot sets off a little earlier or later than the next.
                let keen = 0.6 + 1.3 * chance(i);
                let (mut all, mut most) = (0.0, 0.0f32);
                for (state, w) in &on {
                    let w = w.powf(keen);
                    let one = state(i);
                    for a in 0..3 {
                        d.at[a] += one.at[a] * w;
                    }
                    d.size += one.size * w;
                    d.light += one.light * w;
                    (all, most) = (all + w, most.max(w));
                }
                // And swings out on the way.
                let swing = 1.0 + 0.9 * (1.0 - most / all) * (chance(i + 57) - 0.3);
                d.at = d.at.map(|v| v / all * swing);
                (d.size, d.light) = (d.size / all, d.light / all);
            }
            if d.light < 0.02 {
                continue;
            }
            let near = 1.0 / (1.0 - 0.12 * d.at[2]);
            let at = |v: f32| middle + v * ball * near * 0.97;
            spots.push([
                at(d.at[0]),
                at(d.at[1]),
                big * d.size * near,
                d.light.min(1.0),
            ]);
        }
        spots
    }

    /// What to paint at `t` seconds, as an element of the ball's size.
    pub fn element(&self, t: f64) -> Canvas<()> {
        let (spots, draw, side, last) = (self.spots(t), self.draw, self.side, self.last.clone());
        canvas(
            |_, _, _| {},
            move |b, _, window, cx| match draw {
                Draw::Icons => icons(&spots, b.origin, white(), window, cx),
                Draw::Picture => {
                    let picture = picture(&spots, side, window.scale_factor());
                    window
                        .paint_image(b, b, Corners::default(), picture.clone(), 0, false)
                        .ok();
                    if let Some(old) = last.borrow_mut().replace(picture) {
                        window.drop_image(old).ok();
                    }
                }
            },
        )
        .size(px(side))
    }
}

const ROUND: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="7"/></svg>"#;

/// The dots in one colour, each as bright as it is.
pub fn icons(spots: &[Spot], from: Point<Pixels>, color: Hsla, window: &mut Window, cx: &App) {
    let scale = window.scale_factor();
    let name = SharedString::new_static("feel-round-dot");
    for &[x, y, r, light] in spots {
        // The icon is kept at a few sizes, and the nearest above is made smaller to fit.
        let wide = 2.0 * r * scale * 16.0 / 14.0;
        let kept = [2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0]
            .into_iter()
            .find(|k| *k >= wide)
            .unwrap_or(24.0);
        let b = Bounds::new(from, size(px(kept / scale), px(kept / scale)));
        let by = wide / kept;
        // GPUI puts it on whole pixels first; from there to its own middle, whole or not.
        let first = |v: Pixels| (f32::from(v) * scale).round() + kept / 2.0;
        let (fx, fy) = (first(from.x), first(from.y));
        let (tx, ty) = (
            (f32::from(from.x) + x) * scale,
            (f32::from(from.y) + y) * scale,
        );
        let moved = TransformationMatrix {
            rotation_scale: [[by, 0.0], [0.0, by]],
            translation: [tx - by * fx, ty - by * fy],
        };
        window
            .paint_svg(
                b,
                name.clone(),
                Some(ROUND),
                moved,
                color.opacity(light),
                cx,
            )
            .ok();
    }
}

fn picture(spots: &[Spot], side: f32, scale: f32) -> Arc<RenderImage> {
    let wide = (side * scale).round() as usize;
    let mut light = vec![0.0f32; wide * wide];
    for &[x, y, r, l] in spots {
        let (x, y, r) = (x * scale, y * scale, r * scale);
        let span =
            |v: f32| ((v - r - 1.0).max(0.0) as usize)..((v + r + 2.0).max(0.0) as usize).min(wide);
        for py in span(y) {
            for px in span(x) {
                let far = (px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y);
                let here = &mut light[py * wide + px];
                *here += (r + 0.5 - far).clamp(0.0, 1.0) * l * (1.0 - *here);
            }
        }
    }
    let bytes = light
        .iter()
        .flat_map(|l| [255, 255, 255, (l * 255.0) as u8])
        .collect();
    let buffer =
        image::RgbaImage::from_raw(wide as u32, wide as u32, bytes).expect("the size fits");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}
