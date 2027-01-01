//! What gets higher or lower softly as what's in it does: the message field with each new line
//! of text, and the line under it as it comes and goes. What's in it keeps its place at the top
//! and is there at once; only how much of it shows is on its way.

use std::cell::Cell;
use std::rc::Rc;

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

/// How wide it was drawn last, and how high it is.
type Kept = Rc<Cell<Option<(Pixels, Moving)>>>;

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
        let Some((width, mut height)) = kept.get() else {
            return (self.child.request_layout(window, cx), (kept, false));
        };
        let now = cx.background_executor().now();
        let goal: f32 = wants(&mut self.child, width, window, cx).into();
        let far = goal - height.goal();
        if far.abs() > 0.5 {
            match cx.reduce_motion() {
                true => height.stand(goal, now),
                false => height.go(goal, trip(far), now),
            }
            kept.set(Some((width, height)));
        }
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = px(height.at(now).max(0.0)).into();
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
        if !*by_itself {
            let height = Moving::points(bounds.size.height.into(), now);
            kept.set(Some((bounds.size.width, height)));
            self.child.prepaint(window, cx);
            return;
        }
        if let Some((width, mut height)) = kept.get()
            && width != bounds.size.width
        {
            // Another width isn't another line: it's that high at once, from the next frame.
            let wants = wants(&mut self.child, bounds.size.width, window, cx);
            height.stand(wants.into(), now);
            kept.set(Some((bounds.size.width, height)));
            window.request_animation_frame();
        }
        let moves = kept.get().is_some_and(|(_, height)| height.moves(now));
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
        let moves = kept.get().is_some_and(|(_, height)| height.moves(now));
        let mask = moves.then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}
