//! An agent as a small ball of dots, which move as it works: another movement for each kind of
//! work, and any of them turns into any other, also on the way to a third.
//!
//! [`State`] says what it does and `movement` where each dot is then. [`course`] goes from one
//! state to the next and says when the next frame is due: nothing is drawn for a ball at rest,
//! and one that moves has the window drawn only a few times a second. [`patterns`] is how the
//! dots lie at rest, by which one agent is told from another.

use std::cell::RefCell;
use std::f32::consts::PI;
use std::rc::Rc;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels,
    Point, SharedString, Style, TransformationMatrix, Window, px, size,
};

mod course;
mod orbs;
mod ours;
pub(crate) mod patterns;
#[cfg(test)]
pub(crate) mod tests;

use crate::in_sight::is_seen;
use crate::theme::ThemeColors;
use crate::wake::Wake;
use course::{Course, Pace};
use orbs::Form;
pub(crate) use patterns::Pattern;

/// What an agent does, as its ball shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(test, feature = "drawing-bench")),
    expect(
        dead_code,
        reason = "agents say only a little of what they do yet (#1233)"
    )
)]
pub(crate) enum State {
    /// At rest, in its own pattern.
    Idle,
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
    Reading,
    Editing,
    Helpers,
    /// It waits for something that isn't up to you.
    Waiting,
    /// It waits for your yes.
    YourYes,
    Stuck,
    /// Shown for a moment; then the ball is at rest, ready again.
    Done,
    /// One large check, and it stays: for a piece of work that's over, not for the agent.
    Finished,
}

impl State {
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) const ALL: [State; 29] = {
        use State::*;
        [
            Idle, Working, Gyro, Reasoning, Twins, Searching, Lighthouse, Background, Spiral,
            Using, Tap, Scroll, Type, Zoom, Snap, Record, Retrying, Surge, Compacting, Squeeze,
            Fuse, Reading, Editing, Helpers, Waiting, YourYes, Stuck, Done, Finished,
        ]
    };

    /// How long it moves, in seconds, if it comes to rest: only an agent at work goes on.
    fn ends(self) -> Option<f64> {
        match self {
            State::Idle | State::Done | State::Finished => Some(0.0),
            State::Waiting => Some(WAITS),
            State::YourYes => Some(ours::ASKS),
            State::Stuck => Some(ours::GIVES_UP),
            _ => None,
        }
    }

    /// A moment, in seconds after it began, at which it's plain what it is: that's what's seen
    /// where nothing may move.
    fn plain_at(self) -> f64 {
        match self {
            State::Working | State::Lighthouse => 0.6,
            State::Compacting | State::Fuse => 1.3,
            State::Type => 4.0,
            State::Snap => 2.14,
            State::Zoom => 0.9,
            State::Helpers => 2.3,
            State::Editing => 1.7,
            State::Reading => 1.7,
            _ => self.ends().unwrap_or(0.5),
        }
    }
}

/// How long who waits looks round before it's still.
const WAITS: f64 = 12.0;

/// A place on the ball, which goes from -1 to 1: y down and z towards you.
type V = [f32; 3];

/// One dot: where it is, how big and how bright.
#[derive(Debug, Clone, Copy, Default)]
struct Dot {
    at: V,
    size: f32,
    light: f32,
}

/// Where each dot is at one moment, by its number.
type Dots<'a> = Box<dyn Fn(usize) -> Dot + 'a>;

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where each dot is, `t` seconds after `state` began.
fn movement<'a>(state: State, form: &'a Form, t: f64) -> Dots<'a> {
    use State::*;
    let t = t.min(state.ends().unwrap_or(f64::MAX));
    match state {
        Idle | Reading | Editing | Helpers | YourYes | Stuck | Done | Finished => {
            Box::new(move |i| ours::movement(state, form, i, t))
        }
        // Slower and slower, so it doesn't stop at once.
        Waiting => orbs::movement(state, form, (t - t * t / (2.0 * WAITS)) * 1000.0),
        _ => orbs::movement(state, form, t * 1000.0),
    }
}

/// How many dots a ball of this width has.
fn many(side: f32) -> usize {
    match side {
        ..32.0 => 64,
        32.0..90.0 => 160,
        _ => 400,
    }
}

/// The same for all balls of a pattern and number.
fn form(pattern: Pattern, n: usize) -> Rc<Form> {
    thread_local!(static FORMS: RefCell<Vec<Rc<Form>>> = const { RefCell::new(Vec::new()) });
    FORMS.with_borrow_mut(|forms| {
        let is_it = |form: &&Rc<Form>| form.pattern == pattern && form.n == n;
        if let Some(form) = forms.iter().find(is_it) {
            return form.clone();
        }
        let new = Rc::new(Form::new(pattern, n));
        forms.push(new.clone());
        new
    })
}

/// A dot as it's drawn: its middle from the ball's corner, its radius and its light.
struct Spot {
    x: f32,
    y: f32,
    r: f32,
    light: f32,
}

