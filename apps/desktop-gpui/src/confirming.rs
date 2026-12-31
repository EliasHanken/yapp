//! The shell shows the confirm dialog (`confirm.rs`) for itself and for the dialogs over
//! it, above everything, and puts focus back where it was once answered.

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, ScrollHandle,
    Styled as _, Subscription, Window, div, px,
};

use crate::confirm::{Answer, ConfirmDialog, Confirmation};
use crate::password_sheet::{Over, PasswordSheet};
use crate::shell::Shell;
use crate::ui::in_view;
use crate::ui::scrollbar::Scrolls as _;

/// A question on screen.
pub(crate) struct Confirming {
    card: Card,
    confirmation: Confirmation,
    /// What had focus before it opened.
    restore: Option<FocusHandle>,
    _sub: Subscription,
}

enum Card {
    Question(Entity<ConfirmDialog>),
    /// It takes your password.
    Password(Entity<PasswordSheet>, ScrollHandle),
}

#[cfg(test)]
impl Confirming {
    pub(crate) fn asks(&self) -> &crate::confirm::Ask {
        &self.confirmation.ask
    }
}

#[cfg(test)]
impl Shell {
    /// The open sheet that takes your password.
    pub(crate) fn sheet_for_tests(&self) -> &Entity<PasswordSheet> {
        match self.confirming.as_ref().map(|c| &c.card) {
            Some(Card::Password(sheet, _)) => sheet,
            _ => panic!("no sheet is open"),
        }
    }
}

/// How far down a question is.
const TOP: f32 = 160.0;
/// The least room over a sheet, and about how high one is.
const LEAST_TOP: f32 = 16.0;
const SHEET: f32 = 360.0;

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
        let (card, focus, sub) = match confirmation.on_password.clone() {
            Some(on_password) => {
                let (rt, client) = (self.rt.clone(), self.client.clone());
                let sheet = cx.new(|cx| {
                    PasswordSheet::new(ask, on_password, (&rt, &client), theme, window, cx)
                });
                let sub = cx.subscribe_in(&sheet, window, |this, _, _: &Over, window, cx| {
                    this.answered(Answer::No, window, cx)
                });
                let focus = sheet.focus_handle(cx);
                (Card::Password(sheet, ScrollHandle::new()), focus, sub)
            }
            None => {
                let other = confirmation.other.as_ref().map(|(label, _)| *label);
                let (no, stay) = (confirmation.no, confirmation.stay);
                let harmless = confirmation.harmless;
                let dialog = cx.new(|cx| {
                    let dialog = ConfirmDialog::new(ask, theme, cx);
                    (dialog.or(other).or_not(no, stay)).harmless(harmless)
                });
                let sub =
                    cx.subscribe_in(&dialog, window, |this, _, answer: &Answer, window, cx| {
                        this.answered(*answer, window, cx)
                    });
                let focus = dialog.focus_handle(cx);
                (Card::Question(dialog), focus, sub)
            }
        };
        let restore = self
            .confirming
            .as_ref()
            .map_or_else(|| self.keys_to_give_back(window, cx), |c| c.restore.clone());
        window.focus(&focus, cx);
        self.confirming = Some(Confirming {
            card,
            confirmation,
            restore,
            _sub: sub,
        });
        cx.notify();
    }

    /// The open question goes along with the app's look.
    pub(crate) fn retheme_question(&self, cx: &mut Context<Self>) {
        let theme = self.theme;
        match self.confirming.as_ref().map(|c| &c.card) {
            Some(Card::Question(dialog)) => dialog.update(cx, |d, cx| d.set_theme(theme, cx)),
            Some(Card::Password(sheet, _)) => sheet.update(cx, |s, cx| s.set_theme(theme, cx)),
            None => {}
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
    pub(crate) fn render_confirm(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let confirming = self.confirming.as_ref()?;
        let color = self.theme.colors.scrim;
        let no = cx.listener(|this, _, window, cx| this.answered(Answer::No, window, cx));
        let scrim = move |area: Div| {
            area.id("confirm-scrim")
                .absolute()
                .inset_0()
                .bg(color)
                .flex()
                .occlude()
                .on_mouse_down(MouseButton::Left, no)
        };
        let card = div()
            .id("confirm-card")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(match &confirming.card {
            Card::Question(dialog) => scrim(div())
                .flex_col()
                .items_center()
                // Lower down where there's room; in a low window its buttons come first.
                .child(div().h(px(TOP)).flex_shrink(1.0))
                .child(card.flex_shrink_0().child(dialog.clone()))
                .into_any_element(),
            Card::Password(sheet, scroll) => {
                let spare = (window.viewport_size().height - px(SHEET)) / 2.0;
                // In a low window it scrolls, and follows the keys.
                scrim(div().on_children_prepainted(in_view::follow(scroll)))
                    .justify_center()
                    .items_start()
                    .pt(spare.clamp(px(LEAST_TOP), px(TOP)))
                    .pb(px(LEAST_TOP))
                    .child(card.child(sheet.clone()))
                    .scrolls_with(scroll, &self.theme)
                    .into_any_element()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::confirm::asks;
    use crate::form::testing::{ClosesWindow, offline_client};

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
    /// The longest question about a person, with the longest names, in the smallest window.
    #[gpui::test]
    fn the_question_before_a_ban_fits_in_the_smallest_window(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let _closes = ClosesWindow::of(cx);
        let window = gpui::size(px(crate::NARROWEST_WINDOW), px(400.0));
        cx.simulate_resize(window);
        let ask = asks::ban(&"Wm".repeat(16), &"Wm".repeat(32));
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                let confirmation = Confirmation::new(ask, cx, |_: &mut Shell, _, _| {});
                s.ask(confirmation, window, cx)
            })
        });
        cx.run_until_parked();
        let yes = cx.debug_bounds("confirm-yes").expect("its button");
        assert!(yes.bottom() <= window.height, "{yes:?}");
        assert!(yes.right() <= window.width, "{yes:?}");
    }
}
