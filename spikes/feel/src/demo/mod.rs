//! How an AI works in YAPP, played: the field, sending, the work, the yes, the result. One
//! view with one clock. Each piece is a file of its own that is given plain values and says
//! what was pressed; only this file knows them all.

mod act;
mod around;
mod card;
mod check;
mod field;
mod job;
mod light;
mod look;
mod menu;
mod motion;
mod steps;
mod world;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use crate::dots::{Ball, State};
use act::{Act, Pick};
use around::Plan;
use field::Field;
use job::Job;
use look::{BODY, Ink, LABEL_BOLD, Out, R, SMALL, mix, part, r, wide};
use motion::{Feel, Pace, Sp, Swap, all, lively, plain};
use steps::{Stage, Work};
use world::{AGENTS, By, COMPUTERS, SAID, Said, YOU};

pub use check::run as check;

pub const SIZE: [f32; 2] = [1440.0, 880.0];
const FEELS: [(Feel, &str); 3] = [
    (Feel::Calm, "Calm"),
    (Feel::Alive, "Alive"),
    (Feel::Extra, "Extra"),
];
/// How long the balls go on breathing after the last thing that happened, in seconds.
const AWAKE: f32 = 6.0;

/// How often the demo was drawn.
pub static DRAWN: AtomicUsize = AtomicUsize::new(0);

enum What {
    Said(&'static Said),
    Mine {
        words: String,
        /// From the field to its place.
        fly: Sp,
        name: Sp,
    },
    Work {
        work: Box<Work>,
        ball: Box<Ball>,
        /// The ball's way from the field to the message.
        come: Sp,
        name: Sp,
        mine: bool,
    },
}

/// One message in the channel.
struct Entry {
    what: What,
    grow: Sp,
    gone: bool,
}

/// What plays it by itself: the next thing it does, and how long until then.
struct Play {
    at: usize,
    wait: f32,
}

pub struct Demo {
    focus: FocusHandle,
    pace: Pace,
    light: bool,
    ink: Sp,
    field: Field,
    entries: Vec<Entry>,
    job: Option<Job>,
    on: Vec<usize>,
    balls: Vec<Ball>,
    /// The time the balls live in. It slows down and stops when nothing happens.
    life: f64,
    lives: Sp,
    quiet: f32,
    last: Option<Instant>,
    spots: Vec<(Act, R)>,
    marks: Vec<(&'static str, usize, [f32; 2])>,
    over: Option<Act>,
    over_seen: Sp,
    held: Option<Act>,
    give: Sp,
    /// Where the keyboard is, if it isn't in the words.
    key_at: Option<Act>,
    scroll: Sp,
    play: Option<Play>,
    says: Swap,
    note: f32,
    /// The last frame was told it may wait, so nothing moved.
    waited: bool,
    /// A frame is already asked for.
    asked: bool,
}

impl Demo {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Demo {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let entries = SAID.iter().map(|said| Entry {
            what: What::Said(said),
            grow: Sp::part(1.0),
            gone: false,
        });
        Demo {
            focus,
            pace: Pace {
                feel: Feel::Alive,
                less: cx.reduce_motion(),
            },
            light: false,
            ink: Sp::fade(0.0),
            field: Field::new(),
            entries: entries.collect(),
            job: None,
            on: vec![],
            balls: AGENTS
                .iter()
                .map(|_| Ball::new(26.0, State::Idle))
                .collect(),
            life: 0.0,
            lives: Sp::fade(1.0),
            quiet: 0.0,
            last: None,
            spots: vec![],
            marks: vec![],
            over: None,
            over_seen: Sp::fade(0.0),
            held: None,
            give: Sp::px(0.0),
            key_at: None,
            scroll: Sp::px(0.0),
            play: None,
            says: Swap::new("A made-up job on a timetable. Nothing runs."),
            note: 0.0,
            waited: false,
            asked: false,
        }
    }

    fn work(&mut self) -> Option<&mut Work> {
        (self.entries.iter_mut().rev()).find_map(|e| match &mut e.what {
            What::Work { work, .. } if !e.gone => Some(&mut **work),
            _ => None,
        })
    }

