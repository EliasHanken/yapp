//! Nothing is drawn when nothing happens (`docs/design/motion.md`, "At rest and for everyone").
//! [`watch`] a window, and [`wrongs`] lets a minute and a half of the app's time go by and says by
//! name what was drawn in the last minute. Time is the test's own: a slow computer changes
//! nothing. Each place of the app is checked beside its other tests, or in `places.rs`.
//!
//! What draws on purpose is given as a [`May`], with why and how often. One that didn't draw
//! fails too, so the lists stay true.
//!
//! How it knows a name:
//! - a frame asked for with [`wake::again`](crate::wake::again), or a moment with
//!   [`Wake`](crate::wake::Wake): the line that asked;
//! - one of our springs (`motion::Movement`) on its way: the line it's made at;
//! - a clock that says so with [`wake::rings`](crate::wake::rings): that line;
//! - any other clock: the function that drew or its file, from the stack at that moment. Each
//!   system writes those its own way, and a computer that only runs the tests may have no names at
//!   all, so what's on a list never goes by this.

use std::backtrace::Backtrace;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::panic::Location;
use std::time::Duration;

use gpui::{
    AnyView, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    VisualTestContext, Window, div,
};

mod places;
mod tests;

/// What comes or goes by itself once has done so after this: what slides in, a hint that goes.
const SETTLES: Duration = Duration::from_secs(30);
/// How long nothing may be drawn after that.
const WATCHED: Duration = Duration::from_secs(60);
const A_FRAME: Duration = Duration::from_millis(16);
/// Without a frame to draw time goes in larger steps. Clocks still ring when they're due.
const A_STEP: Duration = Duration::from_millis(100);
/// Ten seconds of one frame after the other: nobody has to wait for the rest.
const ENOUGH: usize = 600;
/// Of those, the last ones say who it is. What only settled is over by then.
const LAST: usize = 300;

/// Something that draws on purpose while nothing else happens.
#[derive(Clone, Copy)]
pub(crate) struct May {
    /// Its file. A clock says it with [`wake::rings`](crate::wake::rings).
    pub who: &'static str,
    /// How often a second at the most.
    pub a_second: f64,
    pub why: &'static str,
}

/// In each place while you're in a call.
pub(crate) const TIME_IN_CALL: May = May {
    who: "src/call_faces/lasted.rs",
    a_second: 1.0,
    why: "the time in your call counts the seconds",
};

/// Where Docs shows its list.
pub(crate) const SINCE_WHEN: May = May {
    who: "src/docs/page/overview.rs",
    a_second: 1.0 / 30.0,
    why: "\"3 min\" doesn't stay right",
};

/// Why something was drawn, as far as it was told.
#[derive(Default)]
struct Why {
    /// Who asked for the frame, while the last one was drawn.
    asked: Vec<String>,
    /// Who waited for this moment.
    due: Option<String>,
    /// Somebody waited for the next frame.
    by_frame: bool,
    /// Where it was drawn from, if nobody said.
    from: Option<Backtrace>,
}

impl Why {
    fn names(&self) -> Vec<String> {
        if let Some(due) = &self.due {
            return vec![format!("{due}, which waited for this moment")];
        }
        if !self.by_frame {
            let from = self.from.as_ref().map(|from| from.to_string());
            return vec![drawn_by(&from.unwrap_or_default())];
        }
        if self.asked.is_empty() {
            return vec![
                "somebody who asks for frame after frame and isn't told: window.on_next_frame, or \
                 an animation or a moving picture of GPUI's own"
                    .into(),
            ];
        }
        self.asked.clone()
    }
}

#[derive(Default)]
struct Noted {
    asked: Vec<String>,
    due: Option<String>,
    by_frame: bool,
    drawn: Vec<Why>,
}

thread_local! {
    /// Of this thread's test, while it watches.
    static NOTED: RefCell<Option<Noted>> = const { RefCell::new(None) };
}

fn note(f: impl FnOnce(&mut Noted)) {
    NOTED.with_borrow_mut(|noted| noted.as_mut().map(f));
}

