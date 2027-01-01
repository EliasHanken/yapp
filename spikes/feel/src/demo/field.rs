//! The message field that becomes the AI field: one shape with two sizes. It knows what's
//! written and chosen, and says so; sending is somebody else's.

use gpui::{Hsla, Window};

use super::act::{Act, Choice, Pick};
use super::light::Light;
use super::look::{FIELD, LABEL_BOLD, Out, R, SMALL, Type, blend, mix, part, r, tall, wide};
use super::menu::{Item, Menu};
use super::motion::{Pace, Sp, Swap, all, lively, plain};
use super::world::{AGENTS, COMPUTERS, MODELS, MODES, Mode, Place, Who, place};
use crate::dots::Ball;

const LOW: f32 = 52.0;
const HIGH: f32 = 168.0;
const ROUND: f32 = 26.0;
/// Chat and AI in the switch.
const SWITCH: [f32; 2] = [56.0, 42.0];
const MODE: [f32; 3] = [46.0, 50.0, 54.0];

/// A white pill that reaches ahead to where it goes, its other end after it.
struct Pill(Sp, Sp);

impl Pill {
    fn new(at: usize, widths: &[f32]) -> Pill {
        let left: f32 = widths[..at].iter().sum();
        Pill(Sp::px(left), Sp::px(left + widths[at]))
    }

    fn go(&mut self, at: usize, widths: &[f32]) {
        let left: f32 = widths[..at].iter().sum();
        let (ahead, behind) = (lively(0.22), lively(0.36));
        let right = left > self.0.to;
        self.0.go(left, if right { behind } else { ahead });
        self.1
            .go(left + widths[at], if right { ahead } else { behind });
    }

    /// The pill and its words in `at`, each word's colour by how far the pill covers it.
    fn draw(&self, out: &mut Out, at: R, seen: f32, words: &[(&str, f32, Act)], press: bool) {
        let ink = out.ink;
        let all: f32 = words.iter().map(|w| w.1).sum();
        out.box_(at.less(-3.0), 99.0, ink.raise2.opacity(seen));
        let (a, b) = (self.0.v.clamp(-2.0, all), self.1.v.clamp(0.0, all + 2.0));
        let pill = r(at.x + a, at.y, (b - a).max(at.h), at.h);
        out.box_(pill, 99.0, ink.act.opacity(seen));
        let mut x = 0.0;
        for (word, wide, act) in words {
            let covered = part((b.min(x + wide) - a.max(x)) / wide);
            let color = blend(ink.soft, ink.on, covered).opacity(seen);
            let place = r(at.x + x, at.y, *wide, at.h);
            if press {
                out.button(*act, place, 99.0, ink.act.opacity(0.0));
            }
            out.text_in(place, word, LABEL_BOLD, color);
            x += wide;
        }
    }
}

pub struct Field {
    pub ai: bool,
    pub words: String,
    /// Where the next letter goes, in bytes.
    caret: usize,
    /// All of it is chosen; the next letter takes its place.
    all: bool,
    pub mode: Mode,
    pub agent: Who,
    pub model: usize,
    pub on: Option<usize>,
    pub mine: bool,
    pub menus: Vec<Menu>,
    pub light: Light,
    shape: Sp,
    lines: Sp,
    hint: Swap,
    says: [Swap; 4],
    wides: [Sp; 4],
    come: [Sp; 7],
    switch: Pill,
    modes: Pill,
    /// The arrow becomes a square while there's something to stop.
    stop: Sp,
    can: Sp,
    /// Room for the model too; where there's little, it goes first.
    roomy: Sp,
    /// What stands there when nothing's written.
    empty: Sp,
    /// Where the words begin, and where the agent's ball sits.
    pub text_at: [f32; 2],
    pub seat: [f32; 2],
    buttons: [R; 4],
}

