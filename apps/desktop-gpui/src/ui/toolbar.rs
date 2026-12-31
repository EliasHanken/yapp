//! A bar of buttons as one Tab stop: Tab goes to the button the keys were on last, ← and →
//! to the ones beside it, Home and End to the first and last, and Enter or Space presses
//! it. Unlike in a row of [`tabs`], going to a button does nothing yet.
//!
//! The owner keeps a [`Toolbar`], tells it with each draw which buttons there are, and
//! draws each with [`Toolbar::button`] inside [`Toolbar::row`].

use gpui::{Context, Div, FocusHandle, InteractiveElement as _, KeyContext, Stateful, Window};

use crate::ui::tabs;

/// Where a button's own choices open with ↓. The arrows along the bar are the tabs'.
pub const KEY_CONTEXT: &str = "Toolbar";

pub struct Toolbar<B> {
    /// Every button there has been, so one keeps its focus while it's drawn.
    known: Vec<(B, FocusHandle)>,
    /// Those there are now, from the left.
    order: Vec<B>,
    /// Where Tab goes.
    at: Option<B>,
}

impl<B: Copy + PartialEq + 'static> Toolbar<B> {
    pub fn new() -> Self {
        Toolbar {
            known: Vec::new(),
            order: Vec::new(),
            at: None,
        }
    }

    /// `buttons` are drawn now, from the left. If the keys were on one that went away,
    /// they go to `instead`, or else to the first.
    pub fn shows<V>(
        &mut self,
        buttons: Vec<B>,
        instead: B,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        for button in &buttons {
            if self.handle(*button).is_none() {
                self.known.push((*button, cx.focus_handle()));
            }
        }
        let on = self.on(window);
        self.order = buttons;
        let there = |button: &B| self.order.contains(button);
        let next = [
            on,
            on.map(|_| instead),
            self.at,
            self.order.first().copied(),
        ]
        .into_iter()
        .flatten()
        .find(there);
        self.at = next;
        if let (Some(on), Some(next)) = (on, next)
            && on != next
            && let Some(focus) = self.handle(next).cloned()
        {
            // Once this draw is over, so the next one shows where they are.
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
    }

    fn handle(&self, button: B) -> Option<&FocusHandle> {
        let mut known = self.known.iter();
        known.find(|(b, _)| *b == button).map(|(_, focus)| focus)
    }

    /// The button the keys are on.
    pub(crate) fn on(&self, window: &Window) -> Option<B> {
        let mut known = self.known.iter();
        known.find(|(_, f)| f.is_focused(window)).map(|(b, _)| *b)
    }

    /// The keys go to `button`, as Tab does.
    #[cfg(test)]
    pub(crate) fn focus<V>(&self, button: B, window: &mut Window, cx: &mut Context<V>) {
        if let Some(focus) = self.handle(button).cloned() {
            window.focus(&focus, cx);
        }
    }

    /// `el` as the bar.
    pub fn row<V: 'static>(
        el: Stateful<Div>,
        slot: fn(&mut V) -> &mut Toolbar<B>,
        cx: &mut Context<V>,
    ) -> Stateful<Div> {
        el.on_action(cx.listener(move |this, _: &tabs::Before, window, cx| {
            slot(this).go(|i, _| i.saturating_sub(1), window, cx)
        }))
        .on_action(cx.listener(move |this, _: &tabs::After, window, cx| {
            slot(this).go(|i, last| (i + 1).min(last), window, cx)
        }))
        .on_action(
            cx.listener(move |this, _: &tabs::First, window, cx| {
                slot(this).go(|_, _| 0, window, cx)
            }),
        )
        .on_action(cx.listener(move |this, _: &tabs::Last, window, cx| {
            slot(this).go(|_, last| last, window, cx)
        }))
    }

    /// `el` as `button`, which [`Self::shows`] was told of. The bar's keys are its buttons'
    /// alone: what opens from one, inside the bar, has its own.
    pub fn button(&self, button: B, el: Stateful<Div>) -> Stateful<Div> {
        let mut place = KeyContext::default();
        place.add(tabs::KEY_CONTEXT);
        place.add(KEY_CONTEXT);
        let el = el.key_context(place);
        match self.handle(button) {
            Some(focus) => el.track_focus(&focus.clone().tab_stop(self.at == Some(button))),
            None => el,
        }
    }

    /// From the focused button, the `i`th of those up to `last`, to another. Nothing while
    /// the keys are on something else in the bar.
    fn go<V: 'static>(
        &mut self,
        to: impl Fn(usize, usize) -> usize,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let on = self.on(window);
        let Some(i) = self.order.iter().position(|b| Some(*b) == on) else {
            return cx.propagate();
        };
        let next = self.order[to(i, self.order.len() - 1)];
        self.at = Some(next);
        if let Some(focus) = self.handle(next).cloned() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
}

impl<B: Copy + PartialEq + 'static> Default for Toolbar<B> {
    fn default() -> Self {
        Self::new()
    }
}
