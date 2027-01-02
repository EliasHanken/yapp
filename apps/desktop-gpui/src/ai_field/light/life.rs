//! How the light lives: what it's told, as springs, so that nothing of it is ever cut, and the
//! slow clocks of its own. [`Life::at`] is what of it is drawn.

use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use gpui::{Bounds, Hsla, Pixels, Point, px, rgb};

use super::super::mood::Mood;
use super::edge::Edge;
use super::{Told, bell, part};
use crate::motion::{self, Movement, Moving, mix, plain};

/// Its colours, one after the other round the edge: on a dark ground and on a light one.
const ON_DARK: [u32; 5] = [0x6b7aff, 0x9fd8ff, 0xffffff, 0xffbda8, 0xd79bff];
const ON_LIGHT: [u32; 5] = [0x4656ff, 0x28a8ff, 0x8c6bff, 0xff805c, 0xcc4dff];
/// While it waits for you, on dark and on light: between these two.
const WARM: [[u32; 2]; 2] = [[0xffb03a, 0xf08a00], [0xffd99a, 0xffab2e]];
/// An agent's own colour, on dark and on light. Only a little of it is in the light.
pub(super) const TINTS: [[u32; 2]; 4] = [
    [0x7480ff, 0x4150f5],
    [0x35d6b2, 0x00a07e],
    [0xff86cc, 0xd83a97],
    [0x6fc8ff, 0x0f8fe0],
];
const TINTED: f32 = 0.34;
/// On a white ground the same light looks stronger.
const STRONG_ON_LIGHT: f32 = 0.72;

/// A breath at rest, and once round for the colours, in seconds.
const BREATH: f32 = 7.0;
const DRIFT: f32 = 80.0;
/// How long it goes round once as the work is done.
const SWEEP: f32 = 1.7;
/// How often in a second the swells go round while the agent thinks, and the bright heads while
/// it builds.
const THINKS: f32 = 0.085;
const BUILDS: f32 = 0.36;

/// After this long without you it falls asleep, and [`ASLEEP`] later nothing of it is drawn. So
/// at rest it's drawn for 30 seconds at the most.
pub(super) const ALONE: Duration = Duration::from_secs(24);
const ASLEEP: Movement = plain(4000.0);
const WAKES: Movement = plain(1200.0);

/// Between two pictures: as it comes, and goes round once; while anything else of it changes or
/// the agent works, which is as often as an agent's ball is drawn and in the same frames; and at
/// rest.
pub(super) const COMES: Duration = Duration::from_micros(16_667);
pub(super) const WORKS: Duration = Duration::from_micros(33_333);
pub(super) const RESTS: Duration = Duration::from_micros(83_333);
/// A picture that comes later than this goes on from where it was.
const LATE: f32 = 0.1;

/// It stays bright round the caret for so long after the last letter.
const WRITES: Duration = Duration::from_millis(900);
/// From further away than this the pointer does nothing to it.
const FAR: f32 = 400.0;

/// So many helpers have a light of their own, in the gaps of the two heads. With more it would
/// only flicker: the words under the field say how many there are.
pub(super) const CREW: usize = 5;
const CREW_AT: [f32; CREW] = [0.25, 0.75, 0.38, 0.88, 0.63];

pub(super) struct Life {
    told: Told,
    lit: Moving,
    thinks: Moving,
    builds: Moving,
    needs: Moving,
    typed: Moving,
    /// The pointer is near, and where it is.
    near: Moving,
    pointer: [Moving; 2],
    awake: Moving,
    crew: [Moving; CREW],
    tints: [Moving; TINTS.len()],
    /// How far each of its clocks is, from 0 to 1.
    breath: f32,
    drift: f32,
    runs: f32,
    /// Helpers sway between the heads, in turns that don't begin again with each lap.
    sways: f32,
    /// Once round as the work is done: 1 when that's over.
    sweep: f32,
    /// You last did something.
    you: Instant,
    drawn: Instant,
    was_seen: bool,
}

fn share(on: bool) -> f32 {
    if on { 1.0 } else { 0.0 }
}

/// Sends `moving` to `to`, if it isn't on its way there.
fn go(moving: &mut Moving, to: f32, by: Movement, now: Instant) {
    if moving.goal() != to {
        moving.go(to, by, now);
    }
}