    fn send(&mut self) {
        if self.job.is_some() {
            self.job = None;
            if let Some(work) = self.work() {
                work.stop();
            }
            self.on.clear();
            return;
        }
        let words = self.field.words.trim().to_owned();
        if words.is_empty() {
            return;
        }
        // A page that is open goes back first.
        self.close_page();
        self.scroll.go(0.0, plain(0.3));
        let mut mine = Entry {
            what: What::Mine {
                words: words.clone(),
                fly: Sp::part(0.0),
                name: Sp::fade(0.0),
            },
            grow: Sp::part(0.0),
            gone: false,
        };
        mine.grow.go(1.0, plain(0.34));
        if let What::Mine { fly, name, .. } = &mut mine.what {
            fly.go(1.0, lively(0.42));
            name.go(1.0, plain(0.24).after(0.19));
        }
        self.entries.push(mine);
        self.field.write("");
        self.field.close();
        if !self.field.ai {
            return;
        }
        let place = world::place(&words, self.field.on);
        let names: Vec<_> = place.on.iter().map(|c| COMPUTERS[*c].the).collect();
        self.on = place.on;
        self.job = Some(Job::new(self.field.mode, &words, &self.on));
        let lead = self.field.agent;
        let mut entry = Entry {
            what: What::Work {
                work: Box::new(Work::new(lead, names.first().unwrap_or(&""))),
                ball: Box::new(Ball::new(40.0, self.balls[lead as usize].state)),
                come: Sp::part(0.0),
                name: Sp::fade(0.0),
                mine: self.field.mine,
            },
            grow: Sp::part(0.0),
            gone: false,
        };
        entry.grow.go(1.0, plain(0.4).after(0.2));
        if let What::Work { come, name, .. } = &mut entry.what {
            come.go(1.0, lively(0.5).after(0.2));
            name.go(1.0, plain(0.24).after(0.5));
        }
        self.entries.push(entry);
    }

    fn close_page(&mut self) {
        for entry in &mut self.entries {
            if let What::Work { work, .. } = &mut entry.what
                && let Some(made) = &mut work.made
                && made.opened
            {
                made.turn(false);
            }
        }
    }

    /// From the beginning, with the field open.
    fn again(&mut self) {
        self.job = None;
        self.on.clear();
        self.close_page();
        for entry in &mut self.entries {
            if !matches!(entry.what, What::Said(_)) {
                entry.gone = true;
                entry.grow.go(0.0, plain(0.3));
            }
        }
        self.field.write("");
        self.field.close();
        self.field.choose(act::Choice::Where(None));
        self.field.choose(act::Choice::Agent(world::Who::Atlas));
        self.field.set_mode(world::Mode::Build);
        self.scroll.go(0.0, plain(0.3));
        self.key_at = None;
    }

    /// Does what was pressed.
    pub fn act(&mut self, act: Act, cx: &mut Context<Self>) {
        self.quiet = 0.0;
        match act {
            Act::PlayAll => {
                if self.play.take().is_some() {
                    self.says
                        .set("A made-up job on a timetable. Nothing runs.", 8.0);
                } else {
                    self.again();
                    self.field.turn(false);
                    self.play = Some(Play { at: 0, wait: 0.9 });
                }
            }
            Act::Again => {
                self.again();
                self.field.turn(true);
                if self.field.words.is_empty() {
                    self.field.write(self.field.mode.sample());
                }
            }
            Act::Feel(i) => self.pace.feel = FEELS[i].0,
            Act::Light => {
                self.light = !self.light;
                self.ink.go(self.light as u8 as f32, plain(0.3));
            }
            Act::Less => self.pace.less = !self.pace.less,
            Act::Write => self.key_at = None,
            Act::Chat => self.field.turn(false),
            Act::Ai => self.field.turn(true),
            Act::Open(pick) => {
                let open = self.field.press(pick);
                if self.key_at.is_some() {
                    self.key_at = Some(if open { Act::Item(0) } else { act });
                }
            }
            Act::Mode(mode) => self.field.set_mode(mode),
            Act::Send => self.send(),
            Act::Elsewhere => {
                let (on, _) = self.field.place().instead;
                self.field.choose(act::Choice::Where(on));
            }
            Act::Item(i) => {
                let Some(menu) = self.field.menu() else {
                    return;
                };
                let (pick, choice) = (menu.pick, menu.items.get(i).map(|item| item.choice));
                if let Some(choice) = choice {
                    self.field.choose(choice);
                }
                if self.key_at.is_some() {
                    self.key_at = Some(Act::Open(pick));
                }
            }
            Act::Shut => self.field.close(),
            Act::Yes | Act::No => {
                if let Some(job) = &mut self.job {
                    job.answer(act == Act::Yes);
                }
                if let Some(work) = self.work() {
                    work.answer();
                }
                self.key_at = None;
            }
            Act::Row(i) => {
                if let Some(work) = self.work() {
                    work.turn_row(i);
                }
            }
            Act::Pile | Act::Steps => {
                if let Some(work) = self.work() {
                    work.turn_pile();
                }
            }
            Act::OpenCard | Act::Back => {
                if let Some(made) = self.work().and_then(|w| w.made.as_mut()) {
                    made.turn(act == Act::OpenCard);
                }
                if self.key_at.is_some() {
                    self.key_at = Some(match act {
                        Act::OpenCard => Act::Back,
                        _ => Act::OpenCard,
                    });
                }
            }
            Act::Lift(i) => {
                if let Some(made) = self.work().and_then(|w| w.made.as_mut()) {
                    made.lift(i);
                }
            }
            Act::Phone => {
                self.says
                    .set("In the app, it would go to your iPhone now.", 8.0);
                self.note = 4.0;
            }
        }
        cx.notify();
    }

