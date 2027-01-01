//! The work as it's done: a line on top that says what goes on now, and the steps below it,
//! each born from the ball of who does it, joined by lines, gathered when they're old. It's
//! told things (`job::Tell`) and doesn't know where they come from.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use gpui::Window;

use super::act::Act;
use super::card::Made;
use super::job::{Count, HELPER, LEAD, Part, Result, Step, Tell};
use super::look::{BODY, Draw, HEAD, LABEL, LABEL_BOLD, Out, SMALL, blend, mix, part, r, tall};
use super::motion::{Pace, Roll, Sp, Swap, all, lively, plain};
use super::world::Who;
use crate::dots::{Ball, State};

/// The middles of the two agents' lanes, and where words begin with one and with two.
const LANES: [f32; 2] = [-34.0, 14.0];
const PAD: [f32; 2] = [0.0, 40.0];
const ROW: f32 = 36.0;
/// How long something is shown at least before the next, so it can be read.
const HELD: f32 = 0.6;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Is {
    Going,
    Asking,
    Done,
    Failed,
    Stopped,
}

struct Row {
    step: Step,
    is: Is,
    name: Swap,
    item: Swap,
    count: Option<(Roll, String)>,
    /// From the ball to its place.
    born: Sp,
    y: Sp,
    high: Sp,
    seen: Sp,
    full: Sp,
    check: Sp,
    bad: Sp,
    opened: bool,
    detail: Sp,
    after: Vec<usize>,
}

/// The line on top, or one that's leaving.
struct Head {
    words: String,
    count: Option<Roll>,
    seen: Sp,
    y: Sp,
}

/// A part on its way into the picture.
struct Flight {
    name: &'static str,
    part: Part,
    from: [f32; 2],
    at: f32,
}

/// What an agent's ball does, each thing for a while at least.
pub struct Does {
    pub now: State,
    next: State,
    since: f32,
}

impl Does {
    fn new(state: State) -> Does {
        Does {
            now: state,
            next: state,
            since: HELD,
        }
    }

    fn tick(&mut self, time: f32) {
        self.since += time;
        if self.next != self.now && self.since >= HELD {
            (self.now, self.since) = (self.next, 0.0);
        }
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Stage {
    Going,
    Yours,
    Over,
    Stopped,
}

pub struct Work {
    pub lead: Who,
    pub helper: Who,
    pub stage: Stage,
    pub does: [Does; 2],
    pub made: Option<Made>,
    who: String,
    other: String,
    rows: Vec<Row>,
    heads: Vec<Head>,
    flights: Vec<Flight>,
    ball: Ball,
    two: Sp,
    high: Sp,
    pile: Sp,
    pile_seen: Sp,
    piled: Roll,
    all: bool,
    waits: Sp,
    took: f32,
    answer: String,
    list: &'static [&'static str],
    said: f32,
    listed: Sp,
}

impl Work {
    pub fn new(lead: Who, on: &str) -> Work {
        Work {
            lead,
            helper: lead.helper(),
            stage: Stage::Going,
            does: [Does::new(State::Reasoning), Does::new(State::Idle)],
            made: None,
            who: format!("{} on {on}", lead.name()),
            other: String::new(),
            rows: vec![],
            heads: vec![],
            flights: vec![],
            ball: Ball::new(28.0, State::Helpers),
            two: Sp::part(0.0),
            high: Sp::px(56.0),
            pile: Sp::px(58.0),
            pile_seen: Sp::fade(0.0),
            piled: Roll::new(0),
            all: false,
            waits: Sp::fade(0.0),
            took: 0.0,
            answer: String::new(),
            list: &[],
            said: 0.0,
            listed: Sp::part(0.0),
        }
    }

    pub fn going(&self) -> bool {
        matches!(self.stage, Stage::Going | Stage::Yours)
    }

    fn find(&mut self, key: &str) -> Option<&mut Row> {
        self.rows.iter_mut().rev().find(|row| row.step.key == key)
    }