impl Life {
    pub(super) fn new(told: &Told, now: Instant) -> Self {
        let still = |on: bool| Moving::share(share(on), now);
        Life {
            told: told.clone(),
            lit: still(told.lit),
            thinks: still(told.mood == Mood::Thinks),
            builds: still(matches!(told.mood, Mood::Builds { .. })),
            needs: still(told.mood == Mood::Needs),
            typed: still(false),
            near: still(false),
            pointer: [Moving::points(0.0, now); 2],
            awake: still(true),
            crew: std::array::from_fn(|i| still(told.helpers() > i)),
            tints: std::array::from_fn(|i| still(i == told.tint)),
            breath: 0.0,
            drift: 0.0,
            runs: 0.0,
            sways: 0.0,
            sweep: 1.0,
            you: now,
            drawn: now,
            was_seen: false,
        }
    }

    /// Lets the time go on until `now`, with what it's `told`. How long until the next picture, if
    /// there's one.
    pub(super) fn go_on(
        &mut self,
        told: &Told,
        now: Instant,
        seen: bool,
        less: bool,
    ) -> Option<Duration> {
        let passed = now.saturating_duration_since(self.drawn).as_secs_f32();
        self.drawn = now;
        if told.mood != self.told.mood {
            self.you = now;
            self.sweep = if told.mood == Mood::Done { 0.0 } else { 1.0 };
        }
        let did = [told.you, told.typed].into_iter().flatten().max();
        self.you = did.map_or(self.you, |did| did.max(self.you));
        if seen && !self.was_seen {
            self.you = now;
        }
        self.was_seen = seen;
        self.told = told.clone();
        self.aim(now, less);
        // In the chat there's no light, and nothing of it goes on.
        if !told.lit && !self.lit.moves(now) {
            self.sweep = 1.0;
            return None;
        }
        if seen {
            self.clocks(passed.min(LATE), now, less);
        }
        let works = self.works();
        match () {
            _ if !seen => None,
            _ if self.sweep < 1.0 || self.lit.moves(now) => Some(COMES),
            _ if self.changes(now) => Some(WORKS),
            _ if less || told.mood == Mood::Needs => None,
            _ if works => Some(WORKS),
            // Also as it falls asleep: its breath only gets slower then.
            _ if self.awake.goal() > 0.0 || self.awake.moves(now) => Some(RESTS),
            _ => None,
        }
    }

    fn works(&self) -> bool {
        matches!(self.told.mood, Mood::Thinks | Mood::Builds { .. })
    }

    /// Where each spring goes now.
    fn aim(&mut self, now: Instant, less: bool) {
        let (lit, mood) = (self.told.lit, self.told.mood);
        match less {
            // It's there at once. All the rest only gets brighter and fades.
            true => self.lit.stand(share(lit), now),
            false => {
                let by = if lit { motion::LIGHT } else { motion::LEAVING };
                go(&mut self.lit, share(lit), by, now);
            }
        }
        go(
            &mut self.thinks,
            share(mood == Mood::Thinks),
            plain(1300.0),
            now,
        );
        go(
            &mut self.builds,
            share(matches!(mood, Mood::Builds { .. })),
            plain(1300.0),
            now,
        );
        go(
            &mut self.needs,
            share(mood == Mood::Needs),
            plain(900.0),
            now,
        );
        for (i, one) in self.crew.iter_mut().enumerate() {
            go(one, share(i < self.told.helpers()), plain(900.0), now);
        }
        for (i, one) in self.tints.iter_mut().enumerate() {
            go(one, share(i == self.told.tint), plain(900.0), now);
        }
        let writes = self.told.typed.is_some_and(|typed| now < typed + WRITES);
        let by = plain(if writes { 350.0 } else { 1600.0 });
        go(&mut self.typed, share(writes), by, now);
        let awake = self.works() || now < self.you + ALONE;
        let by = if awake { WAKES } else { ASLEEP };
        go(&mut self.awake, share(awake), by, now);
    }

    fn clocks(&mut self, passed: f32, now: Instant, less: bool) {
        self.sweep = (self.sweep + passed / SWEEP).min(1.0);
        if less {
            return;
        }
        let calm = self.awake.at(now) * (1.0 - self.needs.at(now));
        self.breath = (self.breath + passed / BREATH * calm).fract();
        self.drift = (self.drift + passed / DRIFT * calm).fract();
        let runs = THINKS * self.thinks.at(now) + BUILDS * self.builds.at(now);
        self.runs = (self.runs + passed * runs).fract();
        self.sways = (self.sways + passed * runs * 2.1) % TAU;
    }

    /// Whether anything of it that's seen by itself is on its way.
    fn changes(&self, now: Instant) -> bool {
        let single = [
            &self.thinks,
            &self.builds,
            &self.needs,
            &self.typed,
            &self.near,
        ];
        let all = single.into_iter().chain(&self.pointer);
        let mut all = all.chain(&self.crew).chain(&self.tints);
        all.any(|one| one.moves(now))
    }