/// The dots of a ball `side` wide, each where its `dots` say.
fn spots(dots: impl Iterator<Item = Dot>, n: usize, side: f32) -> Vec<Spot> {
    let middle = side / 2.0;
    let ball = middle * 0.9;
    let big = ball * (4.0 * PI / n as f32).sqrt() * if n < 100 { 0.23 } else { 0.20 };
    let seen = dots.filter(|dot| dot.light > 0.02).map(|dot| {
        // What's nearer is a little larger.
        let near = 1.0 / (1.0 - 0.12 * dot.at[2]);
        let at = |v: f32| middle + v * ball * near * 0.97;
        Spot {
            x: at(dot.at[0]),
            y: at(dot.at[1]),
            r: big * dot.size * near,
            light: dot.light.min(1.0),
        }
    });
    seen.collect()
}

/// The ball of an agent whose dots lie in `pattern`, `side` wide, doing what `state` says; at
/// rest while that isn't known. It moves while it's in sight in a window that's in front, and
/// unless the system asks for less motion; else it's the same dots, still. They're as the text
/// is, and amber where it's stuck.
///
/// It says nothing to who can't see it: what it's in has to.
pub(crate) fn ball(
    id: impl Into<ElementId>,
    pattern: Pattern,
    state: Option<State>,
    side: f32,
    colors: &ThemeColors,
) -> Ball {
    Ball {
        id: id.into(),
        pattern,
        state,
        side,
        still: false,
        color: colors.text,
        trouble: colors.warning,
    }
}

/// See [`ball`].
pub(crate) struct Ball {
    id: ElementId,
    pattern: Pattern,
    state: Option<State>,
    side: f32,
    still: bool,
    color: Hsla,
    trouble: Hsla,
}

impl Ball {
    /// It never moves: it's a picture of the agent, beside what it said.
    pub(crate) fn still(mut self) -> Ball {
        self.still = true;
        self
    }
}

/// What's kept of a ball from one frame to the next.
struct Kept {
    course: Course,
    wake: Wake,
}

impl Element for Ball {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(px(self.side).into(), px(self.side).into()),
            flex_shrink: 0.0,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(id) = id else { return };
        let now = cx.background_executor().now();
        let in_sight = window.content_mask().bounds.intersects(&bounds);
        let pace = match (self.still || cx.reduce_motion(), is_seen(bounds, window)) {
            (true, _) => Pace::Still,
            (false, true) => Pace::Moves,
            (false, false) => Pace::Stops,
        };
        let form = form(self.pattern, many(self.side));
        let (spots, color) = window.with_element_state(id, |kept: Option<Kept>, window| {
            let mut kept = kept.unwrap_or_else(|| Kept {
                course: Course::new(self.state, now),
                wake: Wake::default(),
            });
            match kept.course.go_on(self.state, now, pace) {
                Some(due) if in_sight => kept.wake.at(due, window, cx),
                _ => kept.wake.never(),
            }
            let spots = spots(kept.course.dots(&form), form.n, self.side);
            #[cfg(test)]
            tests::SHOWS.set(Some(kept.course.shows()));
            let much = kept.course.much(State::Stuck);
            let color = self.color.blend(self.trouble.opacity(much));
            ((spots, color), kept)
        });
        paint(&spots, bounds.origin, color, window, cx);
    }
}

const ROUND: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="7"/></svg>"#;

/// How wide [`ROUND`] is kept for the graphics card, in the screen's pixels. A dot takes the
/// next larger one, made smaller to fit, so a dot that grows makes no new ones.
const KEPT: [f32; 7] = [2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0];

/// The dots, each at its place to a part of a pixel, or slow ones would hop.
fn paint(spots: &[Spot], from: Point<Pixels>, color: Hsla, window: &mut Window, cx: &App) {
    let scale = window.scale_factor();
    let name = SharedString::new_static("ball-dot");
    for spot in spots {
        let wide = 2.0 * spot.r * scale * 16.0 / 14.0;
        let kept = KEPT.into_iter().find(|k| *k >= wide).unwrap_or(24.0);
        let bounds = Bounds::new(from, size(px(kept / scale), px(kept / scale)));
        let by = wide / kept;
        // GPUI puts it on whole pixels first; from there to its own middle, whole or not.
        let to = |from: Pixels, at: f32| {
            let first = (f32::from(from) * scale).round() + kept / 2.0;
            (f32::from(from) + at) * scale - by * first
        };
        let moved = TransformationMatrix {
            rotation_scale: [[by, 0.0], [0.0, by]],
            translation: [to(from.x, spot.x), to(from.y, spot.y)],
        };
        let color = color.opacity(spot.light);
        let drawn = window.paint_svg(bounds, name.clone(), Some(ROUND), moved, color, cx);
        if let Err(e) = drawn {
            log::warn!("drawing a dot of an agent's ball: {e:#}");
            return;
        }
    }
}