    fn says(&mut self, words: &str, count: Option<u32>, far: f32) {
        if let Some(head) = self.heads.last_mut()
            && head.words == words
            && head.count.is_some() == count.is_some()
        {
            if let (Some(roll), Some(n)) = (&mut head.count, count) {
                roll.set(n);
            }
            return;
        }
        for head in &mut self.heads {
            head.seen.go(0.0, plain(0.16));
            head.y.go(-12.0 * far, plain(0.2));
        }
        let first = self.heads.is_empty();
        let mut head = Head {
            words: words.to_owned(),
            count: count.map(Roll::new),
            seen: Sp::fade(0.0),
            y: Sp::px(if first { 0.0 } else { 14.0 * far }),
        };
        head.seen.go(1.0, plain(0.26));
        head.y.go(0.0, lively(0.3));
        self.heads.push(head);
        if self.heads.len() > 3 {
            self.heads.remove(0);
        }
    }

    fn counts(&mut self, count: Count, far: f32) {
        let of = count.of.map_or(String::new(), |of| format!("of {of} "));
        if count.head && self.stage == Stage::Going {
            self.says(&format!("{of}{}", count.what), Some(count.n), far);
        }
        let Some(row) = self.find(count.key) else {
            return;
        };
        match &mut row.count {
            Some((roll, _)) => roll.set(count.n),
            None => row.count = Some((Roll::new(count.n), of.trim_end().to_owned())),
        }
        if let Some(of) = count.of {
            row.full.go(count.n as f32 / of as f32, plain(0.3));
        }
        if !count.item.is_empty() {
            row.item.set(count.item, 8.0 * far);
        }
    }

    pub fn tell(&mut self, tell: Tell, pace: Pace) {
        let far = pace.feel.far();
        match tell {
            Tell::Step(step) => {
                if !step.quiet {
                    self.says(step.name, None, far);
                }
                self.does[step.lane].next = step.doing;
                let after = match step.after {
                    [] => (self.rows.iter())
                        .rposition(|row| row.step.lane == step.lane)
                        .into_iter()
                        .collect(),
                    names => (names.iter())
                        .filter_map(|n| self.rows.iter().rposition(|row| row.step.key == *n))
                        .collect(),
                };
                let asks = step.doing == State::YourYes && step.lane == HELPER;
                let mut row = Row {
                    is: if asks { Is::Asking } else { Is::Going },
                    name: Swap::new(step.name),
                    item: Swap::default(),
                    count: None,
                    born: Sp::part(0.0),
                    y: Sp::px(self.top()),
                    high: Sp::px(0.0),
                    seen: Sp::fade(1.0),
                    full: Sp::part(0.0),
                    check: Sp::part(0.0),
                    bad: Sp::part(0.0),
                    opened: false,
                    detail: Sp::part(0.0),
                    after,
                    step,
                };
                row.born.go(1.0, lively(0.46));
                self.rows.push(row);
            }
            Tell::Count(count) => self.counts(count, far),
            Tell::At(key, item) => {
                if let Some(row) = self.find(key) {
                    row.item.set(item, 8.0 * far);
                }
            }
            Tell::Says(key, name) => {
                self.says(name, None, far);
                if let Some(row) = self.find(key) {
                    row.name.set(name, 8.0 * far);
                }
            }
            Tell::Done(key) => self.ends(key, Is::Done),
            Tell::Failed(key) => {
                self.ends(key, Is::Failed);
                self.does[LEAD].next = State::Stuck;
            }
            Tell::Head(words) => self.says(words, None, far),
            Tell::Helper(on) => {
                self.other = format!("{}, {on}", self.helper.name());
                self.two.go(1.0, lively(0.5));
                self.does[HELPER].next = State::Helpers;
            }
            Tell::Made(key, part, name) => {
                let from = match self.find(key) {
                    Some(row) => [150.0, row.y.v + 18.0],
                    None => [0.0, 0.0],
                };
                self.made.get_or_insert_with(Made::new);
                self.flights.push(Flight {
                    name,
                    part,
                    from,
                    at: 0.0,
                });
            }
            Tell::Asks => {
                self.stage = Stage::Yours;
                self.waits.go(1.0, plain(0.2));
                self.does[LEAD].next = State::Waiting;
                self.says("Needs your yes", None, far);
            }
            Tell::Over(result) => self.over(result),
        }
    }

    fn ends(&mut self, key: &str, is: Is) {
        let Some(row) = self.find(key) else {
            return;
        };
        let (lane, key) = (row.step.lane, row.step.key);
        row.is = is;
        row.full.go(1.0, plain(0.2));
        row.item.set("", 6.0);
        match is {
            Is::Done => row.check.go(1.0, lively(0.34)),
            _ => row.bad.go(1.0, lively(0.34)),
        }
        // Whoever has nothing to do waits for the other.
        let busy = (self.rows.iter())
            .any(|row| row.step.lane == lane && row.is == Is::Going && row.step.key != key);
        if !busy && lane == HELPER {
            self.does[HELPER].next = State::Waiting;
        }
    }

