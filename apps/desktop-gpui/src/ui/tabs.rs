//! A row of choices as one Tab stop: tabs, or a set of which one is on. ← and → go to the
//! next, Home and End to the first and last, and what's gone to is chosen at once. The row
//! has the focus, and tells screen readers which choice it's on.
//!
//! The owner keeps [`Tabs`], gives the row and each choice their roles, and says what is
//! chosen. A click on a choice leaves the keys where they were. The keys are a grid's
//! ([`super::grid`]); ↑ and ↓ are left to what's around the row.

use std::rc::Rc;

use gpui::{
    App, FocusHandle, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use super::grid::{First, KEY_CONTEXT, Last, Left, Right};
use crate::theme::Theme;
use crate::ui::focus::keeps_focus;

pub struct Tabs {
    focus: FocusHandle,
}

impl Tabs {
    pub fn new(cx: &mut App) -> Self {
        Tabs {
            focus: cx.focus_handle(),
        }
    }

    /// `el` as the row, on choice `at` of `count`. `go` is told which to choose.
    pub fn row(
        &self,
        el: Stateful<gpui::Div>,
        at: usize,
        count: usize,
        window: &Window,
        go: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Stateful<gpui::Div> {
        let el = keeps_focus(el).track_focus(&self.focus.clone().tab_stop(count > 0));
        if !self.focus.is_focused(window) {
            return el;
        }
        let go = Rc::new(go);
        let last = count.saturating_sub(1);
        let to = |i: usize| {
            let go = go.clone();
            move |window: &mut Window, cx: &mut App| {
                if i != at {
                    go(i, window, cx)
                }
            }
        };
        let (left, right) = (to(at.saturating_sub(1)), to((at + 1).min(last)));
        let (home, end) = (to(0), to(last));
        el.key_context(KEY_CONTEXT)
            .on_action(move |_: &Left, window, cx| left(window, cx))
            .on_action(move |_: &Right, window, cx| right(window, cx))
            .on_action(move |_: &First, window, cx| home(window, cx))
            .on_action(move |_: &Last, window, cx| end(window, cx))
    }

    /// `el` as one of the choices, `chosen` or not: with a ring while the keys are on it.
    pub fn choice(
        &self,
        el: Stateful<gpui::Div>,
        chosen: bool,
        window: &Window,
        t: &Theme,
    ) -> Stateful<gpui::Div> {
        let lit = chosen && self.focus.is_focused(window);
        keeps_focus(el).aria_selected(chosen).when(lit, |d| {
            let ring = div().absolute().inset_0().rounded(px(t.radius.sm));
            d.aria_active_descendant()
                .child(ring.border_1().border_color(t.colors.focus_ring))
        })
    }
}