    /// The pointer is at `at`, or has left the window. Whether it has to be drawn for that before
    /// it would be anyway.
    pub(super) fn pointer(
        &mut self,
        at: Option<Point<Pixels>>,
        field: Bounds<Pixels>,
        now: Instant,
    ) -> bool {
        let slept = self.awake.goal() == 0.0;
        if at.is_some() {
            self.you = now;
        }
        let at = at.filter(|at| away(*at, field) < FAR);
        let changes = at.is_some() || self.near.goal() > 0.0;
        if let Some(at) = at {
            let begins = self.near.at(now) < 0.02;
            for (one, to) in self.pointer.iter_mut().zip([at.x, at.y]) {
                if begins {
                    one.stand(to.into(), now);
                }
                go(one, to.into(), plain(550.0), now);
            }
        }
        let by = plain(if at.is_some() { 900.0 } else { 1400.0 });
        go(&mut self.near, share(at.is_some()), by, now);
        let rests = matches!(self.told.mood, Mood::Rest | Mood::Done);
        let waited = now.saturating_duration_since(self.drawn) >= WORKS;
        self.told.lit && waited && (slept || (changes && rests))
    }

    /// What's drawn of it now, on `edge`.
    pub(super) fn at(&self, edge: Edge, less: bool, now: Instant) -> Moment {
        let soft = |one: &Moving| one.at(now).clamp(0.0, 1.0);
        let (thinks, builds, needs) = (soft(&self.thinks), soft(&self.builds), soft(&self.needs));
        let pointer = self.pointer.map(|one| one.at(now));
        let around = edge.around;
        let half = [around.size.width, around.size.height].map(|side| f32::from(side) / 2.0);
        let middle = [around.center().x, around.center().y].map(f32::from);
        let lean = [0, 1].map(|i| {
            let wide = [half[0], half[1] * 3.0][i];
            ((pointer[i] - middle[i]) / wide.max(1.0)).clamp(-1.0, 1.0)
        });
        let at = Point::new(px(pointer[0]), px(pointer[1]));
        Moment {
            dark: self.told.dark,
            lit: self.lit.at(now).clamp(0.0, 1.2),
            rest: part(1.0 - thinks - builds - needs),
            thinks,
            builds,
            needs,
            typed: soft(&self.typed),
            caret: self.told.caret.map(f32::from),
            close: bell(away(at, around) / 190.0) * soft(&self.near),
            pointer,
            lean,
            middle,
            half,
            crew: self.crew.each_ref().map(soft),
            tints: self.tints.each_ref().map(soft),
            tint: self.told.tint,
            breath: self.breath,
            drift: self.drift,
            runs: self.runs,
            sways: self.sways,
            sweep: (self.sweep < 1.0).then_some(self.sweep),
            less,
            from: (self.told.home_in(around) - edge.round).max(0.0) / edge.long(),
            long: edge.long(),
        }
    }
}

/// How far `at` is from `field`.
fn away(at: Point<Pixels>, field: Bounds<Pixels>) -> f32 {
    let x = at.x - at.x.clamp(field.left(), field.right());
    let y = at.y - at.y.clamp(field.top(), field.bottom());
    f32::from(x).hypot(f32::from(y))
}

/// The light at one moment.
#[derive(Clone, Debug)]
pub(super) struct Moment {
    dark: bool,
    pub(super) lit: f32,
    rest: f32,
    thinks: f32,
    builds: f32,
    needs: f32,
    typed: f32,
    caret: Option<f32>,
    /// How near the pointer is, from 0 to 1, where it is, and which way that is from the middle.
    close: f32,
    pointer: [f32; 2],
    lean: [f32; 2],
    middle: [f32; 2],
    half: [f32; 2],
    crew: [f32; CREW],
    tints: [f32; TINTS.len()],
    tint: usize,
    breath: f32,
    drift: f32,
    runs: f32,
    sways: f32,
    sweep: Option<f32>,
    less: bool,
    /// Where it comes from, of the way round, and how long that is.
    from: f32,
    long: f32,
}

