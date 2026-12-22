//! The shell's toast (`ui::toast`): showing one, letting it go when its time is up,
//! and Undo from its button or ⌘Z.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window,
    div, px,
};

use crate::escape::Layer;
use crate::shell::Shell;
use crate::ui::toast::{self, OnUndo};

/// How far above the window's bottom edge the toast floats: over the composer.
pub(crate) const ABOVE_BOTTOM: f32 = 96.0;

impl Shell {
    /// Show `text`, with Undo running `undo`; it goes on its own.
    pub(crate) fn show_toast(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<Self>>,
        cx: &mut Context<Self>,
    ) {
        self.show_toast_for(text, undo, None, cx);
    }

    /// [`Self::show_toast`], staying `shown_for` when given.
    pub(crate) fn show_toast_for(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<Self>>,
        shown_for: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.toasts.show_for(text, undo, shown_for, Instant::now());
        // Detached on purpose: it only clears this toast if it is still the one showing,
        // and does nothing once the shell is gone.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown.after).await;
            let _ = this.update(cx, |this, cx| {
                if this.toasts.expire(shown.id, Instant::now()) {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Undo what the toast showing offers to undo (its button, or ⌘Z). Not while a
    /// panel or a question covers the toast: ⌘Z there must not undo something you
    /// can't see. When nothing is undone the key goes on to whoever else wants it.
    pub(crate) fn undo_toast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let covered = self.is_open(Layer::Panel, cx) || self.is_open(Layer::Confirm, cx);
        match self.toasts.take_undo(covered) {
            Some(undo) => {
                undo(self, window, cx);
                cx.notify();
            }
            None => cx.propagate(),
        }
    }

    /// The toast showing, centred over the bottom of the window.
    pub(crate) fn render_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, undoable) = self.toasts.showing()?;
        let on_undo = undoable
            .then(|| cx.listener(|this: &mut Self, _, window, cx| this.undo_toast(window, cx)));
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(ABOVE_BOTTOM))
                .flex()
                .justify_center()
                .child(toast::toast(text, on_undo, &self.theme))
                .into_any_element(),
        )
    }
}
