//! Asking before something that can't be undone (#143): one dialog for every removal,
//! ban, block, revoke, sign-out and delete. It names the person or thing, says what
//! happens, and puts the action in red; Enter says yes, Escape no.
//!
//! The shell shows it, above everything else: a view that wants to ask hands it a
//! [`Confirmation`] (the question and what to do on yes).

use std::rc::Rc;

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div, px,
};

use crate::form;
use crate::theme::Theme;
use crate::ui::button;

pub mod asks;

actions!(yapp_confirm, [Yes, No]);

const KEY_CONTEXT: &str = "ConfirmDialog";

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("enter", Yes, context),
        KeyBinding::new("escape", No, context),
    ]);
}

/// What to ask: a question that names the person or thing, what happens on yes, and
/// the action's button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub title: String,
    pub detail: String,
    pub action: &'static str,
}

/// What runs on yes.
pub type OnYes = Rc<dyn Fn(&mut Window, &mut App)>;

/// A question and what to do if the answer is yes.
#[derive(Clone)]
pub struct Confirmation {
    pub ask: Ask,
    pub on_yes: OnYes,
}

impl Confirmation {
    /// Ask, and on yes run `yes` on the view `cx` belongs to (if it's still open).
    pub fn new<V: 'static>(
        ask: Ask,
        cx: &Context<V>,
        yes: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let view = cx.entity().downgrade();
        Confirmation {
            ask,
            on_yes: Rc::new(move |window, cx| {
                let _ = view.update(cx, |view, cx| yes(view, window, cx));
            }),
        }
    }
}

/// The answer, for whoever showed the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
}

impl EventEmitter<Answer> for ConfirmDialog {}

/// The dialog's card. The shell draws it over a dimmed app and closes it on an answer.
pub struct ConfirmDialog {
    ask: Ask,
    theme: Theme,
    focus: FocusHandle,
    /// Cancel's own handle: Enter on it means No, not the action.
    cancel: FocusHandle,
}

impl ConfirmDialog {
    pub fn new(ask: Ask, theme: Theme, cx: &mut Context<Self>) -> Self {
        ConfirmDialog {
            ask,
            theme,
            focus: cx.focus_handle(),
            cancel: cx.focus_handle().tab_stop(true),
        }
    }
}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let title = SharedString::from(self.ask.title.clone());
        form::trap_focus(div().id("confirm"), &self.focus)
            // Both: Enter and Escape answer, and Tab walks the buttons.
            .key_context(format!("{KEY_CONTEXT} {}", form::KEY_CONTEXT).as_str())
            .role(Role::AlertDialog)
            .aria_label(title.clone())
            .on_action(cx.listener(|this, _: &Yes, window, cx| {
                // Enter presses what has focus: Cancel when Tab moved there.
                let on_cancel = this.cancel.is_focused(window);
                cx.emit(if on_cancel { Answer::No } else { Answer::Yes })
            }))
            .on_action(cx.listener(|_, _: &No, _, cx| cx.emit(Answer::No)))
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .shadow_lg()
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_color(c.muted).child(self.ask.detail.clone()))
            .child(
                div()
                    .pt(Theme::space(2))
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("confirm-no", "Cancel", &t)
                            .track_focus(&self.cancel)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::No))),
                    )
                    .child(
                        button::danger_button("confirm-yes", self.ask.action, &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::Yes))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::TestAppContext;

    use super::*;
    use crate::a11y_tree;

    fn ask() -> Ask {
        Ask {
            title: "Ban Markus from Gamers?".into(),
            detail: "They're removed and can't join again until someone unbans them.".into(),
            action: "Ban",
        }
    }

    /// The dialog, focused, and the answers it gave.
    fn dialog(cx: &mut TestAppContext) -> (&mut gpui::VisualTestContext, Rc<RefCell<Vec<Answer>>>) {
        cx.update(bind_keys);
        let (dialog, cx) =
            cx.add_window_view(|_, cx| ConfirmDialog::new(ask(), Theme::load(false), cx));
        let answers = Rc::new(RefCell::new(Vec::new()));
        let log = answers.clone();
        cx.update(|window, cx| {
            cx.subscribe(&dialog, move |_, answer: &Answer, _| {
                log.borrow_mut().push(*answer)
            })
            .detach();
            window.focus(&dialog.focus_handle(cx), cx);
        });
        (cx, answers)
    }

    #[gpui::test]
    fn it_is_an_alert_named_by_its_question_with_cancel_and_the_action(cx: &mut TestAppContext) {
        let (cx, _) = dialog(cx);
        let tree = a11y_tree::tree(cx);
        let alert = tree.one("AlertDialog");
        assert_eq!(alert.label.as_deref(), Some("Ban Markus from Gamers?"));
        let buttons: Vec<_> = tree
            .with_role("Button")
            .iter()
            .map(|b| b.label.clone())
            .collect();
        assert_eq!(buttons, [Some("Cancel".into()), Some("Ban".into())]);
    }

    #[gpui::test]
    fn enter_says_yes(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(*answers.borrow(), [Answer::Yes]);
    }

    /// The dialog itself, which the test focused.
    fn focused_dialog(cx: &mut gpui::VisualTestContext) -> FocusHandle {
        cx.update(|window, cx| window.focused(cx).expect("the dialog has focus"))
    }

    /// Enter going down and coming up, as a person presses it.
    fn press_enter(cx: &mut gpui::VisualTestContext) {
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
    }

    #[gpui::test]
    fn tab_walks_cancel_and_the_action_and_wraps_between_them(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.update(|_, cx| crate::form::bind_keys(cx));
        let scope = focused_dialog(cx);
        let stops = crate::form::testing::tab_stops(cx, &scope, 3);
        assert_ne!(stops[0], stops[1], "Cancel, then the action");
        assert_eq!(stops[2], stops[0], "then Cancel again");
        assert!(answers.borrow().is_empty(), "Tab answers nothing");
    }

    #[gpui::test]
    fn enter_on_cancel_says_no_and_only_no(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.update(|_, cx| crate::form::bind_keys(cx));
        cx.simulate_keystrokes("tab");
        press_enter(cx);
        assert_eq!(*answers.borrow(), [Answer::No]);
    }

    #[gpui::test]
    fn enter_on_the_action_says_yes_once(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.update(|_, cx| crate::form::bind_keys(cx));
        cx.simulate_keystrokes("tab tab");
        press_enter(cx);
        assert_eq!(*answers.borrow(), [Answer::Yes]);
    }

    #[gpui::test]
    fn escape_says_no(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(*answers.borrow(), [Answer::No]);
    }

    #[gpui::test]
    fn a_confirmation_runs_its_action_on_its_view(cx: &mut TestAppContext) {
        struct Counter(u32);
        impl Render for Counter {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        let (counter, cx) = cx.add_window_view(|_, _| Counter(0));
        let confirmation = counter.update(cx, |_, cx| {
            Confirmation::new(ask(), cx, |counter: &mut Counter, _, _| counter.0 += 1)
        });
        cx.update(|window, cx| (confirmation.on_yes)(window, cx));
        assert_eq!(counter.read_with(cx, |c, _| c.0), 1);
    }
}
