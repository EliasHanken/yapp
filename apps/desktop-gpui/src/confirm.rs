//! Asking before something that can't be undone (#143): one dialog for every removal,
//! ban, block, revoke, sign-out and delete. It names the person or thing, says what
//! happens, and puts the action in red, unless it loses nothing; Enter says yes, Escape no. A question can offer
//! another way out beside the action, one that undoes nothing: then Enter takes that. One
//! that comes by itself, while you may be typing, has Cancel first: then Enter says no.
//!
//! The shell shows it, above everything else: a view that wants to ask hands it a
//! [`Confirmation`] (the question and what to do on yes).

use std::rc::Rc;

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, actions, div, px,
};

use yapp_client_core::ClientHandle;

use crate::form;
use crate::password_sheet::{Given, OnPassword};
use crate::theme::Theme;
use crate::ui::button;

pub mod asks;

actions!(yapp_confirm, [Yes, No]);

pub(crate) const KEY_CONTEXT: &str = "ConfirmDialog";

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
    /// Another way out: its button, and what it runs.
    pub other: Option<(&'static str, OnYes)>,
    /// What saying no is called.
    pub no: &'static str,
    /// No has the keys at first: Enter says it.
    pub stay: bool,
    /// Yes takes your password: this runs with it, in place of `on_yes`.
    pub on_password: Option<OnPassword>,
    /// The action loses nothing: it isn't in red.
    pub harmless: bool,
}

/// What it says unless the action is itself to cancel something.
const CANCEL: &str = "Cancel";

impl Confirmation {
    /// Ask, and on yes run `yes` on the view `cx` belongs to (if it's still open).
    pub fn new<V: 'static>(
        ask: Ask,
        cx: &Context<V>,
        yes: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        Confirmation {
            ask,
            on_yes: on_view(cx, yes),
            other: None,
            no: CANCEL,
            stay: false,
            on_password: None,
            harmless: false,
        }
    }

    /// Ask before something is made that works without signing in, with your password where
    /// `client`'s server takes it (`password_sheet.rs`), and on yes run `run`.
    pub fn for_a_key<V: 'static>(
        ask: Ask,
        client: &ClientHandle,
        cx: &Context<V>,
        run: impl Fn(&mut V, Given, &mut Context<V>) + 'static,
    ) -> Self {
        if !client.server_has_keys() {
            return Self::new(ask, cx, move |view, _, cx| run(view, Given::nothing(), cx));
        }
        let view = cx.entity().downgrade();
        Confirmation {
            on_password: Some(Rc::new(move |given, _, cx| {
                let _ = view.update(cx, |view, cx| run(view, given, cx));
            })),
            ..Self::new(ask, cx, |_, _, _| {})
        }
    }

    /// What it does can be undone, so its button is as any other.
    pub fn harmless(self) -> Self {
        Confirmation {
            harmless: true,
            ..self
        }
    }

    /// Say `no` on the button that does nothing, where "Cancel" could be taken for the
    /// action.
    pub fn or_not(mut self, no: &'static str) -> Self {
        self.no = no;
        self
    }

    /// Say no with `label`, and with Enter: yes loses something.
    pub fn or_stay(self, label: &'static str) -> Self {
        Confirmation {
            stay: true,
            ..self.or_not(label)
        }
    }

    /// Offer `label` too, which runs `other`: something that can be undone.
    pub fn or<V: 'static>(
        mut self,
        label: &'static str,
        cx: &Context<V>,
        other: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.other = Some((label, on_view(cx, other)));
        self
    }
}

/// The question to ask before `run`, where `client`'s server takes your password for it. Where
/// it doesn't there's nothing to ask, and `run` is done.
pub fn first_prove<V: 'static>(
    ask: Ask,
    client: &ClientHandle,
    view: &mut V,
    cx: &mut Context<V>,
    run: impl Fn(&mut V, Given, &mut Context<V>) + 'static,
) -> Option<Confirmation> {
    if client.server_has_keys() {
        return Some(Confirmation::for_a_key(ask, client, cx, run));
    }
    run(view, Given::nothing(), cx);
    None
}

/// `run` on the view `cx` belongs to, if it's still open.
fn on_view<V: 'static>(
    cx: &Context<V>,
    run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> OnYes {
    let view = cx.entity().downgrade();
    Rc::new(move |window, cx| {
        let _ = view.update(cx, |view, cx| run(view, window, cx));
    })
}

