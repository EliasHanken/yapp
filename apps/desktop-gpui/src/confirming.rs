//! The shell shows the confirm dialog (`confirm.rs`) for itself and for the dialogs over
//! it, above everything, and puts focus back where it was once answered.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, Styled as _,
    Subscription, Window, div, px,
};

use crate::confirm::{Answer, ConfirmDialog, Confirmation};
use crate::shell::Shell;

/// A question on screen.
pub(crate) struct Confirming {
    dialog: Entity<ConfirmDialog>,
    confirmation: Confirmation,
    /// What had focus before it opened.
    restore: Option<FocusHandle>,
    _sub: Subscription,
}

impl Shell {
    /// Ask `confirmation`'s question; its action runs only on yes. A question already
    /// open gives way to the new one.
    pub(crate) fn ask(
        &mut self,
        confirmation: Confirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (ask, theme) = (confirmation.ask.clone(), self.theme);
        let dialog = cx.new(|cx| ConfirmDialog::new(ask, theme, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, answer: &Answer, window, cx| {
            this.answered(*answer, window, cx)
        });
        let restore = self
            .confirming
            .as_ref()
            .map_or_else(|| window.focused(cx), |c| c.restore.clone());
        window.focus(&dialog.focus_handle(cx), cx);
        self.confirming = Some(Confirming {
            dialog,
            confirmation,
            restore,
            _sub: sub,
        });
        cx.notify();
    }

    /// Close the question, and on yes do what it asked about.
    pub(crate) fn answered(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirming) = self.confirming.take() else {
            return;
        };
        if let Some(focus) = &confirming.restore {
            window.focus(focus, cx);
        }
        if answer == Answer::Yes {
            (confirming.confirmation.on_yes)(window, cx);
        }
        self.mark_seen_if_watching(cx);
        cx.notify();
    }

    /// The open question over a dimmed app; a click beside it says no.
    pub(crate) fn render_confirm(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirming = self.confirming.as_ref()?;
        Some(
            div()
                .id("confirm-scrim")
                .absolute()
                .inset_0()
                .bg(self.theme.colors.scrim)
                .flex()
                .justify_center()
                .pt(px(160.0))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.answered(Answer::No, window, cx)),
                )
                .child(
                    div()
                        .id("confirm-card")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(confirming.dialog.clone()),
                )
                .into_any_element(),
        )
    }
}
