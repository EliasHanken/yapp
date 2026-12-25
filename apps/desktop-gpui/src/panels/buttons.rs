//! Where a page's buttons are, for a press with the mouse: whether its button moved meanwhile,
//! and whether it came under a pointer that nobody moved.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Bounds, IntoElement, Pixels, Point, ScrollHandle, Styled as _, canvas};
use yapp_client_core::interactions::WidgetButton;

/// A button that came under a still pointer isn't pressed for this long: what you were about
/// to press was the one before.
const TOO_SOON: Duration = Duration::from_millis(300);
/// A pointer that moved less than this was held still.
const HELD_STILL: f64 = 6.0;

/// Which button of a page: the row it's on, if on one, and what it does.
#[derive(Clone, PartialEq, Eq)]
struct Which {
    row: Option<String>,
    custom_id: String,
}

impl Which {
    fn of(button: &WidgetButton) -> Self {
        Which {
            row: button.row.clone(),
            custom_id: button.custom_id.clone(),
        }
    }
}

/// Everything here is as if the page wasn't scrolled: scrolling is your own doing.
#[derive(Default)]
struct Drawn {
    now: Vec<(Which, Bounds<Pixels>)>,
    before: Vec<(Which, Bounds<Pixels>)>,
    /// The last that came under the pointer by itself: its row, where the pointer was, and
    /// when.
    came: Option<(Option<String>, Point<Pixels>, Instant)>,
}

#[derive(Clone, Default)]
pub(crate) struct Buttons(Rc<RefCell<Drawn>>);

/// Whether a pointer that was at `a` and is at `b` was held still between.
pub(super) fn held_still(a: Point<Pixels>, b: Point<Pixels>) -> bool {
    (a - b).magnitude() <= HELD_STILL
}

impl Buttons {
    /// Call before the page is drawn.
    pub(super) fn begin(&self) {
        let mut drawn = self.0.borrow_mut();
        drawn.before = std::mem::take(&mut drawn.now);
    }

    /// A child of `button` that finds out where that is. The button must be `relative`.
    pub(crate) fn mark(
        &self,
        button: &WidgetButton,
        scroll: &ScrollHandle,
    ) -> impl IntoElement + use<> {
        let (drawn, which, scroll) = (self.0.clone(), Which::of(button), scroll.clone());
        let find = move |mut at: Bounds<Pixels>, window: &mut gpui::Window, cx: &mut gpui::App| {
            at.origin -= scroll.offset();
            let pointer = window.mouse_position() - scroll.offset();
            let now = cx.background_executor().now();
            drawn.borrow_mut().is_at(which, at, pointer, now);
        };
        canvas(find, |_, _, _, _| {}).absolute().inset_0()
    }

    /// Where `button` is now, if it's still there.
    pub(super) fn place(&self, button: &WidgetButton) -> Option<Bounds<Pixels>> {
        let (drawn, which) = (self.0.borrow(), Which::of(button));
        let mut there = drawn.now.iter().filter(|(other, _)| *other == which);
        there.next().map(|(_, at)| *at)
    }

    /// Whether `button` came under the `pointer` by itself a moment before `now`.
    pub(super) fn too_soon(
        &self,
        button: &WidgetButton,
        pointer: Point<Pixels>,
        now: Instant,
    ) -> bool {
        self.0
            .borrow()
            .came
            .as_ref()
            .is_some_and(|(row, at, came)| {
                *row == button.row
                    && held_still(*at, pointer)
                    && now.saturating_duration_since(*came) < TOO_SOON
            })
    }
}

impl Drawn {
    fn is_at(&mut self, which: Which, at: Bounds<Pixels>, pointer: Point<Pixels>, now: Instant) {
        if at.contains(&pointer) {
            let mut before = self.before.iter().filter(|(_, at)| at.contains(&pointer));
            // The same row's button may do something else now, as after your own press.
            if before
                .next()
                .is_none_or(|(before, _)| before.row != which.row)
            {
                self.came = Some((which.row.clone(), pointer, now));
            }
        }
        self.now.push((which, at));
    }
}