/// The answer, for whoever showed the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// The other way out ([`Confirmation::or`]).
    Other,
}

impl EventEmitter<Answer> for ConfirmDialog {}

/// The dialog's card. The shell draws it over a dimmed app and closes it on an answer.
pub struct ConfirmDialog {
    ask: Ask,
    theme: Theme,
    focus: FocusHandle,
    /// The other way out's button, if there is one.
    other: Option<&'static str>,
    /// What saying no is called.
    no: &'static str,
    /// Enter says it.
    stay: bool,
    /// The action isn't in red.
    harmless: bool,
    /// Cancel's own handle: Enter on it means No, not the action.
    cancel: FocusHandle,
    /// The action's: with another way out, or staying first, Enter means the action only
    /// there.
    action: FocusHandle,
}

impl ConfirmDialog {
    pub fn new(ask: Ask, theme: Theme, cx: &mut Context<Self>) -> Self {
        ConfirmDialog {
            ask,
            theme,
            focus: cx.focus_handle(),
            other: None,
            no: CANCEL,
            stay: false,
            harmless: false,
            cancel: cx.focus_handle().tab_stop(true),
            action: cx.focus_handle().tab_stop(true),
        }
    }

    /// With `other` as another way out.
    pub fn or(mut self, other: Option<&'static str>) -> Self {
        self.other = other;
        self
    }