fn place(at: &Location<'_>) -> String {
    format!("{}:{}", at.file().replace('\\', "/"), at.line())
}

/// `at` asks for the next frame.
pub(crate) fn asks(at: &Location<'_>) {
    note(|noted| noted.asked.push(place(at)));
}

/// The moment `at` waited for is here.
pub(crate) fn is_due(at: &Location<'_>) {
    note(|noted| noted.due = Some(place(at)));
}

/// The spring made at `at` is drawn at `value`, on its way to `target`.
pub(crate) fn springs(at: &Location<'_>, value: f32, target: f32) {
    if value != target {
        note(|noted| noted.asked.push(format!("a spring of {}", place(at))));
    }
}

/// Who isn't on any list and isn't in the stack either.
const STRANGER: &str = "a clock nobody told us of";

/// Out of a stack, where the app had the window drawn: its function, its file, or both. On Linux a
/// closure's frame is called `{async_closure#0}` and no more, and only its file says whose it is.
fn drawn_by(stack: &str) -> String {
    let stack = stack.replace('\\', "/");
    let mut frames = Vec::<(&str, Option<&str>)>::new();
    for line in stack.lines().map(str::trim) {
        if let Some(place) = line.strip_prefix("at ") {
            if let Some(frame) = frames.last_mut() {
                frame.1 = Some(place);
            }
        } else if let Some((_, function)) = line.split_once(": ") {
            frames.push((function, None));
        }
    }
    // GPUI draws in a test as it's done with what changed: under it is who did.
    let under = (frames.iter()).rposition(|(function, _)| function.contains("flush_effects"));
    let under = &frames[under.map_or(0, |ix| ix + 1)..];
    // Under the clock itself is only the test.
    let clock = (under.iter()).position(|(function, _)| function.contains("TestScheduler"));
    let under = &under[..clock.unwrap_or(under.len())];
    // A task is a closure in the function that started it, and each system writes that its own way.
    let of_the_app = |function: &str| {
        let ours = function.trim_start_matches('<').starts_with("yapp_gpui::");
        let closure = ["::{closure", "::{{closure", "::async_block$", "::closure$"];
        let ends = closure.iter().filter_map(|c| function.find(c)).min();
        ours.then(|| function[..ends.unwrap_or(function.len())].to_owned())
    };
    let in_the_app = |place: &str| {
        let ours = place.starts_with("./src/") || place.contains("apps/desktop-gpui/src/");
        ours.then(|| place.to_owned())
    };
    let ours = under.iter().find_map(|(function, place)| {
        let place = place.and_then(in_the_app);
        // What watches isn't who drew.
        if function.contains("yapp_gpui::at_rest::Watched")
            || place.as_ref().is_some_and(|p| p.contains("src/at_rest.rs"))
        {
            return None;
        }
        match (of_the_app(function), place) {
            (Some(function), Some(place)) => Some(format!("{function} ({place})")),
            (function, place) => function.or(place),
        }
    });
    ours.unwrap_or_else(|| {
        let top = under.iter().take(12).map(|(function, place)| {
            let place = place.map_or(String::new(), |place| format!(" ({place})"));
            format!("\n    {function}{place}")
        });
        let top: String = top.collect();
        match top.is_empty() {
            true => format!("{STRANGER}: this computer has no stack with names"),
            false => {
                format!("{STRANGER}. None of the app's code is in its stack, which begins{top}")
            }
        }
    })
}

/// The view that's watched, under a root of its own: that one is drawn whenever anything in
/// the window is.
struct Watched(AnyView);

impl Render for Watched {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        note(|noted| {
            let due = noted.due.take();
            let told = due.is_some() || noted.by_frame;
            // A clock's drawing in between doesn't answer who asked for the frame.
            let asked = match noted.by_frame {
                true => std::mem::take(&mut noted.asked),
                false => Vec::new(),
            };
            let why = Why {
                asked,
                due,
                by_frame: noted.by_frame,
                from: (!told).then(Backtrace::force_capture),
            };
            noted.drawn.push(why);
        });
        div().size_full().child(self.0.clone())
    }
}