    pub fn answer(&mut self) {
        self.stage = Stage::Going;
        self.waits.go(0.0, plain(0.2));
        self.does[LEAD].next = State::Reasoning;
    }

    fn over(&mut self, result: Result) {
        self.stage = Stage::Over;
        self.does.iter_mut().for_each(|d| d.next = State::Done);
        let (seconds, steps) = (self.took.round().max(1.0), self.rows.len());
        let words = format!("Done in {seconds} s, {steps} steps");
        match result {
            Result::Made(name) => {
                let made = self.made.get_or_insert_with(Made::new);
                made.foot = words;
                made.finish(name);
                self.heads
                    .iter_mut()
                    .for_each(|h| h.seen.go(0.0, plain(0.2)));
            }
            Result::Answer(answer, list) => {
                (self.answer, self.list) = (answer, list);
                self.says(&words, None, 1.0);
            }
        }
    }

    pub fn stop(&mut self) {
        if !self.going() {
            return;
        }
        self.stage = Stage::Stopped;
        self.does.iter_mut().for_each(|d| d.next = State::Idle);
        self.waits.go(0.0, plain(0.2));
        for row in &mut self.rows {
            if matches!(row.is, Is::Going | Is::Asking) {
                row.is = Is::Stopped;
                row.item.set("", 6.0);
            }
        }
        let steps = self.rows.len();
        let word = if steps == 1 { "step" } else { "steps" };
        self.says(&format!("Stopped after {steps} {word}"), None, 1.0);
    }

    pub fn turn_pile(&mut self) {
        self.all = !self.all;
    }

    pub fn turn_row(&mut self, i: usize) {
        if let Some(row) = self.rows.get_mut(i) {
            row.opened = !row.opened;
        }
    }

    /// Where the steps begin.
    fn top(&self) -> f32 {
        match &self.made {
            Some(made) if made.finished() => 4.0 + 236.0 + 10.0,
            _ => mix(58.0, 96.0, self.two.to),
        }
    }

    pub fn high(&self) -> f32 {
        self.high.v
    }

    /// Sets all goals by what was told.
    pub fn arrange(&mut self, width: f32, window: &Window) {
        let over = self.stage == Stage::Over;
        let answered = !self.answer.is_empty();
        let mut y = self.top();
        if answered {
            let wide = width.min(640.0);
            y = 62.0 + tall(&self.answer, BODY, wide, 0, window).0 + 30.0 * self.list.len() as f32;
            y += if self.list.is_empty() { 10.0 } else { 20.0 };
        }
        let first = y;
        // What goes on and the last two that are done are seen, and the rest lies in the pile.
        let mut left = if over { 0 } else { 2 };
        let mut hidden = 0;
        let count = self.rows.len();
        let seen: Vec<bool> = (self.rows.iter().rev())
            .map(|row| {
                let goes = matches!(row.is, Is::Going | Is::Asking | Is::Stopped);
                let here = goes || left > 0;
                left -= (!goes && left > 0) as usize;
                hidden += !here as usize;
                here || self.all
            })
            .collect();
        let gather = if over { plain(0.4) } else { plain(0.34) };
        for (n, here) in seen.into_iter().enumerate() {
            let row = &mut self.rows[count - 1 - n];
            row.detail.go(row.opened as u8 as f32, plain(0.3));
            let high = match row.is {
                Is::Asking => ROW + 46.0,
                _ => ROW,
            } + if row.opened { 24.0 } else { 0.0 };
            row.high.go(high, plain(0.3));
            row.seen.go(here as u8 as f32, plain(0.24));
            match here {
                true => row.y.go(y, lively(0.36)),
                false => row.y.go(if over { first - 16.0 } else { first }, gather),
            }
            if here {
                y += high;
            }
        }
        // The gathered ones go to where the pile is.
        if !over && !self.all {
            for row in self.rows.iter_mut().filter(|row| row.seen.to < 0.5) {
                row.y.go(y, gather);
            }
        }
        self.piled.set(if self.all { 0 } else { hidden as u32 });
        let pile = match &self.made {
            Some(made) => !made.finished(),
            None => true,
        } && hidden > 0;
        self.pile_seen.go(pile as u8 as f32, plain(0.24));
        self.pile.go(y, lively(0.36));
        if pile {
            y += ROW;
        }
        let least = match &self.made {
            Some(made) if made.finished() => 250.0,
            Some(_) => 210.0,
            None => 56.0,
        };
        self.high.go(y.max(least) + 4.0, plain(0.36));
    }

