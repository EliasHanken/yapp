//! Whether what moves by itself is seen: a ball, or a picture with frames. Nothing is drawn
//! again for what nobody sees.

use std::cell::Cell;

use gpui::{App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId};
use gpui::{LayoutId, Pixels, Position, Style, Window};

thread_local! {
    /// What's being painted now lies under something that covers the window.
    static COVERED: Cell<bool> = const { Cell::new(false) };
}

/// From here on, what's painted is `covered` by a dialog or whatever else lies over the whole
/// window, or it isn't. It takes no room.
pub(crate) fn from_here(covered: bool) -> FromHere {
    FromHere(covered)
}

/// See [`from_here`].
pub(crate) struct FromHere(bool);

/// Whether somebody sees what's painted now at `bounds`, in a window that's in front.
pub(crate) fn is_seen(bounds: Bounds<Pixels>, window: &Window) -> bool {
    // A list also draws a little of what's above and below it.
    let in_sight = window.content_mask().bounds.intersects(&bounds);
    in_sight && window.is_window_active() && !COVERED.get()
}

impl Element for FromHere {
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
        let style = Style {
            position: Position::Absolute,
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
        COVERED.set(self.0);
    }
}