/// Have what's drawn in `view`'s window noted, for [`wrongs`]. The window is in front, where
/// pictures play and a ball turns.
pub(crate) fn watch<V: Render>(view: &Entity<V>, cx: &mut VisualTestContext) {
    let view = AnyView::from(view.clone());
    cx.update(|window, cx| {
        window.activate_window();
        window.replace_root(cx, |_, _| Watched(view));
    });
    cx.run_until_parked();
}

/// What keeps being drawn in `place`, which the window [`watch`]ed shows now, and isn't in `may`,
/// or too often. Empty is good.
pub(crate) fn wrongs(cx: &mut VisualTestContext, place: &str, may: &[May]) -> Vec<String> {
    let watched = cx.update(|window, _| window.root::<Watched>().flatten().is_some());
    assert!(watched, "{place}: its window isn't watched");
    NOTED.set(Some(Noted::default()));
    let mut took = None;
    if passes(cx, SETTLES) {
        note(|noted| noted.drawn.clear());
        took = passes(cx, WATCHED).then_some(WATCHED);
    }
    let mut drawn = NOTED.take().expect("noted").drawn;
    if took.is_none() {
        drawn.drain(..drawn.len().saturating_sub(LAST));
    }
    judge(place, &drawn, took.unwrap_or(A_FRAME * LAST as u32), may)
}

/// Nothing is drawn in `place` but what's in `may`: see [`wrongs`].
#[track_caller]
pub(crate) fn is_still(cx: &mut VisualTestContext, place: &str, may: &[May]) {
    let wrong = wrongs(cx, place, may);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Lets `time` go by, and draws whenever somebody asks for it. Whether it came to the end: after
/// [`ENOUGH`] frames in a row it stops.
fn passes(cx: &mut VisualTestContext, time: Duration) -> bool {
    let ends = cx.executor().now() + time;
    let mut in_a_row = 0;
    while cx.executor().now() < ends {
        let drew = frame(cx);
        in_a_row = if drew { in_a_row + 1 } else { 0 };
        if in_a_row == ENOUGH {
            return false;
        }
        cx.executor()
            .advance_clock(if drew { A_FRAME } else { A_STEP });
        cx.run_until_parked();
    }
    true
}

/// The next frame, as the screen would ask for it. Whether anything was drawn.
fn frame(cx: &mut VisualTestContext) -> bool {
    let drawn = || NOTED.with_borrow(|n| n.as_ref().map_or(0, |n| n.drawn.len()));
    let before = drawn();
    note(|noted| {
        noted.by_frame = true;
        // Whoever that was drew nothing.
        noted.due = None;
    });
    cx.update(|window, cx| window.simulate_next_frame(cx));
    note(|noted| noted.by_frame = false);
    drawn() > before
}

fn judge(place: &str, drawn: &[Why], watched: Duration, may: &[May]) -> Vec<String> {
    let mut times = BTreeMap::<String, usize>::new();
    for why in drawn {
        let mut names = why.names();
        names.sort();
        names.dedup();
        for name in names {
            *times.entry(name).or_default() += 1;
        }
    }
    let seconds = watched.as_secs_f64();
    let mut wrong = Vec::new();
    for (name, &times) in &times {
        let often = match times {
            1 => "once".to_owned(),
            _ => format!("{times} times"),
        };
        let often = format!("{often} in {seconds:.0} seconds, by {name}");
        match may.iter().find(|may| name.contains(may.who)) {
            None => wrong.push(format!("{place}: at rest it's still drawn, {often}")),
            // One more: where in its time the watching began.
            Some(may) if times as f64 > may.a_second * seconds + 1.0 => wrong.push(format!(
                "{place}: drawn {often}. It may {} times a second: {}",
                may.a_second, may.why
            )),
            Some(_) => {}
        }
    }
    for may in may {
        if !times.keys().any(|name| name.contains(may.who)) {
            wrong.push(format!(
                "{place}: {} may draw ({}) and didn't: take it off the list",
                may.who, may.why
            ));
        }
    }
    wrong
}
