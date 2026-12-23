//! What opens low on a settings page is brought into view, all of it that fits: a form
//! whose button is under the edge looks like one that has none.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, IntoElement, Pixels, ScrollHandle, Styled as _, canvas, point, px};

/// What's kept between it and the page's edge.
const FROM_EDGE: Pixels = px(20.0);

/// One place on a page, brought into view when it's next drawn after [`Self::ask`].
pub(super) struct InView {
    /// The page it's on, by how that scrolls.
    page: ScrollHandle,
    asked: Rc<Cell<bool>>,
}

impl InView {
    pub(super) fn on(page: ScrollHandle) -> InView {
        InView {
            page,
            asked: Rc::default(),
        }
    }

    pub(super) fn ask(&self) {
        self.asked.set(true);
    }

    /// Put this in what's to be seen, which is `relative`: it fills it.
    pub(super) fn spot(&self) -> impl IntoElement + use<> {
        let (page, asked) = (self.page.clone(), self.asked.clone());
        canvas(
            move |at, window, cx| {
                let down = match asked.take() {
                    true => further_down(at, page.bounds()),
                    false => return,
                };
                if down == px(0.0) {
                    return;
                }
                let offset = page.offset();
                page.set_offset(point(offset.x, offset.y - down));
                let window = window.window_handle();
                cx.defer(move |cx| {
                    // The window may have closed.
                    let _ = window.update(cx, |_, window, _| window.refresh());
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// How much further down a page showing `shown` goes so that `at` is in view. One that's
/// higher than the page starts at its top.
fn further_down(at: Bounds<Pixels>, shown: Bounds<Pixels>) -> Pixels {
    let to_top = at.top() - shown.top() - FROM_EDGE;
    let to_bottom = at.bottom() - shown.bottom() + FROM_EDGE;
    to_top.min(to_bottom.max(px(0.0)))
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, px, size};

    use super::further_down;

    #[test]
    fn a_page_goes_only_as_far_as_it_has_to() {
        let span = |top: f32, bottom: f32| {
            Bounds::new(point(px(0.0), px(top)), size(px(100.0), px(bottom - top)))
        };
        let shown = span(100.0, 600.0);
        for (top, bottom, down, why) in [
            (200.0, 400.0, 0.0, "it's in view"),
            (500.0, 700.0, 120.0, "its end is under the edge"),
            (50.0, 150.0, -70.0, "its start is over the edge"),
            (300.0, 1000.0, 180.0, "it's higher than the page"),
        ] {
            assert_eq!(further_down(span(top, bottom), shown), px(down), "{why}");
        }
    }
}
