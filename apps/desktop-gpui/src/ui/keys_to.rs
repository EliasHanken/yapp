//! Where the keys go once a page is drawn anew: what had them went with the old one. The page
//! says where as it changes; the place itself may only be there in the next draw, so
//! [`hand`] looks for it then.

use gpui::{App, FocusHandle, Window};

/// Where on a page: at `P`, one of its own places, or on the page itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeysTo<P> {
    place: Option<P>,
    /// Only if they're in the page: what had them went by itself, and you may be typing
    /// somewhere else.
    if_there: bool,
}

impl<P> KeysTo<P> {
    pub(crate) fn page() -> Self {
        KeysTo {
            place: None,
            if_there: false,
        }
    }

    pub(crate) fn place(place: P) -> Self {
        KeysTo {
            place: Some(place),
            if_there: false,
        }
    }

    /// There only if they're in the page.
    pub(crate) fn if_there(self) -> Self {
        KeysTo {
            if_there: true,
            ..self
        }
    }
}

/// Give the keys to `to`, which `find` finds on `page`; to the page if it isn't there.
pub(crate) fn hand<P>(
    to: KeysTo<P>,
    page: &FocusHandle,
    find: impl FnOnce(P) -> Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    if to.if_there && !page.contains_focused(window, cx) {
        return;
    }
    let found = to.place.and_then(find);
    window.focus(found.as_ref().unwrap_or(page), cx);
}
