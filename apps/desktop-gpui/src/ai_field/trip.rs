//! The ball's trip: as you ask an agent in the field, its ball goes from there to the entry that
//! begins in the chat. It's drawn over both, and it's the entry's own ball. The field keeps its
//! small one, for what you ask next.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    InteractiveElement as _, IntoElement, LayoutId, ParentElement as _, Pixels, Point, Styled as _,
    Window, canvas, div, point, px,
};
use yapp_domain::{MessageId, UserId};

use crate::motion::{self, Moving, between};
use crate::shell::Shell;

/// Where the ball of the agent that's asked was last drawn in the field, and whose it is.
pub(super) type Seat = Rc<Cell<Option<(UserId, Bounds<Pixels>)>>>;

/// On its way from the field.
#[derive(Clone, Copy)]
pub(crate) struct Trip {
    from: Bounds<Pixels>,
    way: Moving,
}

impl Trip {
    fn sets_out(from: Bounds<Pixels>, now: Instant) -> Trip {
        let mut way = Moving::share(0.0, now);
        way.go(1.0, motion::BALL, now);
        Trip { from, way }
    }

    pub(crate) fn goes_on(&self, now: Instant) -> bool {
        self.way.moves(now)
    }

    /// The ball, which `draws` makes as large as it's told, on its way to a place `side` wide that
    /// this is put in.
    pub(crate) fn ball(
        self,
        side: f32,
        now: Instant,
        draws: impl FnOnce(f32) -> AnyElement,
    ) -> AnyElement {
        let share = self.way.at(now);
        let wide = between(self.from.size.width.into(), side, share).max(1.0);
        let seen = (share * 8.0).clamp(0.0, 1.0);
        let ball = div().debug_selector(|| "ball-on-its-way".into());
        let ball = ball.size(px(wide)).opacity(seen).child(draws(wide));
        let aloft = Aloft {
            ball: Some(ball.into_any_element()),
            from: self.from.center(),
            half: side / 2.0,
            share,
        };
        let place = div().absolute().top_0().left_0();
        place.child(aloft).into_any_element()
    }
}

/// Notes where the ball of `agent` is, in whose box this is.
pub(super) fn is_here(seat: &Seat, agent: UserId) -> impl IntoElement {
    let seat = seat.clone();
    let here = canvas(move |at, _, _| seat.set(Some((agent, at))), |_, _, _, _| {});
    here.absolute().top_0().left_0().size_full()
}

impl Shell {
    /// The entry of `agent` for `order` is drawn: its ball sets out from the field, once, if that's
    /// where you asked it and both are there to be seen.
    pub(crate) fn ball_sets_out(
        &mut self,
        order: MessageId,
        agent: UserId,
        cx: &App,
    ) -> Option<Trip> {
        let sets_out = self.ai_field.sent.sets_out(order, agent);
        let asked = self.asks_agent().filter(|asked| asked.id == agent)?;
        let (whose, from) = self.ai_field.seat.get()?;
        // It would be drawn over a dialog too.
        let seen = whose == asked.id && !self.window_covered() && !cx.reduce_motion();
        (sets_out && seen).then(|| Trip::sets_out(from, cx.background_executor().now()))
    }
}

struct Aloft {
    ball: Option<AnyElement>,
    from: Point<Pixels>,
    half: f32,
    share: f32,
}

impl Element for Aloft {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
        let ball = self.ball.as_mut().expect("laid out once");
        (ball.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let Some(ball) = self.ball.take() else {
            return;
        };
        window.request_animation_frame();
        let to = bounds.origin + point(px(self.half), px(self.half));
        // Gone under the channel's head when it's scrolled there.
        if to.y < window.content_mask().bounds.top() {
            return;
        }
        let part = |a: Pixels, b: Pixels| px(between(a.into(), b.into(), self.share));
        let middle = point(part(self.from.x, to.x), part(self.from.y, to.y));
        let half = bounds.size.width / 2.0;
        let corner = middle - point(half, half);
        let offset = window.element_offset() + (corner - bounds.origin);
        window.defer_draw(ball, offset, 0, None);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}