    /// Whether a spring moves, and whether something goes on all the time.
    pub fn tick(&mut self, time: f32, pace: Pace) -> bool {
        if self.going() {
            self.took += time;
        }
        let single = [
            &mut self.two,
            &mut self.high,
            &mut self.pile,
            &mut self.pile_seen,
            &mut self.waits,
            &mut self.listed,
        ];
        let mut moves = all(single, time, pace) | self.piled.tick(time, pace);
        for row in &mut self.rows {
            let springs = [
                &mut row.born,
                &mut row.y,
                &mut row.high,
                &mut row.seen,
                &mut row.full,
                &mut row.check,
                &mut row.bad,
                &mut row.detail,
            ];
            moves |= all(springs, time, pace);
            moves |= row.name.tick(time, pace) | row.item.tick(time, pace);
            if let Some((roll, _)) = &mut row.count {
                moves |= roll.tick(time, pace);
            }
        }
        for head in &mut self.heads {
            moves |= all([&mut head.seen, &mut head.y], time, pace);
            if let Some(roll) = &mut head.count {
                moves |= roll.tick(time, pace);
            }
        }
        self.heads.retain(|h| h.seen.to > 0.5 || h.seen.v > 0.004);
        for flight in &mut self.flights {
            flight.at += if pace.less { 1.0 } else { time / 0.6 };
            moves = true;
        }
        let (here, still): (Vec<_>, Vec<_>) =
            (std::mem::take(&mut self.flights).into_iter()).partition(|f| f.at >= 1.0);
        self.flights = still;
        if let Some(made) = &mut self.made {
            here.iter().for_each(|f| made.show(f.part));
            moves |= made.tick(time, pace);
        }
        self.does.iter_mut().for_each(|d| d.tick(time));
        self.ball.state = self.does[HELPER].now;
        self.ball.pass(time, pace.less);
        let long = self.answer.chars().count() as f32;
        if self.said < long {
            self.said = if pace.less {
                long
            } else {
                (self.said + time * 110.0).min(long)
            };
            moves = true;
        } else if long > 0.0 {
            self.listed.go(1.0, plain(0.9));
        }
        moves || self.ball.waits(0.0).is_some_and(|w| w < 0.02) && self.two.v > 0.0 && !pace.less
    }

    /// The middle of a row's ring, from the work's corner.
    fn node(&self, i: usize, far: f32) -> [f32; 2] {
        let row = &self.rows[i];
        // One that goes into the pile goes to the pile's place.
        let home = [
            mix(LANES[LEAD], LANES[row.step.lane], row.seen.v),
            row.y.v + 18.0,
        ];
        let from = self.source(row.step.lane);
        let s = row.born.v;
        // It swings out a little on its way.
        let out = 10.0 * far * (part(s) * PI).sin();
        [mix(from[0], home[0], s) + out, mix(from[1], home[1], s)]
    }

    /// Where an agent's ball is.
    fn source(&self, lane: usize) -> [f32; 2] {
        match lane {
            LEAD => [LANES[LEAD], -4.0],
            _ => [LANES[HELPER], 69.0],
        }
    }

