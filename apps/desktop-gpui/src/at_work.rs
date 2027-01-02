//! An agent at work, as one piece that stands in its message and on the page of its job: a line on
//! top that says what goes on now, and the steps below it, each born from the agent's ball, joined by
//! lines and gathered once they're old; then what came of it, as one card.
//!
//! It's given plain values ([`Says`]) and a width, and draws itself. It knows neither the channel
//! nor the server: only what it's told is shown, and what it isn't told has no place kept for it.
//! [`Work`] is what's kept of it from one frame to the next.

mod card;
mod sheet;
mod springs;
mod steps;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    IntoElement as _, LayoutId, ParentElement as _, Pixels, RenderImage, SharedString, Style,
    Styled as _, Window, div, px, relative, size,
};

use crate::ball::Pattern;
use crate::in_sight::is_seen;
use crate::theme::Theme;
use crate::wake::Wake;
pub(crate) use steps::Work;

/// How a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stands {
    /// It was asked, and hasn't taken it up yet.
    Sent,
    Going,
    /// It needs a yes, and all of it waits.
    Waits,
    /// It goes on as far as anybody knows, but nothing was heard of it.
    Quiet,
    Done,
    /// Over, and not done. In trouble if nobody wanted that.
    Ended {
        trouble: bool,
    },
}

impl Stands {
    fn is_over(self) -> bool {
        matches!(self, Stands::Done | Stands::Ended { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Is {
    Going,
    Done,
    /// It didn't work.
    Failed,
    /// The job ended, and it was at this one.
    Stopped,
}

/// A step that was begun. Those that are still to come aren't shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    /// The same for the same step, wherever it is in the plan.
    pub key: String,
    pub name: String,
    pub is: Is,
    /// Which helper does it. Nothing if the agent does.
    pub by: Option<u32>,
    /// How far it is, and of how many if that's known.
    pub count: Option<(u32, Option<u32>)>,
    /// The step that failed and that it's done for: it goes on from where that one did, past it.
    pub round: Option<String>,
}

/// The question that it waits with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Question {
    pub asks: String,
    /// Where it's answered.
    pub place: Option<String>,
}

/// A picture of something that was made.
#[derive(Clone)]
pub(crate) struct Picture {
    pub image: Arc<RenderImage>,
    /// Another picture of the same page has another.
    pub id: u128,
}

/// What came of it so far.
#[derive(Clone)]
pub(crate) struct Made {
    pub name: String,
    /// What one sees there.
    pub says: Option<String>,
    /// Nothing until it's here.
    pub picture: Option<Picture>,
    /// What else came of it, in words.
    pub more: Option<String>,
}

/// All that's said of a job at one moment.
#[derive(Clone)]
pub(crate) struct Says {
    pub stands: Stands,
    /// The large line, and the number it begins with, if it counts.
    pub head: (Option<u32>, String),
    /// What the agent is called.
    pub agent: String,
    /// How the dots of its helpers' ball lie.
    pub helpers: Pattern,
    /// Under the large line: which job, and who asked.
    pub who: String,
    /// The job has a page of its own to go to.
    pub has_page: bool,
    /// How many steps are done, and how many there are.
    pub far: Option<(u32, u32)>,
    pub steps: Vec<Step>,
    pub question: Option<Question>,
    pub made: Option<Made>,
    /// Once it's over: how long it took, and how many steps.
    pub foot: String,
    /// What came of it, in the agent's words.
    pub sentence: Option<String>,
    pub not_checked: Option<String>,
}

/// What can be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    /// To the job's own page.
    Job,
    /// The steps that are done, or only the last ones again.
    Steps,
    /// What was made.
    Made,
}

pub(crate) type OnPress = Rc<dyn Fn(Press, &mut Window, &mut App)>;

/// Where the agent's ball is, from the work's corner: its middle, and how far it goes from there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ball {
    pub middle: [f32; 2],
    pub half: f32,
}

/// The work as an element, as wide as there's room.
pub(crate) struct AtWork {
    pub id: SharedString,
    pub work: Rc<RefCell<Work>>,
    pub ball: Ball,
    /// What's behind it.
    pub ground: Hsla,
    pub theme: Theme,
    pub on_press: OnPress,
}

impl Element for AtWork {
    type RequestLayoutState = ();
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone().into())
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
            size: size(relative(1.0).into(), gpui::Length::Auto),
            ..Style::default()
        };
        let work = self.work.clone();
        let less = cx.reduce_motion();
        let layout = window.request_measured_layout(style, move |known, room, window, cx| {
            let mut work = work.borrow_mut();
            let width = match (known.width, room.width) {
                (Some(width), _) | (None, gpui::AvailableSpace::Definite(width)) => width.into(),
                _ => work.width(),
            };
            let at = springs::Moment {
                now: cx.background_executor().now(),
                less,
            };
            work.goes_on(width, at, window);
            size(px(width), px(work.high()))
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut out = sheet::Out::new(self.theme, self.ground);
        let mut work = self.work.borrow_mut();
        work.draw(&mut out, self.ball, &self.on_press);
        #[cfg(test)]
        tests::DRAWN.with_borrow_mut(|drawn| drawn.push(std::mem::take(&mut out.marks)));
        let all = div().relative().size_full().children(out.things);
        let mut all = all.into_any_element();
        all.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
        all
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        all: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        all.paint(window, cx);
        let Some(id) = id else { return };
        let due = is_seen(bounds, window)
            .then(|| self.work.borrow().due(cx.background_executor().now()))
            .flatten();
        window.with_element_state(id, |wake: Option<Wake>, window| {
            let mut wake = wake.unwrap_or_default();
            match due {
                Some(due) => wake.at(due, window, cx),
                None => wake.never(),
            }
            ((), wake)
        });
    }
}
