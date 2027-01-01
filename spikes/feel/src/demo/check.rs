//! The demo without a window: that it plays from start to end, that nothing jumps, that it
//! comes to rest, what it costs, and pictures of it.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use gpui::*;

use super::act::{Act, Pick};
use super::motion::Feel;
use super::steps::Stage;
use super::world::Mode;
use super::{DRAWN, Demo, SIZE};
use crate::headless::{Draws, context};
use crate::used;

const TICK: Duration = Duration::from_micros(8_334);

struct Screen {
    cx: HeadlessAppContext,
    window: WindowHandle<Demo>,
    draws: Draws,
    handed: usize,
    marks: Vec<(&'static str, usize, [f32; 2])>,
    /// The fastest each thing went, in px a frame, and when.
    fast: Vec<(&'static str, f32, f32)>,
    at: f32,
}

impl Screen {
    fn new(size_: [f32; 2]) -> Result<Screen> {
        let (mut cx, draws) = context();
        let window = cx.open_window(size(px(size_[0]), px(size_[1])), |window, cx| {
            window.activate_window();
            cx.new(|cx| Demo::new(window, cx))
        })?;
        Ok(Screen {
            cx,
            window,
            draws,
            handed: 0,
            marks: vec![],
            fast: vec![],
            at: 0.0,
        })
    }

    fn demo<T>(&mut self, f: impl FnOnce(&mut Demo, &mut Context<Demo>) -> T) -> Result<T> {
        self.window.update(&mut self.cx, |demo, _, cx| f(demo, cx))
    }

    fn act(&mut self, act: Act) -> Result<()> {
        self.demo(|demo, cx| demo.act(act, cx))
    }

    fn frame(&mut self) -> Result<bool> {
        self.cx.advance_clock(TICK);
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window.into(), |_, w, cx| w.simulate_next_frame(cx))?;
        self.at += TICK.as_secs_f32();
        let drawn = DRAWN.load(Ordering::Relaxed);
        if std::mem::replace(&mut self.handed, drawn) == drawn {
            return Ok(false);
        }
        self.cx.capture_screenshot(self.window.into())?;
        let marks = self.demo(|demo, _| demo.marks.clone())?;
        for (name, which, [x, y]) in &marks {
            let same = |m: &&(&str, usize, [f32; 2])| m.0 == *name && m.1 == *which;
            let Some((.., [a, b])) = self.marks.iter().find(same) else {
                continue;
            };
            let far = (x - a).hypot(y - b);
            match self.fast.iter_mut().find(|f| f.0 == *name) {
                Some(fast) if far > fast.1 => (fast.1, fast.2) = (far, self.at),
                Some(_) => {}
                None => self.fast.push((name, far, self.at)),
            }
        }
        self.marks = marks;
        Ok(true)
    }

    fn pass(&mut self, seconds: f32) -> Result<usize> {
        let mut drew = 0;
        for _ in 0..(seconds / TICK.as_secs_f32()) as usize {
            drew += self.frame()? as usize;
        }
        Ok(drew)
    }

    fn stage(&mut self) -> Result<Option<Stage>> {
        self.demo(|demo, _| demo.work().map(|w| w.stage))
    }

    fn until(&mut self, stage: Stage) -> Result<f32> {
        let from = self.at;
        while self.stage()? != Some(stage) {
            ensure!(self.at - from < 60.0, "never came to {stage:?}");
            self.frame()?;
        }
        Ok(self.at - from)
    }

    fn still(&mut self, to: &Path) -> Result<()> {
        self.draws.picture.set(true);
        let picture = self.cx.capture_screenshot(self.window.into());
        self.draws.picture.set(false);
        picture?.save(to)?;
        Ok(())
    }

    fn key(&mut self, key: &'static str) -> Result<()> {
        let stroke = Keystroke::parse(key)?;
        self.cx.update_window(self.window.into(), |_, window, cx| {
            window.dispatch_keystroke(stroke, cx);
        })?;
        Ok(())
    }

    fn told(&self, name: &str) {
        let mut fast = self.fast.clone();
        fast.sort_by(|a, b| b.1.total_cmp(&a.1));
        let all: Vec<_> = (fast.iter())
            .map(|(name, far, at)| format!("{name} {far:.1} at {at:.1} s"))
            .collect();
        println!("{name}: fastest, px a frame: {}", all.join(", "));
    }
}

pub fn run(to: &Path) -> Result<()> {
    pictures(to)?;
    alone()?;
    turned()?;
    keys()?;
    cost()
}

/// Six moments, and the same in light and in a smaller window.
fn pictures(to: &Path) -> Result<()> {
    let mut s = Screen::new(SIZE)?;
    s.pass(0.3)?;
    s.act(Act::Ai)?;
    s.pass(1.2)?;
    s.act(Act::Open(Pick::Where))?;
    s.pass(1.0)?;
    s.still(&to.join("demo-1.png"))?;
    s.act(Act::Shut)?;
    s.pass(0.4)?;
    s.act(Act::Send)?;
    s.pass(0.12)?;
    s.still(&to.join("demo-2.png"))?;
    s.pass(6.9)?;
    s.still(&to.join("demo-3.png"))?;
    let asks = s.until(Stage::Yours)?;
    s.pass(1.0)?;
    s.still(&to.join("demo-4.png"))?;
    s.act(Act::Yes)?;
    s.pass(6.0)?;
    s.still(&to.join("demo-5.png"))?;
    let over = s.until(Stage::Over)?;
    println!(
        "asks after {:.1} s, over {:.1} s after the yes",
        asks + 7.0,
        over + 6.0
    );
    s.pass(1.5)?;
    s.still(&to.join("demo-more-card.png"))?;
    s.act(Act::OpenCard)?;
    s.pass(1.5)?;
    s.still(&to.join("demo-6.png"))?;
    s.act(Act::Light)?;
    s.pass(1.0)?;
    s.still(&to.join("demo-more-light.png"))?;
    s.told("by hand");

    let mut s = Screen::new([1080.0, 700.0])?;
    s.act(Act::Ai)?;
    s.pass(1.0)?;
    s.act(Act::Send)?;
    s.until(Stage::Yours)?;
    s.pass(1.0)?;
    s.still(&to.join("demo-more-small.png"))?;

    for (name, mode) in [("ask", Mode::Ask), ("plan", Mode::Plan)] {
        let mut s = Screen::new(SIZE)?;
        s.act(Act::Ai)?;
        s.act(Act::Mode(mode))?;
        s.pass(0.5)?;
        s.act(Act::Send)?;
        s.until(Stage::Over)?;
        s.pass(4.0)?;
        s.act(Act::Pile)?;
        s.pass(1.0)?;
        s.act(Act::Row(1))?;
        s.pass(1.0)?;
        s.still(&to.join(format!("demo-more-{name}.png")))?;
    }
    // Words of one's own, typed, on a computer that somebody has to lend.
    let mut s = Screen::new(SIZE)?;
    s.key("cmd-j")?;
    s.key("cmd-a")?;
    for key in [
        "r",
        "e",
        "n",
        "d",
        "e",
        "r",
        "space",
        "x",
        "backspace",
        "3",
        "d",
    ] {
        s.key(key)?;
    }
    s.pass(0.6)?;
    let words = s.demo(|demo, _| demo.field.words.clone())?;
    ensure!(words == "render 3d", "typed {words:?}");
    s.key("enter")?;
    s.until(Stage::Yours)?;
    s.act(Act::No)?;
    s.until(Stage::Over)?;
    s.act(Act::Steps)?;
    s.pass(1.5)?;
    s.still(&to.join("demo-more-robin.png"))
}

/// It plays all by itself, and then nothing is drawn any more.
fn alone() -> Result<()> {
    for feel in 0..3 {
        let mut s = Screen::new(SIZE)?;
        s.act(Act::Feel(feel))?;
        s.pass(0.5)?;
        s.act(Act::PlayAll)?;
        while s.demo(|demo, _| demo.play.is_some())? {
            ensure!(s.at < 120.0, "never ended");
            s.frame()?;
        }
        let long = s.at;
        s.pass(16.0)?;
        let after = s.pass(10.0)?;
        s.told(&format!(
            "{:?}, alone, {long:.1} s",
            [Feel::Calm, Feel::Alive, Feel::Extra][feel]
        ));
        println!("  drawn in 10 s at the end: {after}");
    }
    let mut s = Screen::new(SIZE)?;
    s.act(Act::Less)?;
    s.act(Act::PlayAll)?;
    let mut drew = 0;
    while s.demo(|demo, _| demo.play.is_some())? {
        drew += s.frame()? as usize;
    }
    println!("less motion: {drew} frames in {:.1} s", s.at);
    Ok(())
}

/// Everything turned round midway, and stopped at every moment.
fn turned() -> Result<()> {
    let mut s = Screen::new(SIZE)?;
    for wait in [0.05, 0.1, 0.15, 0.2, 0.3] {
        for act in [
            Act::Ai,
            Act::Chat,
            Act::Ai,
            Act::Open(Pick::Where),
            Act::Open(Pick::Agent),
        ] {
            s.act(act)?;
            s.pass(wait)?;
        }
        s.act(Act::Chat)?;
        s.pass(wait)?;
    }
    s.told("field and menus turned midway");
    for after in 0..26 {
        let mut s = Screen::new(SIZE)?;
        s.act(Act::Ai)?;
        s.pass(0.3)?;
        s.act(Act::Send)?;
        for _ in 0..after {
            s.pass(1.0)?;
            if s.stage()? == Some(Stage::Yours) {
                s.act(if after % 2 == 0 { Act::Yes } else { Act::No })?;
            }
        }
        s.pass(0.37)?;
        if s.stage()? == Some(Stage::Over) {
            break;
        }
        s.act(Act::Send)?;
        s.pass(0.2)?;
        ensure!(
            s.stage()? == Some(Stage::Stopped),
            "didn't stop after {after} s"
        );
        s.pass(1.0)?;
        s.act(Act::Again)?;
        s.pass(20.0)?;
        let drew = s.pass(3.0)?;
        let left = s.demo(|demo, _| demo.entries.len())?;
        ensure!(
            drew == 0 && left == 5,
            "after {after} s: {drew} frames, {left} messages"
        );
    }
    println!("stopped at every second and started again: each came to rest");
    let mut s = Screen::new(SIZE)?;
    s.act(Act::Ai)?;
    s.act(Act::Send)?;
    s.until(Stage::Yours)?;
    s.act(Act::No)?;
    s.until(Stage::Over)?;
    s.pass(1.0)?;
    s.fast.clear();
    for wait in [0.05, 0.1, 0.2, 0.3, 0.4] {
        s.act(Act::OpenCard)?;
        s.pass(wait)?;
        s.act(Act::Back)?;
        s.pass(wait)?;
    }
    s.told("card and page turned midway");
    Ok(())
}

/// The whole way with nothing but keys.
fn keys() -> Result<()> {
    let mut s = Screen::new(SIZE)?;
    for key in ["cmd-j", "tab"] {
        s.key(key)?;
        s.pass(0.6)?;
    }
    let to = |s: &mut Screen, act: Act| -> Result<()> {
        for _ in 0..60 {
            if s.demo(|demo, _| demo.key_at == Some(act))? {
                return Ok(());
            }
            s.key("tab")?;
            s.pass(0.05)?;
        }
        anyhow::bail!("the keyboard never came to {act:?}")
    };
    to(&mut s, Act::Open(Pick::Where))?;
    for key in ["enter", "down", "down", "enter"] {
        s.key(key)?;
        s.pass(0.4)?;
    }
    let on = s.demo(|demo, _| (demo.field.on, demo.key_at))?;
    ensure!(
        on == (Some(1), Some(Act::Open(Pick::Where))),
        "chose {on:?}"
    );
    to(&mut s, Act::Send)?;
    s.key("enter")?;
    s.until(Stage::Yours)?;
    s.pass(0.5)?;
    to(&mut s, Act::Yes)?;
    s.key("enter")?;
    s.until(Stage::Over)?;
    s.pass(1.0)?;
    to(&mut s, Act::OpenCard)?;
    s.key("enter")?;
    s.pass(1.0)?;
    s.key("escape")?;
    s.pass(1.0)?;
    let open = s.demo(|demo, _| demo.open())?;
    ensure!(open == 0.0, "the page is still open");
    println!("the whole way by keyboard: works");
    Ok(())
}

/// What a frame takes, and how much of the processor at the display's pace.
fn cost() -> Result<()> {
    println!(
        "{:<32} {:>7} {:>8} {:>8} {:>8}",
        "per frame, ms", "drawn", "middle", "95 %", "slowest"
    );
    let mut s = Screen::new(SIZE)?;
    s.act(Act::Ai)?;
    s.pass(1.0)?;
    let part = |s: &mut Screen, name: &str, long: f32| -> Result<()> {
        let mut took = vec![];
        let frames = (long / TICK.as_secs_f32()) as usize;
        let (start, before) = (Instant::now(), used());
        for n in 0..frames {
            let at = Instant::now();
            if s.frame()? {
                took.push(at.elapsed().as_secs_f64() * 1000.0);
            }
            // At the pace of a display, so the processor's share is a real one.
            let next = start + TICK * (n as u32 + 1);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        let share = (used() - before).as_secs_f64() / start.elapsed().as_secs_f64() * 100.0;
        took.sort_by(f64::total_cmp);
        let at = |p: f64| {
            took.get(((took.len().max(1) - 1) as f64 * p) as usize)
                .unwrap_or(&0.0)
        };
        println!(
            "{name:<32} {:>7} {:>8.2} {:>8.2} {:>8.2}   {share:.1} % of one core",
            took.len(),
            at(0.5),
            at(0.95),
            at(1.0)
        );
        Ok(())
    };
    part(&mut s, "AI field open, breathing", 3.0)?;
    s.act(Act::Send)?;
    part(&mut s, "sending and the first steps", 4.0)?;
    part(&mut s, "two agents at work", 3.5)?;
    s.until(Stage::Yours)?;
    s.pass(1.0)?;
    part(&mut s, "waiting for the yes", 2.0)?;
    s.act(Act::Yes)?;
    s.pass(3.9)?;
    part(&mut s, "the busiest: tests and build", 3.0)?;
    s.until(Stage::Over)?;
    s.act(Act::OpenCard)?;
    part(&mut s, "the end, and the page opens", 1.5)?;
    s.pass(16.0)?;
    part(&mut s, "at rest, all there", 3.0)
}