    /// Everything but what's made, its corner at `at`. That one is only told where it is.
    pub fn draw(&mut self, out: &mut Out, [x, y]: [f32; 2], width: f32, life: f64, pace: Pace) {
        let ink = out.ink;
        let far = pace.feel.far();
        let pad = mix(PAD[0], PAD[1], self.two.v);
        for head in &self.heads {
            let color = ink.text.opacity(part(head.seen.v));
            let (mut left, top) = (x, y + head.y.v);
            if let Some(roll) = &head.count {
                left += out.roll(left, top, roll, HEAD, color) + 6.0;
            }
            out.text(left, top, &head.words, HEAD, color);
        }
        let gone = match &self.made {
            Some(made) => 1.0 - made.card_part(),
            None => 1.0,
        };
        out.text(x, y + 29.0, &self.who, SMALL, ink.dim.opacity(gone));
        let two = self.two.v * gone;
        if two > 0.01 {
            let [hx, hy] = self.source(HELPER);
            let from = self.source(LEAD);
            let t = self.two.v;
            let middle = [x + mix(from[0], hx, t), y + mix(from[1], hy, t)];
            out.ball(&self.ball, middle, 28.0 * t.max(0.0), life, part(two));
            out.text(
                x + pad,
                y + 59.0,
                &self.other,
                SMALL,
                ink.dim.opacity(part(two)),
            );
            out.mark("helper", 0, middle);
        }
        let slim = self.made.is_some() && !self.made.as_ref().is_some_and(Made::finished);
        let shown = if width > 620.0 { 190.0 } else { 150.0 };
        if let Some(made) = &mut self.made {
            made.picture = r(x + width - shown, y + 6.0, shown, 200.0);
            made.place = r(x, y + 4.0, width.min(400.0), 236.0);
        }
        let right = x + width - if slim { shown + 22.0 } else { 0.0 };
        let right = right.min(x + 640.0);
        self.draw_lines(out, [x, y], far, gone);
        for i in 0..self.rows.len() {
            self.draw_row(out, i, [x, y], (pad, right), life, far);
        }
        let seen = part(self.pile_seen.v);
        if seen > 0.01 {
            self.draw_pile(out, [x, y + self.pile.v], pad, right, seen);
        }
        self.draw_answer(out, [x, y], width);
        for f in &self.flights {
            let Some(made) = &self.made else {
                continue;
            };
            let (t, to) = (crate::dots::smooth(f.at), made.goal(f.part));
            let from = [x + pad + f.from[0], y + f.from[1]];
            let up = 34.0 * far * (t * PI).sin();
            let at = [mix(from[0], to[0], t), mix(from[1], to[1], t) - up];
            let seen = part(f.at * 6.0) * part((1.0 - f.at) * 5.0);
            let chip = r(at[0] - 38.0, at[1] - 14.0, 76.0, 28.0);
            out.box_(chip, 99.0, ink.act.opacity(seen));
            out.text_in(chip, f.name, LABEL_BOLD, ink.on.opacity(seen));
            out.mark("flight", f.part as usize, at);
        }
    }

    fn draw_lines(&self, out: &mut Out, [x, y]: [f32; 2], far: f32, gone: f32) {
        let ink = out.ink;
        let mut lines = vec![];
        let mut join = |a: [f32; 2], b: [f32; 2], bulge: f32, seen: f32, dashed: bool| {
            if seen < 0.02 || (b[1] - a[1]).abs() < 2.0 {
                return;
            }
            let half = (b[1] - a[1]) / 2.0;
            let to = (0..=16)
                .map(|n| {
                    let (t, u) = (n as f32 / 16.0, 1.0 - n as f32 / 16.0);
                    let [p, q, r, s] = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    [
                        x + p * a[0] + q * (a[0] + bulge) + r * (b[0] + bulge) + s * b[0],
                        y + p * a[1] + q * (a[1] + half) + r * (b[1] - half) + s * b[1],
                    ]
                })
                .collect();
            lines.push(Draw::Line {
                to,
                wide: 1.6,
                color: ink.text.opacity(0.34 * seen),
                dashed,
            });
        };
        let mut above = [false; 2];
        for (i, row) in self.rows.iter().enumerate().rev() {
            let [nx, ny] = self.node(i, far);
            let seen = part(row.seen.v) * part(row.born.v * 1.4);
            let lane = row.step.lane;
            let alone = self.stage != Stage::Over;
            if !above[lane] && alone && row.is != Is::Stopped {
                // From the ball down to what it does now.
                let [bx, by] = self.source(lane);
                let low = if lane == LEAD { 26.0 } else { 17.0 };
                if ny - 12.0 > by + low {
                    let dashed = row.is == Is::Asking;
                    join([bx, by + low], [nx, ny - 12.0], 0.0, seen * gone, dashed);
                }
                above[lane] = true;
            }
            for before in &row.after {
                let [px, py] = self.node(*before, far);
                let bulge = if row.step.round { -24.0 } else { 0.0 };
                // One in the pile is where the pile is, and the line ends there.
                join([nx, ny + 12.0], [px, py - 12.0], bulge, seen, false);
            }
        }
        out.draw(lines);
    }

