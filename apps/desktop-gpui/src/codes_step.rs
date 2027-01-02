//! "Make your recovery codes" (beta slice 4): shown before the chat when the account has
//! no saved codes: those from sign-up were never confirmed (the app quit first, they
//! waited too long, "Later"), or it was made before recovery codes. The server says so
//! (`ClientHandle::recovery_codes_needed`); a hint saved with the session shows the step
//! at once. This makes new codes with the password and shows them once
//! (`recovery_sheet`). It's shown once per account on a device (founder, 2026-12-18):
//! after that, "Later" or not, only a quiet dot on Settings › Account says codes are
//! missing, until they're made.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientHandle, RecoveryCodes};

use crate::errors;
use crate::form;
use crate::recovery_sheet::{CodesDone, RecoverySheet};
use crate::shell::input_colors;
use crate::text_input::{Cancel, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::note::note;
use crate::ui::problem::problem;

/// The step is over (codes saved, or "Later"): open the chat.
pub struct CodesStepDone;

pub struct CodesStep {
    rt: crate::job::Jobs,
    client: ClientHandle,
    theme: Theme,
    password: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    /// The new codes, shown once until "I saved them".
    sheet: Option<(Entity<RecoverySheet>, Subscription)>,
    focus: FocusHandle,
    /// Escape in the password box.
    _left: Subscription,
    _task: Option<Task<()>>,
}

impl EventEmitter<CodesStepDone> for CodesStep {}

impl Focusable for CodesStep {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What the root shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Showing {
    Chat,
    Codes,
    /// Signing in, opening: the step waits for the chat.
    Other,
}

/// Where to go when the server answers whether the account needs codes (`None`: it
/// can't say): to the step from the chat, unless put off this launch or `asked` on this
/// device before (it asks once; then Settings › Account has a dot), or back to the chat
/// when they were saved elsewhere. `None` keeps what's shown.
pub(crate) fn after_check(
    needed: Option<bool>,
    showing: Showing,
    put_off: bool,
    asked: bool,
) -> Option<Showing> {
    match (needed?, showing) {
        (true, Showing::Chat) if !put_off && !asked => Some(Showing::Codes),
        (false, Showing::Codes) => Some(Showing::Chat),
        _ => None,
    }
}

/// Whether to open on the step, before the server answers: the saved hint says codes are
/// needed, and this device hasn't asked yet.
pub(crate) fn show_at_start(hint: bool, asked: bool) -> bool {
    hint && !asked
}

/// What the step says after the sheet: nothing when the codes were saved (the step is
/// over), or why it asks again.
fn after_sheet(done: CodesDone) -> Option<String> {
    match done {
        CodesDone::Saved | CodesDone::Later => None,
        CodesDone::Expired => {
            Some("Those codes weren't saved in time, so they don't work. Make new ones.".into())
        }
    }
}

impl CodesStep {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> CodesStep {
        let theme = crate::appearance::theme(window, cx);
        let colors = input_colors(&theme);
        let password = cx.new(|cx| TextInput::new("Your password", colors, cx).masked());
        let left = cx.subscribe(&password, |_, _, _: &Cancel, cx| cx.emit(CodesStepDone));
        CodesStep {
            rt,
            client,
            theme,
            password,
            busy: false,
            error: None,
            sheet: None,
            focus: cx.focus_handle(),
            _left: left,
            _task: None,
        }
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let password = self.password.read(cx).text().to_owned();
        if password.is_empty() {
            self.error = Some("Enter your password to make your codes.".into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.new_recovery_codes(&password).await });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.password.update(cx, |p, cx| p.clear(window, cx));
                match result {
                    Ok(codes) => this.show(codes, window, cx),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The codes just made, until they're saved, put off, or have waited too long.
    fn show(&mut self, codes: RecoveryCodes, window: &mut Window, cx: &mut Context<Self>) {
        let (theme, rt, client) = (self.theme, self.rt.clone(), self.client.clone());
        let sheet = cx.new(|cx| RecoverySheet::new(codes, client, rt, theme, cx).with_later());
        let sub = cx.subscribe_in(&sheet, window, |this, _, done: &CodesDone, window, cx| {
            this.sheet = None;
            match after_sheet(*done) {
                None => cx.emit(CodesStepDone),
                Some(why) => {
                    this.error = Some(why);
                    window.focus(&this.password.focus_handle(cx), cx);
                }
            }
            cx.notify();
        });
        window.focus(&sheet.focus_handle(cx), cx);
        self.sheet = Some((sheet, sub));
    }
}

impl Render for CodesStep {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let page = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.body));
        if let Some((sheet, _)) = &self.sheet {
            return page.child(div().w(px(420.0)).child(sheet.clone()));
        }
        let label = if self.busy { "Making…" } else { "Make codes" };
        page.child(
            form::trap_focus(div().id("codes-step"), &self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(CodesStepDone);
                    }
                }))
                .role(Role::Form)
                .aria_label("Make your recovery codes")
                .w(px(340.0))
                .flex()
                .flex_col()
                .gap(Theme::space(4))
                .child(
                    div()
                        .text_size(px(t.size.title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Make your recovery codes"),
                )
                .child(note(
                    "You have no saved recovery codes, so you'd have no way back in if you \
                     forget your password. Enter it to make some.",
                    &t,
                ))
                .child(form::field("Password", &self.password, &t, window, cx))
                .when_some(self.error.clone(), |d, e| {
                    d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
                })
                .child(
                    div()
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            button::primary_button("codes-step-make", label, !self.busy, &t)
                                .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
                        )
                        .child(
                            button::secondary_button("codes-step-later", "Later", &t)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(CodesStepDone))),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody gives their password without knowing what for, or puts the codes away without
    /// knowing that they're shown only now.
    #[gpui::test]
    fn a_screen_reader_finds_why_and_that_the_codes_are_shown_once(cx: &mut gpui::TestAppContext) {
        let (rt, client, _dir) = form::testing::offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (step, cx) =
            cx.add_window_view(|window, cx| CodesStep::new(handle, client, window, cx));
        let tree = crate::a11y_tree::tree(cx);
        let inside = tree.children_of(tree.labelled("Make your recovery codes"));
        let why = inside[0].label.as_deref().unwrap_or_default();
        assert!(why.starts_with("You have no saved recovery codes"), "{why}");
        assert!(tree.notes_said_twice().is_empty());

        cx.update(|window, cx| {
            step.update(cx, |step, cx| {
                let batch = yapp_domain::RecoveryBatchId::new();
                let codes = RecoveryCodes::new(batch, vec!["yapp_r_AAAA-BBBB-CCCC-0000".into()]);
                step.show(codes, window, cx);
                cx.notify();
            })
        });
        cx.run_until_parked();
        let tree = crate::a11y_tree::tree(cx);
        let inside = tree.children_of(tree.labelled("Your recovery codes"));
        let what = inside[0].label.as_deref().unwrap_or_default();
        assert!(what.contains("YAPP shows them only now"), "{what}");
        assert!(tree.notes_said_twice().is_empty());
    }

    #[gpui::test]
    fn codes_that_ran_out_leave_you_in_the_password_box(cx: &mut gpui::TestAppContext) {
        let (rt, client, _dir) = form::testing::offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (step, cx) =
            cx.add_window_view(|window, cx| CodesStep::new(handle, client, window, cx));
        cx.update(|window, cx| {
            step.update(cx, |step, cx| {
                let batch = yapp_domain::RecoveryBatchId::new();
                let codes = RecoveryCodes::new(batch, vec!["yapp_r_AAAA-BBBB-CCCC-0000".into()]);
                step.show(codes, window, cx);
                let (sheet, _) = step.sheet.as_ref().expect("the codes");
                sheet.update(cx, |_, cx| cx.emit(CodesDone::Expired));
            })
        });
        cx.run_until_parked();
        let typing = cx.update(|window, cx| {
            let step = step.read(cx);
            step.error.is_some() && step.password.focus_handle(cx).is_focused(window)
        });
        assert!(typing);
    }

    #[test]
    fn the_servers_answer_decides_the_step() {
        use Showing::*;
        let ask = |needed, showing, put_off| after_check(needed, showing, put_off, false);
        assert_eq!(ask(Some(true), Chat, false), Some(Codes), "none saved");
        assert_eq!(ask(Some(true), Chat, true), None, "put off this time");
        assert_eq!(
            ask(Some(false), Codes, false),
            Some(Chat),
            "saved elsewhere"
        );
        assert_eq!(ask(Some(true), Codes, false), None);
        assert_eq!(ask(Some(false), Chat, false), None);
        // Offline, or a server that makes none: the hint stands.
        assert_eq!(ask(None, Codes, false), None);
        assert_eq!(ask(None, Chat, false), None);
        assert_eq!(ask(Some(true), Other, false), None, "not over sign-in");
    }

    #[test]
    fn an_account_is_asked_once_then_left_to_settings() {
        // Founder 2026-12-18: once, then a quiet dot on Settings › Account.
        assert_eq!(after_check(Some(true), Showing::Chat, false, true), None);
        assert!(
            !show_at_start(true, true),
            "the saved hint doesn't ask twice either"
        );
        assert!(show_at_start(true, false));
        assert!(!show_at_start(false, false));
    }

    #[test]
    fn the_step_ends_once_codes_are_saved_and_asks_again_if_they_expired() {
        assert_eq!(after_sheet(CodesDone::Saved), None);
        assert!(
            after_sheet(CodesDone::Expired)
                .unwrap()
                .contains("Make new ones")
        );
    }
}