impl Moment {
    /// How bright it is `s` of the way round, which is at `p`.
    pub(super) fn bright(&self, s: f32, p: [f32; 2]) -> f32 {
        let off = (s - self.from).rem_euclid(1.0);
        let way = off.min(1.0 - off) * 2.0;
        let here = part((self.lit * 1.15 - way) / 0.15);
        let comes = (1.0 - self.lit).max(0.0).powi(2) * 0.9;
        let [across, down] = [0, 1].map(|i| (p[i] - self.middle[i]) / self.half[i].max(1.0));
        // A breath goes through it from one end to the other.
        let breathes = 0.19 + 0.10 * (TAU * (self.breath - (across + 1.0) / 2.0 * 0.45)).sin();
        let turned = across * self.lean[0] + down * self.lean[1] * 0.4;
        let far = (p[0] - self.pointer[0]).hypot(p[1] - self.pointer[1]);
        let near = self.close * (0.07 * turned + 0.26 * bell(far / 210.0));
        let caret = self.caret.map_or(0.0, |caret| bell((p[0] - caret) / 130.0));
        let writes = self.typed * (0.05 + 0.60 * caret);
        // Two slow swells while it thinks. They draw together into bright heads as it builds.
        let swell = (0.5 + 0.5 * (2.0 * TAU * (s - self.runs)).cos()).powf(1.6);
        let heads = [0.0, 0.5].map(|half| (-7.5 * (self.runs + half - s).rem_euclid(1.0)).exp());
        let heads: f32 = heads.iter().sum();
        let mut bright = self.rest * (breathes + near).max(0.05) + (1.0 - self.builds) * writes;
        bright += self.thinks * (0.20 + 0.36 * swell);
        bright += self.builds * (0.28 + 0.85 * heads);
        bright += self.needs * 0.52;
        bright += self.sweep.map_or(0.0, |sweep| self.sweeps(sweep, off));
        (here * (bright + comes)).max(0.0) * self.strong()
    }

    /// Once round as the work is done, from where the agent is.
    fn sweeps(&self, sweep: f32, off: f32) -> f32 {
        if self.less {
            return 0.4 * (PI * sweep).sin();
        }
        let at = sweep * sweep * (3.0 - 2.0 * sweep);
        let fades = (at * 12.0).min(1.0) * ((1.0 - at) * 7.0).min(1.0);
        1.05 * bell((off - at * 1.06 + 0.03) * self.long / 170.0) * fades
    }

    fn strong(&self) -> f32 {
        if self.dark { 1.0 } else { STRONG_ON_LIGHT }
    }

    fn of(&self, [dark, light]: [u32; 2]) -> Hsla {
        rgb(if self.dark { dark } else { light }).into()
    }

    /// Without anybody's tint.
    fn pale(&self, s: f32) -> Hsla {
        let colors = if self.dark { ON_DARK } else { ON_LIGHT };
        let at = (s + self.drift).rem_euclid(1.0) * 5.0;
        let nth = at as usize;
        let [a, b] = [nth, nth + 1].map(|i| rgb(colors[i % 5]).into());
        mix(a, b, at.fract())
    }

    /// With the agent's tint, and warm while it waits for you.
    pub(super) fn color(&self, s: f32) -> Hsla {
        let mut color = self.pale(s);
        for (tint, here) in TINTS.into_iter().zip(self.tints) {
            color = mix(color, self.of(tint), TINTED * here);
        }
        let warm = 0.5 - 0.5 * (s * TAU * 2.0).cos();
        let warm = mix(self.of(WARM[0]), self.of(WARM[1]), warm * 0.6);
        mix(color, warm, self.needs)
    }

    /// The colour and how bright it is `s` of the way round, with the helpers' lights in it.
    pub(super) fn shines(&self, s: f32, p: [f32; 2]) -> (Hsla, f32) {
        let (mut color, mut bright) = (self.color(s + 0.1), self.bright(s, p));
        for (i, here) in self.crew.into_iter().enumerate() {
            if here < 0.01 {
                continue;
            }
            // Now a little nearer to one of the heads, now to the other.
            let head = self.runs + CREW_AT[i] + 0.05 * (self.sways + i as f32 * 2.0).sin();
            let ahead = (s - head + 0.5).rem_euclid(1.0) - 0.5;
            let one = match ahead > 0.0 {
                true => bell(ahead * self.long / 34.0),
                false => (ahead * 12.0).exp(),
            };
            let one = here * one * self.lit.min(1.0) * self.strong();
            if one > 0.01 {
                color = mix(color, self.helper(i, s, one), part(one * 1.6));
                bright += 0.85 * one;
            }
        }
        (color, bright)
    }

    /// Helper `i`'s light: pale in its middle, which is as near as `core` says, and a colour that
    /// isn't the agent's round it.
    fn helper(&self, i: usize, s: f32, core: f32) -> Hsla {
        let others = (0..TINTS.len()).filter(|nth| *nth != self.tint);
        let own = others.cycle().nth(i).unwrap_or_default();
        let own = mix(self.pale(s), self.of(TINTS[own]), 0.5);
        mix(own, self.of([0xffffff, 0x8f8cff]), 0.45 * core)
    }
}