impl Field {
    pub fn new() -> Field {
        Field {
            ai: false,
            words: String::new(),
            caret: 0,
            all: false,
            mode: Mode::Build,
            agent: Who::Atlas,
            model: 0,
            on: None,
            mine: false,
            menus: vec![],
            light: Light::new(),
            shape: Sp::part(0.0),
            lines: Sp::px(1.0),
            hint: Swap::default(),
            says: std::array::from_fn(|_| Swap::default()),
            wides: std::array::from_fn(|_| Sp::px(60.0)),
            come: std::array::from_fn(|_| Sp::part(0.0)),
            switch: Pill::new(0, &SWITCH),
            modes: Pill::new(Mode::Build as usize, &MODE),
            stop: Sp::part(0.0),
            can: Sp::fade(0.0),
            roomy: Sp::part(1.0),
            empty: Sp::fade(1.0),
            text_at: [0.0; 2],
            seat: [0.0; 2],
            buttons: [R::default(); 4],
        }
    }

    pub fn high(&self) -> f32 {
        mix(LOW, HIGH, self.shape.v.max(-0.05)) + 24.0 * (self.lines.v - 1.0)
    }

    pub fn place(&self) -> Place {
        place(&self.words, self.on)
    }

    /// Chat or AI, at any moment.
    pub fn turn(&mut self, ai: bool) {
        if self.ai == ai {
            return;
        }
        self.ai = ai;
        let samples = MODES.map(Mode::sample);
        if ai && self.words.is_empty() {
            self.write(self.mode.sample());
        } else if !ai {
            if samples.contains(&self.words.as_str()) {
                self.write("");
            }
            self.close();
        }
        self.shape
            .go(ai as u8 as f32, if ai { lively(0.38) } else { plain(0.38) });
        self.switch.go(ai as usize, &SWITCH);
        for (i, come) in self.come.iter_mut().enumerate() {
            match ai {
                true => come.go(1.0, lively(0.4).after(0.04 + 0.035 * i as f32)),
                false => come.go(0.0, plain(0.16)),
            }
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if self.words.is_empty() || MODES.map(Mode::sample).contains(&self.words.as_str()) {
            self.write(mode.sample());
        }
        self.mode = mode;
        self.modes.go(mode as usize, &MODE);
    }

    pub fn write(&mut self, words: &str) {
        self.words = words.to_owned();
        (self.caret, self.all) = (words.len(), false);
    }

    fn items(&self, pick: Pick) -> Vec<Item> {
        match pick {
            Pick::Agent => (AGENTS.iter().filter(|a| **a != Who::Reviewer))
                .map(|a| Item {
                    choice: Choice::Agent(*a),
                    name: a.name(),
                    about: a.about(),
                    icon: if (*a as usize) < 3 { "auto" } else { "screen" },
                    chosen: *a == self.agent,
                    side: "",
                })
                .collect(),
            Pick::Model => (MODELS.iter().enumerate())
                .map(|(i, (name, about))| Item {
                    choice: Choice::Model(i),
                    name,
                    about,
                    icon: ["play", "stack", "key"][i],
                    chosen: i == self.model,
                    side: "",
                })
                .collect(),
            Pick::Where => {
                let picks = Item {
                    choice: Choice::Where(None),
                    name: "It picks",
                    about: "The computer that fits, and it says why",
                    icon: "auto",
                    chosen: self.on.is_none(),
                    side: "",
                };
                let each = COMPUTERS.iter().enumerate().map(|(i, c)| Item {
                    choice: Choice::Where(Some(i)),
                    name: c.name,
                    about: c.about,
                    icon: c.icon,
                    chosen: self.on == Some(i),
                    side: if c.awake { "Awake" } else { "Asleep" },
                });
                [picks].into_iter().chain(each).collect()
            }
            Pick::Sees => vec![
                Item {
                    choice: Choice::Sees(false),
                    name: "All in #general",
                    about: "Everybody here can follow it",
                    icon: "people",
                    chosen: !self.mine,
                    side: "",
                },
                Item {
                    choice: Choice::Sees(true),
                    name: "Only you",
                    about: "Nobody else sees it, until you show it",
                    icon: "lock",
                    chosen: self.mine,
                    side: "",
                },
            ],
        }
    }

    pub fn menu(&self) -> Option<&Menu> {
        self.menus.iter().find(|m| m.open)
    }

    /// Opens a menu, or closes it if it's open. Gives whether it's open now.
    pub fn press(&mut self, pick: Pick) -> bool {
        let was = self.menu().is_some_and(|m| m.pick == pick);
        self.close();
        if was {
            return false;
        }
        match self.menus.iter_mut().find(|m| m.pick == pick) {
            Some(menu) => menu.turn(true),
            None => {
                let items = self.items(pick);
                self.menus.push(Menu::new(pick, items));
            }
        }
        true
    }

    pub fn close(&mut self) {
        self.menus.iter_mut().for_each(|m| m.turn(false));
    }

    pub fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Agent(who) => self.agent = who,
            Choice::Model(i) => self.model = i,
            Choice::Where(on) => self.on = on,
            Choice::Sees(mine) => self.mine = mine,
        }
        for menu in &mut self.menus {
            for item in &mut menu.items {
                item.chosen = match item.choice {
                    Choice::Agent(who) => who == self.agent,
                    Choice::Model(i) => i == self.model,
                    Choice::Where(on) => on == self.on,
                    Choice::Sees(mine) => mine == self.mine,
                };
            }
        }
        self.close();
    }

    /// One key, or what was typed with it. Gives whether it was for the words.
    pub fn key(&mut self, key: &str, typed: Option<&str>, whole: bool, by_word: bool) -> bool {
        let before = |at: usize| {
            self.words[..at]
                .char_indices()
                .next_back()
                .map_or(0, |c| c.0)
        };
        let after = |at: usize| {
            let next = self.words[at..].chars().next();
            at + next.map_or(0, char::len_utf8)
        };
        let word = |at: usize| {
            let kept = self.words[..at].trim_end();
            kept.rfind(' ').map_or(0, |i| i + 1)
        };
        match key {
            "a" if whole => self.all = !self.words.is_empty(),
            _ if whole && !["left", "right", "backspace"].contains(&key) => return false,
            "backspace" | "delete" => {
                if self.all {
                    self.write("");
                    return true;
                }
                let (from, to) = match key {
                    "delete" => (self.caret, after(self.caret)),
                    _ if whole => (0, self.caret),
                    _ if by_word => (word(self.caret), self.caret),
                    _ => (before(self.caret), self.caret),
                };
                self.words.replace_range(from..to, "");
                self.caret = from;
            }
            "left" => {
                self.caret = match () {
                    _ if self.all || whole => 0,
                    _ if by_word => word(self.caret),
                    _ => before(self.caret),
                };
                self.all = false;
            }
            "right" => {
                self.caret = match self.all || whole {
                    true => self.words.len(),
                    false => after(self.caret),
                };
                self.all = false;
            }
            "home" => (self.caret, self.all) = (0, false),
            "end" => (self.caret, self.all) = (self.words.len(), false),
            _ => {
                let Some(typed) = typed.filter(|t| !t.chars().any(char::is_control)) else {
                    return false;
                };
                if self.all {
                    self.write("");
                }
                if self.words.len() < 600 {
                    self.words.insert_str(self.caret, typed);
                    self.caret += typed.len();
                }
            }
        }
        true
    }

    fn text_wide(&self, width: f32) -> f32 {
        match self.ai {
            true => width - 36.0,
            false => width - 54.0 - 170.0,
        }
    }

    /// Sets all goals by what is written and chosen. `works` is whether a job is going on.
    pub fn arrange(&mut self, width: f32, works: bool, yours: bool, window: &Window) {
        let (high, _) = tall(&self.words, FIELD, self.text_wide(width), 0, window);
        self.lines
            .go((high / FIELD.1).round().clamp(1.0, 5.0), plain(0.24));
        self.roomy.go((width > 560.0) as u8 as f32, plain(0.3));
        match self.words.is_empty() {
            true => self.empty.go(1.0, plain(0.24).after(0.12)),
            false => self.empty.set(0.0),
        }
        let place = self.place();
        let on = match (self.on, &place.on[..]) {
            (Some(c), _) => COMPUTERS[c].name,
            (None, [c]) => COMPUTERS[*c].name,
            (None, []) => "It picks",
            _ => "2 computers",
        };
        let sees = if self.mine { "Only you" } else { "#general" };
        let words = [self.agent.name(), MODELS[self.model].0, on, sees];
        for (i, word) in words.into_iter().enumerate() {
            self.says[i].set(word, 9.0);
            self.wides[i].go(wide(word, LABEL_BOLD, window), lively(0.26));
        }
        let hint = match (self.ai, works) {
            (false, _) => "AI, or ⌘J, hands something to an agent.".to_owned(),
            (true, true) if yours => "It waits for you. Stop works at any moment.".to_owned(),
            (true, true) => "It's working. Stop works at any moment.".to_owned(),
            (true, false) => {
                let more = format!("{} {}", place.why, self.mode.promise());
                let link = wide(place.instead.1, SMALL, window) + 20.0;
                match wide(&more, SMALL, window) + link < width - 20.0 {
                    true => more,
                    false => place.why,
                }
            }
        };
        self.hint.set(&hint, 8.0);
        self.stop.go(works as u8 as f32, lively(0.3));
        let can = works || !self.words.trim().is_empty();
        self.can.go(can as u8 as f32, plain(0.16));
        self.light.set(self.ai, works && !yours);
    }

    /// Whether a spring moves, and whether the light runs.
    pub fn tick(&mut self, time: f32, pace: Pace) -> (bool, bool) {
        let single = [
            &mut self.shape,
            &mut self.lines,
            &mut self.stop,
            &mut self.can,
            &mut self.roomy,
            &mut self.empty,
            &mut self.switch.0,
            &mut self.switch.1,
            &mut self.modes.0,
            &mut self.modes.1,
        ];
        let springs = single
            .into_iter()
            .chain(&mut self.wides)
            .chain(&mut self.come);
        let mut moves = all(springs, time, pace);
        for says in self.says.iter_mut().chain([&mut self.hint]) {
            moves |= says.tick(time, pace);
        }
        for menu in &mut self.menus {
            moves |= menu.tick(time, pace);
        }
        self.menus.retain(|m| !m.gone());
        let (lights, runs) = self.light.tick(time, pace);
        (moves | lights, runs)
    }

    /// The field with its foot at the foot of `at`; `writes` shows where the next letter goes.
    pub fn draw(
        &mut self,
        out: &mut Out,
        at: R,
        ball: &Ball,
        life: f64,
        (pace, writes): (Pace, bool),
        window: &Window,
    ) {
        let (ink, far) = (out.ink, pace.feel.far());
        let t = part(self.shape.v);
        let body = blend(gpui::rgb(0x19191b), gpui::rgb(0xf1f1f3), ink.light);
        self.seat = [at.x + 28.0, at.y + 28.0];
        let from = 14.0;
        out.edge(at.less(-1.0), ROUND + 1.0, 1.0, ink.line);
        out.paint(self.light.paint((at, ROUND), from, ink, pace.feel.glow()));
        out.box_(at, ROUND, body);
        out.mark("field", 0, [at.x, at.y]);
        let row = at.foot() - 44.0;
        self.text_at = [
            mix(at.x + 54.0, at.x + 18.0, t),
            mix(
                at.foot() - 38.0 - 24.0 * (self.lines.v - 1.0),
                at.y + 56.0,
                t,
            ),
        ];
        out.clip(at, |out| {
            self.choices(out, at, far, ball, life);
            self.write_out(out, at, writes, window);
            // The row at the foot stays where it is in both.
            out.button(
                Act::Write,
                r(at.x + 8.0, row, 36.0, 36.0),
                99.0,
                ink.act.opacity(0.0),
            );
            out.icon("plus", r(at.x + 16.0, row + 8.0, 20.0, 20.0), ink.soft);
            let right = at.end() - 8.0;
            let whole: f32 = SWITCH.iter().sum();
            let switch = r(right - 36.0 - 14.0 - whole, row + 4.0, whole, 28.0);
            let words = [("Chat", SWITCH[0], Act::Chat), ("AI", SWITCH[1], Act::Ai)];
            self.switch.draw(out, switch, 1.0, &words, true);
            self.send(out, r(right - 36.0, row, 36.0, 36.0));
        });
        self.below(out, at);
        let menus = std::mem::take(&mut self.menus);
        for menu in &menus {
            let button = self.buttons[menu.pick as usize];
            let foot = match menu.pick {
                Pick::Sees => button.y - 8.0,
                _ => at.y - 10.0,
            };
            menu.draw(out, button, foot, far);
        }
        self.menus = menus;
    }

    fn choices(&mut self, out: &mut Out, at: R, far: f32, ball: &Ball, life: f64) {
        let ink = out.ink;
        let icon = match &self.place().on[..] {
            [one] => COMPUTERS[*one].icon,
            [] => "auto",
            _ => "stack",
        };
        let mut x = at.x + 10.0;
        for (i, pick) in [Pick::Agent, Pick::Model, Pick::Where, Pick::Sees]
            .into_iter()
            .enumerate()
        {
            let come = self.come[if i == 3 { 5 } else { i }].v;
            let room = if i == 1 { part(self.roomy.v) } else { 1.0 };
            let seen = part(come) * room;
            let lead = [38.0, 12.0, 36.0, 36.0][i];
            let wide = lead + self.wides[i].v + 30.0;
            let shift = [-26.0 * far * (1.0 - come), 10.0 * far * (1.0 - come)];
            let place = match pick {
                Pick::Sees => r(
                    at.x + 50.0 + shift[0],
                    at.foot() - 43.0 + shift[1],
                    wide,
                    34.0,
                ),
                _ => r(x + shift[0], at.y + 10.0 + shift[1], wide, 36.0),
            };
            self.buttons[i] = place;
            if seen < 0.01 {
                x += (wide + 6.0) * room;
                continue;
            }
            let fill = ink.raise2.opacity(seen * if i == 3 { 0.0 } else { 0.75 });
            if self.ai {
                out.button(Act::Open(pick), place, 99.0, fill);
            } else {
                out.box_(place, 99.0, fill);
            }
            out.mark("choice", i, [place.x, place.y]);
            let (bright, dim) = (ink.text.opacity(seen), ink.soft.opacity(seen));
            let middle = place.y + place.h / 2.0;
            match pick {
                Pick::Agent => {
                    self.seat = [place.x + 20.0, middle];
                    out.ball(ball, self.seat, 24.0, life, seen);
                }
                Pick::Where => out.icon(icon, r(place.x + 11.0, middle - 9.0, 18.0, 18.0), dim),
                Pick::Sees => {
                    let icon = if self.mine { "lock" } else { "hash" };
                    out.icon(icon, r(place.x + 11.0, middle - 9.0, 18.0, 18.0), dim);
                }
                Pick::Model => {}
            }
            let words = r(place.x + lead, place.y, wide - lead - 24.0, place.h);
            out.clip(words, |out| {
                out.swap(words.x, middle - 10.0, &self.says[i], LABEL_BOLD, bright)
            });
            let arrow = r(place.end() - 24.0, middle - 7.0, 14.0, 14.0);
            out.icon_of("down", arrow, 2.0, dim);
            x += (wide + 6.0) * room;
        }
        let come = self.come[4].v;
        let whole: f32 = MODE.iter().sum();
        let modes = r(
            at.end() - 13.0 - whole,
            at.y + 14.0 + 10.0 * far * (1.0 - come),
            whole,
            28.0,
        );
        if come > 0.01 {
            let words = [0, 1, 2].map(|i| (MODES[i].name(), MODE[i], Act::Mode(MODES[i])));
            self.modes.draw(out, modes, part(come), &words, self.ai);
        }
    }

    fn write_out(&self, out: &mut Out, at: R, writes: bool, window: &Window) {
        let ink = out.ink;
        let ([x, y], width) = (self.text_at, self.text_wide(at.w));
        let area = match self.ai {
            true => r(at.x + 8.0, at.y + 50.0, at.w - 16.0, at.h - 98.0),
            false => r(x - 6.0, at.y + 4.0, width, at.h - 8.0),
        };
        out.spot(Act::Write, area);
        if self.words.is_empty() {
            let t = part(self.shape.v);
            let ask = format!("Ask {} anything", self.agent.name());
            let low = 6.0 * (1.0 - t);
            out.text(
                x,
                y,
                "Message #general",
                FIELD,
                ink.dim.opacity((1.0 - t) * part(self.empty.v)),
            );
            out.text(
                x,
                y + low,
                &ask,
                FIELD,
                ink.dim.opacity(t * part(self.empty.v)),
            );
        } else {
            if self.all {
                let (high, _) = tall(&self.words, FIELD, width, 0, window);
                let long = wide(&self.words, FIELD, window).min(width);
                out.box_(r(x - 3.0, y, long + 6.0, high), 6.0, ink.new.opacity(0.35));
            }
            out.lines(x, y, width, &self.words, FIELD, ink.text);
        }
        if writes && !self.all {
            let (_, [cx, cy]) = tall(&self.words, FIELD, width, self.caret, window);
            out.box_(r(x + cx, y + cy + 3.0, 2.0, 18.0), 1.0, ink.new);
        }
    }

    /// The round button: an arrow, and a square while there's something to stop.
    fn send(&self, out: &mut Out, at: R) {
        let ink = out.ink;
        let (can, stop) = (part(self.can.v), part(self.stop.v));
        let back: Hsla = blend(ink.raise2, ink.act, can);
        let front = blend(ink.dim, ink.on, can);
        out.button(Act::Send, at, 99.0, back);
        let up = 8.0 * self.stop.v;
        let arrow = r(at.x + 8.0, at.y + 8.0 - up, 20.0, 20.0);
        out.icon_of("up", arrow, 2.2, front.opacity(1.0 - stop));
        let side = 12.0 * self.stop.v.max(0.0);
        let [x, y] = at.middle();
        let square = r(x - side / 2.0, y - side / 2.0, side, side);
        out.box_(square, 3.5, front.opacity(stop));
    }

    /// The line under it: where it works and why, and one click for somewhere else.
    fn below(&self, out: &mut Out, at: R) {
        let ink = out.ink;
        let y = at.foot() + 8.0;
        out.swap(at.x + 14.0, y, &self.hint, SMALL, ink.dim);
        if self.ai && self.stop.to < 0.5 {
            let words = self.place().instead.1;
            let seen = part(self.come[6].v) * (1.0 - part(self.stop.v));
            let wide = words.chars().count() as f32 * 6.6 + 20.0;
            let link = r(at.end() - 8.0 - wide, y - 2.0, wide, 24.0);
            out.button(Act::Elsewhere, link, 99.0, ink.act.opacity(0.0));
            let color = ink.text.opacity(seen);
            out.text_in(link, words, Type(13.0, 20.0, 600.0), color);
        }
    }
}