    /// With `no` on the button that does nothing, which Enter presses if it's to `stay`.
    pub fn or_not(mut self, no: &'static str, stay: bool) -> Self {
        (self.no, self.stay) = (no, stay);
        self
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Its action loses nothing, if so.
    pub fn harmless(mut self, harmless: bool) -> Self {
        self.harmless = harmless;
        self
    }

    /// Cancel's button: with the keys there from the start, Enter changes nothing.
    pub fn cancel_button(&self) -> FocusHandle {
        self.cancel.clone()
    }

    /// What Enter answers: the button that has focus, and with none of them the action,
    /// or the other way out or staying when there is one.
    fn enter(&self, window: &Window) -> Answer {
        let on_action = self.action.is_focused(window);
        if self.cancel.is_focused(window) || (self.stay && !on_action) {
            Answer::No
        } else if self.other.is_some() && !on_action {
            Answer::Other
        } else {
            Answer::Yes
        }
    }
}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        match self.stay {
            true => self.cancel.clone(),
            false => self.focus.clone(),
        }
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title = SharedString::from(self.ask.title.clone());
        let yes = |id, label, t: &Theme| match self.harmless {
            true => button::primary_button(id, label, true, t),
            false => button::danger_button(id, label, t),
        };
        form::trap_focus(div().id("confirm"), &self.focus)
            // Both: Enter and Escape answer, and Tab walks the buttons.
            .key_context(format!("{KEY_CONTEXT} {}", form::KEY_CONTEXT).as_str())
            .role(Role::AlertDialog)
            .aria_label(title.clone())
            // What it does is said with the question, wherever in here the keys are.
            .aria_description(self.ask.detail.clone())
            .on_action(cx.listener(|this, _: &Yes, window, cx| cx.emit(this.enter(window))))
            .on_action(cx.listener(|_, _: &No, _, cx| cx.emit(Answer::No)))
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .rounded(px(t.radius.xl))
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
                        button::secondary_button("confirm-no", self.no, &t)
                            .track_focus(&self.cancel)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::No))),
                    )
                    .children(self.other.map(|label| {
                        button::secondary_button("confirm-other", label, &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::Other)))
                    }))
                    .child(
                        yes("confirm-yes", self.ask.action, &t)
                            .debug_selector(|| "confirm-yes".to_owned())
                            .track_focus(&self.action)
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
        dialog_with(None, cx)
    }

    /// [`dialog`], with `other` as another way out.
    fn dialog_with<'a>(
        other: Option<&'static str>,
        cx: &'a mut TestAppContext,
    ) -> (&'a mut gpui::VisualTestContext, Rc<RefCell<Vec<Answer>>>) {
        cx.update(crate::keys::bind_keys);
        let (dialog, cx) =
            cx.add_window_view(|_, cx| ConfirmDialog::new(ask(), Theme::load(false), cx).or(other));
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
    fn a_screen_reader_hears_what_it_does_with_the_question(cx: &mut TestAppContext) {
        let (cx, _) = dialog(cx);
        let tree = a11y_tree::tree(cx);
        let question = tree.one("AlertDialog");
        assert_eq!(question.label.as_deref(), Some(ask().title.as_str()));
        assert_eq!(question.description.as_deref(), Some(ask().detail.as_str()));
        assert_eq!(tree.times_said(&ask().detail), 1);
    }

    #[gpui::test]
    fn enter_stays_when_the_action_loses_something(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (dialog, cx) = cx.add_window_view(|_, cx| {
            ConfirmDialog::new(ask(), Theme::load(false), cx).or_not("Stay", true)
        });
        let action = dialog.read_with(cx, |d, _| d.action.clone());
        cx.update(|window, cx| {
            let dialog = dialog.read(cx);
            assert_eq!(dialog.enter(window), Answer::No);
            window.focus(&action, cx);
        });
        let on_action = cx.update(|window, cx| dialog.read(cx).enter(window));
        assert_eq!(on_action, Answer::Yes);
    }

    #[gpui::test]
    fn it_is_an_alert_named_by_its_question_with_cancel_and_the_action(cx: &mut TestAppContext) {
        let (cx, _) = dialog(cx);
        let tree = a11y_tree::tree(cx);
        let alert = tree.one("AlertDialog");
        assert_eq!(alert.label.as_deref(), Some("Ban Markus from Gamers?"));
        assert_eq!(alert.description.as_deref(), Some(&*ask().detail));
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
        cx.update(|_, cx| crate::keys::bind_keys(cx));
        let scope = focused_dialog(cx);
        let stops = crate::form::testing::tab_stops(cx, &scope, 3);
        assert_ne!(stops[0], stops[1], "Cancel, then the action");
        assert_eq!(stops[2], stops[0], "then Cancel again");
        assert!(answers.borrow().is_empty(), "Tab answers nothing");
    }

    #[gpui::test]
    fn enter_on_cancel_says_no_and_only_no(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.update(|_, cx| crate::keys::bind_keys(cx));
        cx.simulate_keystrokes("tab");
        press_enter(cx);
        assert_eq!(*answers.borrow(), [Answer::No]);
    }

    #[gpui::test]
    fn enter_on_the_action_says_yes_once(cx: &mut TestAppContext) {
        let (cx, answers) = dialog(cx);
        cx.update(|_, cx| crate::keys::bind_keys(cx));
        cx.simulate_keystrokes("tab tab");
        press_enter(cx);
        assert_eq!(*answers.borrow(), [Answer::Yes]);
    }

    #[gpui::test]
    fn another_way_out_is_what_enter_takes_until_you_tab_to_the_action(cx: &mut TestAppContext) {
        let (cx, answers) = dialog_with(Some("Go to it"), cx);
        cx.update(|_, cx| crate::keys::bind_keys(cx));
        press_enter(cx);
        cx.simulate_keystrokes("tab tab tab");
        press_enter(cx);
        assert_eq!(*answers.borrow(), [Answer::Other, Answer::Yes]);
    }

    /// The question came while something else had the keys: what was typed for that is no
    /// yes, wherever the keys are but on the action.
    #[gpui::test]
    fn staying_first_enter_says_no_until_you_tab_to_the_action(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (dialog, cx) = cx.add_window_view(|_, cx| {
            ConfirmDialog::new(ask(), Theme::load(false), cx).or_not(CANCEL, true)
        });
        let answers = Rc::new(RefCell::new(Vec::new()));
        let log = answers.clone();
        cx.update(|window, cx| {
            cx.subscribe(&dialog, move |_, answer: &Answer, _| {
                log.borrow_mut().push(*answer)
            })
            .detach();
            window.focus(&dialog.focus_handle(cx), cx);
        });
        press_enter(cx);
        cx.update(|window, cx| window.focus(&dialog.read(cx).focus.clone(), cx));
        press_enter(cx);
        assert_eq!(*answers.borrow(), [Answer::No, Answer::No]);
        cx.update(|window, cx| window.focus(&dialog.focus_handle(cx), cx));
        cx.simulate_keystrokes("tab");
        press_enter(cx);
        assert_eq!(answers.borrow().last(), Some(&Answer::Yes));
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
