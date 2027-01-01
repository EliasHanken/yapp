//! What gets higher or lower softly as what's in it does: the message field with each new line
//! of text, and the line under it as it comes and goes. What's in it keeps its place at the top
//! and is there at once; only how much of it shows is on its way.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement as _, LayoutId, ParentElement as _, Pixels, SharedString,
    Style, Styled as _, Window, div, px, relative, size,
};

use crate::motion::{Moving, trip};

/// `child`, whose height changes softly. Kept by `id` from one frame to the next.
pub(crate) fn soft_height(id: impl Into<SharedString>, child: AnyElement) -> SoftHeight {
    SoftHeight {
        id: ElementId::Name(id.into()),
        // By itself it would only be as wide as it must.
        child: div().w_full().child(child).into_any_element(),
    }
}

pub(crate) struct SoftHeight {
    id: ElementId,
    child: AnyElement,
}

/// How it was drawn last.
#[derive(Clone, Copy)]
pub(crate) struct Drawn {
    wide: Pixels,
    height: Moving,
    /// How wide the window was.
    window: Pixels,
}

type Kept = Rc<Cell<Option<Drawn>>>;

/// It goes on to `goal`, or is that high at once.
fn goes(height: &mut Moving, goal: f32, at_once: bool, now: Instant) {
    let far = goal - height.goal();
    match at_once {
        true => height.stand(goal, now),
        false if far.abs() > 0.5 => height.go(goal, trip(far), now),
        false => {}
    }
}

/// The height that what's in it wants within `width`.
fn wants(child: &mut AnyElement, width: Pixels, window: &mut Window, cx: &mut App) -> Pixels {
    let room = size(AvailableSpace::Definite(width), AvailableSpace::MinContent);
    child.layout_as_root(room, window, cx).height
}

impl Element for SoftHeight {
    /// What's kept, and whether what's in it is laid out by itself.
    type RequestLayoutState = (Kept, bool);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let id = id.expect("it has an id");
        let kept: Kept = window.with_element_state(id, |kept: Option<Kept>, _| {
            let kept = kept.unwrap_or_default();
            (kept.clone(), kept)
        });
        // Nobody knows how wide it is until it was drawn once.
        let Some(mut drawn) = kept.get() else {
            return (self.child.request_layout(window, cx), (kept, false));
        };
        let now = cx.background_executor().now();
        let goal: f32 = wants(&mut self.child, drawn.wide, window, cx).into();
        if (goal - drawn.height.goal()).abs() > 0.5 {
            goes(&mut drawn.height, goal, cx.reduce_motion(), now);
            kept.set(Some(drawn));
        }
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = px(drawn.height.at(now).max(0.0)).into();
        style.flex_shrink = 0.0;
        (window.request_layout(style, [], cx), (kept, true))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (kept, by_itself): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = cx.background_executor().now();
        let (wide, whole) = (bounds.size.width, window.viewport_size().width);
        if !*by_itself {
            kept.set(Some(Drawn {
                wide,
                height: Moving::points(bounds.size.height.into(), now),
                window: whole,
            }));
            self.child.prepaint(window, cx);
            return;
        }
        if let Some(mut drawn) = kept.get()
            && drawn.wide != wide
        {
            // Another window isn't another line: it's that high at once, from the next frame.
            // What gives it another width within the window moves, and it goes along.
            let goal = wants(&mut self.child, wide, window, cx).into();
            let at_once = cx.reduce_motion() || drawn.window != whole;
            goes(&mut drawn.height, goal, at_once, now);
            (drawn.wide, drawn.window) = (wide, whole);
            kept.set(Some(drawn));
            window.request_animation_frame();
        }
        let moves = kept.get().is_some_and(|drawn| drawn.height.moves(now));
        if moves {
            window.request_animation_frame();
        }
        let mask = moves.then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| {
            self.child.prepaint_at(bounds.origin, window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (kept, _): &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = cx.background_executor().now();
        let moves = kept.get().is_some_and(|drawn| drawn.height.moves(now));
        let mask = moves.then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}
