//! A row of choices as one Tab stop: tabs, or a set of which one is on. ← and → go to the
//! next, Home and End to the first and last, and what's gone to is chosen at once. The row
//! has the focus, and tells screen readers which choice it's on.
//!
//! The owner keeps [`Tabs`], gives the row its role, and says what is chosen. A click on a
//! choice leaves the keys where they were. ↑ and ↓ are left to what's around the row.

use std::rc::Rc;

use gpui::{
    App, FocusHandle, InteractiveElement as _, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::keeps_focus;

/// Its own, not a grid's: what a grid's other keys do is done to one of its cells.
pub const KEY_CONTEXT: &str = "Tabs";

actions!(yapp_tabs, [Before, After, First, Last]);

pub struct Tabs {
    focus: FocusHandle,
}

impl Tabs {
    pub fn new(cx: &mut App) -> Self {
        Tabs {
            focus: cx.focus_handle(),
        }
    }

    pub fn has_keys(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// Give it the keys.
    pub fn enter(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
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
        if !self.has_keys(window) {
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
        let (before, after) = (to(at.saturating_sub(1)), to((at + 1).min(last)));
        let (first, last) = (to(0), to(last));
        el.key_context(KEY_CONTEXT)
            .on_action(move |_: &Before, window, cx| before(window, cx))
            .on_action(move |_: &After, window, cx| after(window, cx))
            .on_action(move |_: &First, window, cx| first(window, cx))
            .on_action(move |_: &Last, window, cx| last(window, cx))
    }

    /// `el` as one of a row of tabs, `chosen` or not.
    pub fn tab(
        &self,
        el: Stateful<gpui::Div>,
        chosen: bool,
        window: &Window,
        t: &Theme,
    ) -> Stateful<gpui::Div> {
        let el = el.role(Role::Tab).aria_selected(chosen);
        self.choice(el, chosen, window, t)
    }

    /// `el` as one of a group of which one is on, `chosen` or not.
    pub fn radio(
        &self,
        el: Stateful<gpui::Div>,
        chosen: bool,
        window: &Window,
        t: &Theme,
    ) -> Stateful<gpui::Div> {
        let el = el.role(Role::RadioButton).aria_toggled(chosen.into());
        self.choice(el, chosen, window, t)
    }

    /// With a ring while the keys are on it.
    fn choice(
        &self,
        el: Stateful<gpui::Div>,
        chosen: bool,
        window: &Window,
        t: &Theme,
    ) -> Stateful<gpui::Div> {
        let lit = chosen && self.focus.is_focused(window);
        keeps_focus(el).when(lit, |d| {
            let ring = div().absolute().inset_0().rounded(px(t.radius.sm));
            d.aria_active_descendant()
                .child(ring.border_1().border_color(t.colors.focus_ring))
        })
    }
}