    /// Whatever somebody does themself stops what plays by itself.
    fn hand(&mut self) {
        if self.play.take().is_some() {
            self.says.set("It's yours now. Go on from here.", 8.0);
            self.note = 4.0;
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (stroke, m) = (&event.keystroke, event.keystroke.modifiers);
        let key = stroke.key.as_str();
        self.quiet = 0.0;
        if m.platform {
            let act = match key {
                "j" if self.field.ai => Act::Chat,
                "j" => Act::Ai,
                "r" => Act::Again,
                "p" => Act::PlayAll,
                "1" | "2" | "3" => Act::Feel(key.parse::<usize>().unwrap_or(1) - 1),
                "l" => Act::Light,
                "k" => Act::Less,
                "." if self.job.is_some() => Act::Send,
                "q" | "w" => return cx.quit(),
                _ => {
                    self.field.key(key, None, true, false);
                    self.key_at = None;
                    return cx.notify();
                }
            };
            if act != Act::PlayAll {
                self.hand();
            }
            return self.act(act, cx);
        }
        self.hand();
        let menu = self.field.menu().map(|m| (m.pick, m.items.len()));
        match (key, menu) {
            ("escape", Some((pick, _))) => {
                self.field.close();
                self.key_at = self.key_at.map(|_| Act::Open(pick));
            }
            ("escape", None) => {
                let open = self
                    .work()
                    .and_then(|w| w.made.as_ref())
                    .is_some_and(|m| m.opened);
                match () {
                    _ if open => self.act(Act::Back, cx),
                    _ if self.job.is_some() => self.act(Act::Send, cx),
                    _ => self.key_at = None,
                }
            }
            ("up" | "down", Some((_, count))) => {
                let at = match self.key_at {
                    Some(Act::Item(i)) => i as isize,
                    _ if key == "down" => -1,
                    _ => count as isize,
                };
                let to = at + if key == "down" { 1 } else { -1 };
                self.key_at = Some(Act::Item(to.rem_euclid(count as isize) as usize));
            }
            ("tab", _) => {
                if menu.is_some() {
                    self.field.close();
                }
                self.step(m.shift);
            }
            ("enter", _) => match self.key_at {
                Some(act) => self.act(act, cx),
                None if self.job.is_none() => self.act(Act::Send, cx),
                None => {}
            },
            ("space", _) if self.key_at.is_some() => {
                if let Some(act) = self.key_at {
                    self.act(act, cx);
                }
            }
            _ => {
                let typed = stroke.key_char.as_deref().filter(|_| !m.control);
                let typed = if key == "space" { Some(" ") } else { typed };
                if self.field.key(key, typed, false, m.alt) {
                    self.key_at = None;
                }
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    /// To the next thing that can be pressed, or the one before. The words are one of them.
    fn step(&mut self, back: bool) {
        let mut stops: Vec<Option<Act>> = vec![None];
        for (act, _) in &self.spots {
            let skip = matches!(act, Act::Write | Act::Item(_));
            if !skip && !stops.contains(&Some(*act)) {
                stops.push(Some(*act));
            }
        }
        let at = stops.iter().position(|s| *s == self.key_at).unwrap_or(0);
        let by = if back { stops.len() - 1 } else { 1 };
        self.key_at = stops[(at + by) % stops.len()];
    }

    fn under(&self, at: Point<Pixels>) -> Option<Act> {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let here = |b: &R| x >= b.x && x < b.end() && y >= b.y && y < b.foot();
        (self.spots.iter().rev())
            .find(|(_, b)| here(b))
            .map(|(act, _)| *act)
    }

    /// Lets time pass for everything. Gives how long the next frame may wait, if there's one.
    fn tick(&mut self, time: f32, cx: &mut Context<Self>) -> Option<f32> {
        self.playing(time, cx);
        if self.note > 0.0 {
            self.note -= time;
            if self.note <= 0.0 {
                self.says
                    .set("A made-up job on a timetable. Nothing runs.", 8.0);
            }
        }
        let pace = self.pace;
        // Springs that set off now begin now, not when the last frame was.
        let clock = time;
        let time = if self.waited {
            time.min(1.0 / 60.0)
        } else {
            time
        };
        if let Some(job) = &mut self.job {
            let told = job.tick(clock);
            let mut over = false;
            for tell in told {
                over |= matches!(tell, job::Tell::Over(_));
                if let Some(work) = self.work() {
                    work.tell(tell, pace);
                }
            }
            if over {
                self.job = None;
                self.on.clear();
            }
            self.quiet = 0.0;
        }
        self.quiet += clock;
        let goes = self.quiet < AWAKE || self.job.is_some();
        self.lives.go(goes as u8 as f32, plain(1.2));
        let single = [
            &mut self.ink,
            &mut self.lives,
            &mut self.over_seen,
            &mut self.give,
            &mut self.scroll,
        ];
        let mut moves = all(single, time, pace) | self.says.tick(time, pace);
        if !pace.less {
            self.life += (clock * self.lives.v) as f64;
        }
        let (fields, runs) = self.field.tick(time, pace);
        moves |= fields;
        // Each agent does in the list what it does in its message.
        let mut does = [State::Idle; AGENTS.len()];
        for entry in &mut self.entries {
            moves |= entry.grow.tick(time, pace);
            match &mut entry.what {
                What::Said(_) => {}
                What::Mine { fly, name, .. } => moves |= all([fly, name], time, pace),
                What::Work {
                    work,
                    ball,
                    come,
                    name,
                    ..
                } => {
                    moves |= all([come, name], time, pace) | work.tick(time, pace);
                    ball.state = work.does[0].now;
                    ball.pass(time, pace.less);
                    if work.going() {
                        does[work.lead as usize] = work.does[0].now;
                        does[work.helper as usize] = work.does[1].now;
                    }
                    moves |= ball.waits(self.life).is_some_and(|w| w < 0.02)
                        && self.lives.v > 0.0
                        && !pace.less;
                }
            }
        }
        self.entries.retain(|e| !e.gone || e.grow.v > 0.01);
        for (ball, state) in self.balls.iter_mut().zip(does) {
            ball.state = state;
            ball.pass(time, pace.less);
            moves |=
                ball.waits(self.life).is_some_and(|w| w < 0.02) && self.lives.v > 0.0 && !pace.less;
        }
        match () {
            _ if moves => Some(0.0),
            _ if runs => Some(1.0 / 60.0),
            _ if self.job.is_some() && !pace.less => Some(1.0 / 60.0),
            _ if self.job.as_ref().is_some_and(|j| !j.waits) => Some(0.05),
            _ if self.note > 0.0 || self.play.is_some() => Some(0.05),
            _ if self.lives.v > 0.0 && !pace.less => Some(1.0 / 20.0),
            _ if self.lives.v > 0.0 => Some(0.5),
            _ => None,
        }
    }

    /// Plays all of it by itself, and says what there is to see.
    fn playing(&mut self, time: f32, cx: &mut Context<Self>) {
        let Some(play) = &mut self.play else {
            return;
        };
        play.wait -= time;
        if play.wait > 0.0 {
            return;
        }
        let at = play.at;
        let stage = self.work().map(|w| w.stage);
        let (act, says, wait): (Option<Act>, &str, f32) = match at {
            0 => (
                Some(Act::Ai),
                "The message field grows into the AI field",
                1.7,
            ),
            1 => (Some(Act::Open(Pick::Agent)), "Pick who does it", 1.5),
            2 => (Some(Act::Shut), "Pick who does it", 0.4),
            3 => (
                Some(Act::Open(Pick::Where)),
                "It picks the computer, or you do",
                1.9,
            ),
            4 => (Some(Act::Shut), "It picks the computer, and says why", 1.6),
            5 => (Some(Act::Send), "Send it, and the words fly up", 1.6),
            6 if stage == Some(Stage::Yours) => (None, "It stops and waits for your yes", 2.2),
            6 => {
                let two = self.work().is_some_and(|w| w.does[1].now != State::Idle);
                let says = match two {
                    true => "Two agents on two computers, one job",
                    false => "You see the work, step by step",
                };
                self.says.set(says, 8.0);
                return;
            }
            7 => (Some(Act::Yes), "Your yes, and on it goes", 1.6),
            8 if stage == Some(Stage::Over) => (None, "It all gathers into the result", 2.0),
            8 => {
                let says = match self.work().map(|w| w.does[0].now) {
                    Some(State::Stuck | State::Retrying) => "Trouble: it goes round it",
                    Some(State::Working) => "Your yes, and on it goes",
                    _ => "Real counts, never guesses",
                };
                self.says.set(says, 8.0);
                return;
            }
            9 => (Some(Act::OpenCard), "The card becomes its page", 1.8),
            10 => (Some(Act::Lift(2)), "And it works", 1.8),
            11 => (Some(Act::Back), "And back", 1.3),
            12 => (Some(Act::Chat), "And back to chatting", 2.2),
            _ => {
                self.play = None;
                self.says
                    .set("⌘P plays it again, ⌘R starts over for you to try", 8.0);
                self.note = 6.0;
                return;
            }
        };
        if let Some(play) = &mut self.play {
            (play.at, play.wait) = (at + 1, wait);
        }
        self.says.set(says, 8.0);
        if let Some(act) = act {
            self.act(act, cx);
        }
    }

    /// The strip on top: that it's a demo, and how it moves.
    fn strip(&self, out: &mut Out, wide_: f32, window: &Window) {
        let ink = out.ink;
        let chip = r(18.0, 9.0, 52.0, 24.0);
        out.box_(chip, 8.0, ink.raise2);
        out.text_in(chip, "Demo", LABEL_BOLD, ink.text);
        out.swap(82.0, 11.0, &self.says, SMALL, ink.soft);
        let less = if self.pace.less {
            "Full motion"
        } else {
            "Less motion"
        };
        let light = if self.light { "Dark" } else { "Light" };
        let play = if self.play.is_some() {
            "Stop playing"
        } else {
            "Play it all  ⌘P"
        };
        let mut all = vec![
            (Act::PlayAll, play, false),
            (Act::Again, "Start again  ⌘R", false),
        ];
        for (i, (feel, name)) in FEELS.iter().enumerate() {
            all.push((Act::Feel(i), name, *feel == self.pace.feel));
        }
        all.extend([(Act::Less, less, false), (Act::Light, light, false)]);
        let widths: Vec<f32> = all
            .iter()
            .map(|b| wide(b.1, SMALL, window) + 22.0)
            .collect();
        let mut x = wide_ - 14.0 - widths.iter().map(|w| w + 4.0).sum::<f32>();
        for ((act, name, now), wide) in all.into_iter().zip(widths) {
            let at = r(x, 8.0, wide, 26.0);
            out.button(
                act,
                at,
                99.0,
                if now {
                    ink.chosen
                } else {
                    ink.act.opacity(0.0)
                },
            );
            out.text_in(at, name, SMALL, if now { ink.text } else { ink.soft });
            x += wide + 4.0;
        }
    }

    fn open(&self) -> f32 {
        (self.entries.iter())
            .filter_map(|e| match &e.what {
                What::Work { work, .. } => work.made.as_ref().map(|m| m.open.v),
                _ => None,
            })
            .fold(0.0, f32::max)
    }

    /// Puts everything down for one frame.
    fn draw(&mut self, out: &mut Out, all: R, writes: bool, window: &Window) {
        let ink = out.ink;
        self.strip(out, all.w, window);
        let app = r(14.0, 42.0, all.w - 28.0, all.h - 56.0);
        out.box_(app, 26.0, ink.ground);
        let plan = Plan::new(app, self.open());
        around::left(out, &plan);
        let seen = part(1.0 - 2.0 * self.open());
        let life = self.life;
        around::right(out, plan.info, (&self.balls, life), &self.on, seen);
        let chat = plan.chat;
        out.box_(chat, 20.0, ink.sheet);
        let yours = (self.entries.iter()).any(|e| match &e.what {
            What::Work { work, .. } => work.stage == Stage::Yours,
            _ => false,
        });
        let width = chat.w - 36.0;
        self.field.arrange(width, self.job.is_some(), yours, window);
        let high = self.field.high();
        let field = r(chat.x + 18.0, chat.foot() - 36.0 - high, width, high);
        let (body, inner) = (chat.w - 48.0, chat.w - 48.0 - 54.0);
        // From the foot up: what's new stands right over the field.
        let highs: Vec<f32> = (self.entries.iter_mut())
            .map(|e| {
                let high = match &mut e.what {
                    What::Said(s) => around::high(s.words, !s.liked.is_empty(), inner, window),
                    What::Mine { words, .. } => around::high(words, false, inner, window),
                    What::Work { work, .. } => {
                        work.arrange(inner, window);
                        work.high() + 50.0
                    }
                };
                high * e.grow.v.max(0.0)
            })
            .collect();
        let list = r(
            chat.x,
            chat.y + 118.0,
            chat.w,
            field.y - 16.0 - chat.y - 118.0,
        );
        let most = (highs.iter().sum::<f32>() - list.h + 12.0).max(0.0);
        if self.scroll.to > most {
            self.scroll.go(most, plain(0.2));
        }
        let mut y = list.foot() - highs.iter().sum::<f32>() + self.scroll.v.min(most);
        let mut tops = vec![];
        for high in &highs {
            tops.push(y);
            y += high;
        }
        let (pace, page) = (self.pace, plan.page);
        let (text_at, seat) = (self.field.text_at, self.field.seat);
        let entries = &mut self.entries;
        let agents = &self.balls;
        out.clip(list, |out| {
            for (entry, top) in entries.iter_mut().zip(&tops) {
                let at = r(chat.x + 24.0, *top, body, 0.0);
                let seen = part(entry.grow.v);
                match &mut entry.what {
                    What::Said(said) => {
                        around::said(out, at, said, &agents[2], life, window);
                    }
                    What::Mine { name, fly, words } => {
                        let seen = seen * part(name.v);
                        around::by(out, at, YOU, ("now", ""), seen, window);
                        if fly.v == 1.0 {
                            let color = ink.text.opacity(part(entry.grow.v));
                            out.lines(at.x + 54.0, at.y + 31.0, inner, words, BODY, color);
                        }
                    }
                    What::Work {
                        work, name, mine, ..
                    } => {
                        let name = seen * part(name.v);
                        let tag = if *mine { "Only you see this" } else { "Agent" };
                        around::by(out, at, By::Agent(work.lead), ("now", tag), name, window);
                        if seen > 0.3 {
                            work.draw(out, [at.x + 54.0, at.y + 36.0], inner, life, pace);
                        }
                        if let Some(made) = &work.made {
                            made.left_behind(out);
                            if made.open.v <= 0.0 && !entry.gone {
                                made.draw(out, page);
                            }
                        }
                    }
                }
            }
        });
        around::top(out, chat);
        let lead = self.field.agent as usize;
        let balls = &self.balls;
        self.field
            .draw(out, field, &balls[lead], life, (pace, writes), window);
        // What's on its way between the field and the channel, over both.
        for (entry, top) in self.entries.iter_mut().zip(&tops) {
            let x = chat.x + 24.0;
            match &mut entry.what {
                What::Mine { words, fly, .. } if fly.v != 1.0 => {
                    let t = fly.v;
                    let at = [mix(text_at[0], x + 54.0, t), mix(text_at[1], top + 31.0, t)];
                    out.mark("words", 0, at);
                    let box_ = r(
                        mix(field.x, at[0] - 12.0, part(t)),
                        mix(field.y, at[1] - 8.0, part(t)),
                        mix(
                            field.w,
                            wide(words, BODY, window).min(inner) + 24.0,
                            part(t),
                        ),
                        mix(field.h, 38.0, part(t)),
                    );
                    // Solid enough to read the words while they're over the field.
                    let fade = part(t * 9.0) * part((1.0 - t) * 2.2);
                    out.box_(box_, 22.0, ink.raise2.opacity(fade));
                    out.lines(at[0], at[1], inner, words, BODY, ink.text);
                }
                What::Work {
                    ball, come, work, ..
                } => {
                    let t = come.v;
                    let to = [x + 20.0, top + 30.0];
                    let at = [mix(seat[0], to[0], t), mix(seat[1], to[1], t)];
                    let side = mix(24.0, 40.0, t);
                    let seen = part(entry.grow.v * 3.0) * part(t * 8.0);
                    // Gone under the channel's head when it's scrolled there.
                    let under = at[1] < list.y + 16.0;
                    if !entry.gone && !under {
                        out.ball(ball, at, side, life, seen);
                        out.mark("ball", 0, at);
                    }
                    if let Some(made) = &work.made
                        && made.open.v > 0.0
                    {
                        made.draw(out, page);
                    }
                }
                _ => {}
            }
        }
    }

    /// Asks for the next frame, now or after a while.
    fn next(&mut self, wait: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        self.waited = wait != Some(0.0);
        let Some(wait) = wait else {
            self.last = None;
            return;
        };
        if wait == 0.0 {
            return window.request_animation_frame();
        }
        if std::mem::replace(&mut self.asked, true) {
            return;
        }
        let long = Duration::from_secs_f32(wait - 0.002);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(long).await;
            this.update(cx, |this, cx| {
                this.asked = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        DRAWN.fetch_add(1, Ordering::Relaxed);
        let now = cx.background_executor().now();
        let time = self.last.map_or(0.0, |last| (now - last).as_secs_f32());
        self.last = Some(now);
        let all = window.viewport_size();
        let all = r(0.0, 0.0, all.width.into(), all.height.into());
        let mut out = Out::new(Ink::new(self.ink.v), all);
        (out.press, out.over) = ((self.held, self.give.v), (self.over, self.over_seen.v));
        out.focus = self.key_at;
        // Less time at once than it took, if it took long: late is better than a jump.
        let wait = self.tick(time.min(0.05), cx);
        let writes = self.key_at.is_none() && self.focus.is_focused(window);
        self.draw(&mut out, all, writes, window);
        // What was drawn may have set new goals.
        let wait = wait.or((time == 0.0).then_some(0.0));
        self.next(wait, window, cx);
        self.spots = out.spots;
        self.marks = out.marks;
        let ink = out.ink;
        let back = look::blend(rgb(0x1f1f22), rgb(0xe4e4e8), ink.light);
        let press = cx.listener(|this, event: &MouseDownEvent, window, cx| {
            this.focus.focus(window, cx);
            this.hand();
            this.held = this.under(event.position);
            this.give.go(this.pace.feel.press(), plain(0.06));
            this.key_at = None;
            if this
                .held
                .is_none_or(|act| !matches!(act, Act::Item(_) | Act::Open(_)))
            {
                this.field.close();
            }
            this.quiet = 0.0;
            cx.notify();
        });
        let release = cx.listener(|this, event: &MouseUpEvent, _, cx| {
            this.give.go(0.0, lively(0.22));
            if let Some(act) = this.held
                && this.under(event.position) == Some(act)
            {
                this.act(act, cx);
            }
            cx.notify();
        });
        let glide = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            let under = this.under(event.position);
            if under != this.over {
                if under.is_some() {
                    this.over = under;
                    this.over_seen.set(0.0);
                }
                this.over_seen.go(under.is_some() as u8 as f32, plain(0.16));
                if under.is_none() {
                    this.over = None;
                }
                cx.notify();
            }
        });
        let scroll = cx.listener(|this, event: &ScrollEvent, window, cx| {
            let by = f32::from(event.delta.pixel_delta(window.line_height()).y);
            let to = (this.scroll.v + by).max(0.0);
            this.scroll.set(to);
            cx.notify();
        });
        div()
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(back)
            .when(self.over.is_some(), |d| match self.over {
                Some(Act::Write) => d.cursor_text(),
                _ => d.cursor_pointer(),
            })
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, press)
            .on_mouse_up(MouseButton::Left, release)
            .on_mouse_move(glide)
            .on_scroll(scroll)
            .children(out.things)
    }
}

/// Opens it in a window.
pub fn open() -> anyhow::Result<()> {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(SIZE[0]), px(SIZE[1])), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(1080.0), px(700.0))),
            titlebar: Some(TitlebarOptions {
                title: Some("Demo: an AI at work".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let opening = cx.open_window(options, |window, cx| cx.new(|cx| Demo::new(window, cx)));
        cx.activate(true);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                eprintln!("no window: {e:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}