    fn draw_row(
        &self,
        out: &mut Out,
        i: usize,
        [x, y]: [f32; 2],
        (pad, right): (f32, f32),
        life: f64,
        far: f32,
    ) {
        let row = &self.rows[i];
        let ink = out.ink;
        let (seen, born) = (part(row.seen.v), row.born.v);
        if seen < 0.01 {
            return;
        }
        let [nx, ny] = self.node(i, far);
        let node = [x + nx, y + ny];
        out.mark("node", i, node);
        let from = self.source(row.step.lane);
        if born < 0.97 && row.born.to > 0.5 {
            // Dots leave the ball and become the ring.
            let dots = (0..12).map(|n| {
                let a = n as f32 * 2.4;
                let q = part(born * 1.5 - 0.035 * n as f32);
                let wide = 11.0 * (q * PI).sin() * far + 9.0 * q;
                [
                    x + mix(from[0], nx, q) + wide * a.cos(),
                    y + mix(from[1], ny, q) + wide * a.sin(),
                    1.5,
                    part(q * 6.0) * part((0.97 - born) * 5.0) * seen,
                ]
            });
            out.draw(vec![Draw::Dots(dots.collect(), ink.text)]);
        }
        let here = seen * part((born - 0.55) / 0.3);
        self.draw_ring(out, row, node, here, life);
        let words = seen * part((born - 0.5) / 0.4);
        let (left, top) = (x + pad, y + ny - 11.0);
        let quiet = matches!(row.is, Is::Done | Is::Stopped);
        let color = blend(
            ink.text,
            ink.dim,
            if quiet { part(row.check.v) } else { 0.0 },
        );
        let color = if row.is == Is::Stopped {
            ink.dim
        } else {
            color
        };
        out.swap(left, top, &row.name, BODY, color.opacity(words));
        let mut end = right;
        if let Some((roll, of)) = &row.count {
            let dim = ink.dim.opacity(words);
            end -= of.len() as f32 * 7.4;
            out.text(end + 2.0, top + 1.0, of, LABEL, dim);
            end -= roll.wide() * 9.0 + 3.0;
            out.roll(end, top + 1.0, roll, LABEL, dim);
        }
        let item = end - 12.0;
        out.swap_to(
            item,
            top + 1.0,
            &row.item,
            SMALL,
            ink.dim.opacity(words * 0.9),
        );
        let line = r(left - 8.0, y + row.y.v + 2.0, right - left + 8.0, ROW - 4.0);
        if seen > 0.9 && born > 0.9 {
            out.button(Act::Row(i), line, 10.0, ink.act.opacity(0.0));
        }
        let detail = part(row.detail.v);
        let low = y + ny + 12.0;
        out.text(
            left,
            low,
            &row.step.detail,
            SMALL,
            ink.dim.opacity(words * detail),
        );
        if row.step.doing == State::YourYes && row.step.lane == HELPER {
            // Where there's little room, the picture stands beside it.
            let slim = right - left < 300.0;
            let no = if slim { "No" } else { "No, keep it at home" };
            let yes = words * part(self.waits.v);
            let y = y + row.y.v + ROW + 4.0 + 24.0 * row.detail.v;
            let (a, b) = (
                r(left, y, 128.0, 34.0),
                r(left + 138.0, y, if slim { 58.0 } else { 158.0 }, 34.0),
            );
            if yes > 0.01 {
                let asks = self.stage == Stage::Yours;
                for (act, at, name, fill, color) in [
                    (Act::Yes, a, "Yes, this once", ink.act, ink.on),
                    (Act::No, b, no, ink.raise2, ink.text),
                ] {
                    match asks {
                        true => out.button(act, at, 99.0, fill.opacity(yes)),
                        false => out.box_(at, 99.0, fill.opacity(yes)),
                    }
                    out.text_in(at, name, LABEL_BOLD, color.opacity(yes));
                }
            }
        }
    }

