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
    pub(crate) dialog: Entity<ConfirmDialog>,
    confirmation: Confirmation,
    /// What had focus before it opened.
    restore: Option<FocusHandle>,
    /// It's about something on the full page (`full_page.rs`), and goes with that.
    pub(crate) on_full_page: bool,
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
        self.card_gives_way(window, cx);
        let (ask, theme) = (confirmation.ask.clone(), self.theme);
        let other = confirmation.other.as_ref().map(|(label, _)| *label);
        let (no, stay) = (confirmation.no, confirmation.stay);
        let dialog = cx.new(|cx| {
            let dialog = ConfirmDialog::new(ask, theme, cx);
            dialog.or(other).or_not(no, stay)
        });
        let sub = cx.subscribe_in(&dialog, window, |this, _, answer: &Answer, window, cx| {
            this.answered(*answer, window, cx)
        });
        let restore = self
            .confirming
            .as_ref()
            .map_or_else(|| self.keys_to_give_back(window, cx), |c| c.restore.clone());
        window.focus(&dialog.focus_handle(cx), cx);
        self.confirming = Some(Confirming {
            dialog,
            confirmation,
            restore,
            on_full_page: false,
            _sub: sub,
        });
        cx.notify();
    }

    /// [`Self::ask`] something about what's on the full page.
    pub(crate) fn ask_on_full_page(
        &mut self,
        confirmation: Confirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(confirmation, window, cx);
        if let Some(confirming) = &mut self.confirming {
            confirming.on_full_page = true;
        }
    }

    /// Close the question, and do what was answered.
    pub(crate) fn answered(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirming) = self.confirming.take() else {
            return;
        };
        if let Some(focus) = &confirming.restore {
            window.focus(focus, cx);
        }
        let Confirmation { on_yes, other, .. } = confirming.confirmation;
        let run = match answer {
            Answer::Yes => Some(on_yes),
            Answer::Other => other.map(|(_, run)| run),
            Answer::No => None,
        };
        // Afterwards: it may change the shell, which is being changed now.
        if let Some(run) = run {
            window.defer(cx, move |window, cx| run(window, cx));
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

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::confirm::asks;
    use crate::form::testing::offline_client;

    #[gpui::test]
    fn a_question_the_shell_asks_itself_does_what_was_answered(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        for other in [false, true] {
            cx.update(|window, cx| {
                shell.update(cx, |s, cx| {
                    let ask = asks::end_room("adas-room", 0);
                    let mut confirmation = Confirmation::new(ask, cx, |s: &mut Shell, _, cx| {
                        s.show_toast("Yes", None, cx)
                    });
                    if other {
                        confirmation = confirmation.or("Go", cx, |s: &mut Shell, _, cx| {
                            s.show_toast("Other", None, cx)
                        });
                    }
                    s.ask(confirmation, window, cx)
                })
            });
            cx.simulate_keystrokes("enter");
            let said = cx.update(|_, cx| shell.read(cx).toasts.showing().map(|(t, _)| t));
            assert_eq!(said.as_deref(), Some(if other { "Other" } else { "Yes" }));
        }
    }
}