    fn draw_ring(&self, out: &mut Out, row: &Row, [x, y]: [f32; 2], seen: f32, life: f64) {
        if seen < 0.01 {
            return;
        }
        let ink = out.ink;
        let arc = |from: f32, long: f32, color| Draw::Line {
            to: (0..=28)
                .map(|n| {
                    let a = from + long * n as f32 / 28.0;
                    [x + 9.1 * a.cos(), y + 9.1 * a.sin()]
                })
                .collect(),
            wide: 2.0,
            color,
            dashed: false,
        };
        let full = part(row.full.v);
        let mut lines = vec![arc(0.0, TAU, ink.text.opacity(0.22 * seen))];
        if row.is == Is::Going && full < 0.01 {
            // It isn't known how long it takes: a piece of the ring goes round.
            let at = (life * 0.8).fract() as f32 * TAU;
            lines.push(arc(at, 1.5, ink.text.opacity(seen)));
        } else if full > 0.01 {
            lines.push(arc(-FRAC_PI_2, TAU * full, ink.text.opacity(seen)));
        }
        out.draw(lines);
        let (check, bad) = (row.check.v.max(0.0), row.bad.v.max(0.0));
        let disc = |t: f32| r(x - 11.0 * t, y - 11.0 * t, 22.0 * t, 22.0 * t);
        if check > 0.01 {
            out.box_(disc(check), 99.0, ink.text.opacity(seen));
            let mark = disc(check).less(4.5 * check);
            out.icon_of(
                "check",
                mark,
                3.0,
                ink.on.opacity(seen * part(check * 2.0 - 1.0)),
            );
        }
        if bad > 0.01 {
            out.box_(disc(bad), 99.0, ink.warn.opacity(seen));
            let mark = disc(bad).less(4.0 * bad);
            out.icon_of(
                "bang",
                mark,
                3.0,
                ink.on.opacity(seen * part(bad * 2.0 - 1.0)),
            );
        }
        if row.is == Is::Stopped {
            out.box_(r(x - 3.5, y - 3.5, 7.0, 7.0), 2.0, ink.dim.opacity(seen));
        }
        if row.is == Is::Asking {
            let inner = r(x - 7.0, y - 7.0, 14.0, 14.0);
            out.icon_of(row.step.icon, inner, 2.0, ink.text.opacity(seen));
        }
    }

    fn draw_pile(&self, out: &mut Out, [x, y]: [f32; 2], pad: f32, right: f32, seen: f32) {
        let ink = out.ink;
        let [cx, cy] = [x + LANES[LEAD], y + 18.0];
        // Two edges behind a check: there's more below.
        for (down, strong) in [(7.0, 0.16), (3.5, 0.3)] {
            let disc = r(cx - 9.0, cy - 9.0 + down, 18.0, 18.0);
            out.edge(disc, 99.0, 1.6, ink.text.opacity(strong * seen));
        }
        let disc = r(cx - 11.0, cy - 11.0, 22.0, 22.0);
        out.box_(disc, 99.0, blend(ink.sheet, ink.text, 0.24).opacity(seen));
        out.icon_of("check", disc.less(4.5), 3.0, ink.text.opacity(seen));
        let line = r(x + pad - 8.0, y + 2.0, right - x - pad + 8.0, ROW - 4.0);
        out.button(Act::Pile, line, 10.0, ink.act.opacity(0.0));
        let (left, color) = (x + pad, ink.dim.opacity(seen));
        let end = match self.all {
            true => {
                out.text(left, y + 7.0, "Only the last ones", BODY, color);
                left + 130.0
            }
            false => {
                let n = out.roll(left, y + 7.0, &self.piled, BODY, color);
                let words = if self.piled.n == 1 {
                    "step done"
                } else {
                    "steps done"
                };
                out.text(left + n + 5.0, y + 7.0, words, BODY, color);
                left + n + 82.0
            }
        };
        out.icon_of("down", r(end, y + 11.0, 14.0, 14.0), 2.0, color);
        out.mark("pile", 0, [x, y]);
    }

    fn draw_answer(&self, out: &mut Out, [x, y]: [f32; 2], width: f32) {
        if self.answer.is_empty() {
            return;
        }
        let ink = out.ink;
        let width = width.min(640.0);
        let said: String = self.answer.chars().take(self.said as usize).collect();
        out.lines(x, y + 58.0, width, &said, BODY, ink.text);
        for (i, line) in self.list.iter().enumerate() {
            let here = part(self.listed.v * 2.2 - 0.3 * i as f32);
            let top = y + 90.0 + 30.0 * i as f32 + 8.0 * (1.0 - here);
            let n = r(x, top, 22.0, 22.0);
            out.box_(n, 99.0, ink.raise2.opacity(here));
            out.text_in(n, &(i + 1).to_string(), SMALL, ink.text.opacity(here));
            out.text(x + 34.0, top, line, BODY, ink.text.opacity(here));
        }
    }
}
