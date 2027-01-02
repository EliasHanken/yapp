//! Settings › Account › Delete account (beta slice 7): your username typed, your
//! password, and whether your messages go too. Asking signs every device out at once,
//! this one too; the account is deleted 7 days later unless you sign in before then.
//! The shell signs out and the sign-in screen says when.

use std::cell::Cell;

use gpui::{
    AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::ClientError;

use super::check::Check;
use super::{SettingsEvent, SettingsPanel, helper_text, section};
use crate::errors;
use crate::form;
use crate::shell::input_colors;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::problem::problem;

pub(super) struct DeleteSection {
    pub(super) username: Entity<TextInput>,
    pub(super) password: Entity<TextInput>,
    delete_messages: bool,
    /// The box said that comments in docs go along, as it was last drawn. It can't be undone, so
    /// what's asked for is what was read there, whatever the server says since.
    said_comments: Cell<bool>,
    busy: bool,
    problem: Option<String>,
}

impl DeleteSection {
    pub(super) fn new(theme: &Theme, cx: &mut Context<SettingsPanel>) -> DeleteSection {
        let colors = input_colors(theme);
        DeleteSection {
            username: cx.new(|cx| TextInput::new("Your username", colors, cx)),
            password: cx.new(|cx| TextInput::new("Your password", colors, cx).masked()),
            delete_messages: false,
            said_comments: Cell::new(false),
            busy: false,
            problem: None,
        }
    }

    /// Whether messages go, and whether comments in docs do.
    fn goes_along(&self) -> (bool, bool) {
        let messages = self.delete_messages;
        (messages, messages && self.said_comments.get())
    }
}

/// Is `typed` your `username` (any case, spaces around it ignored)? Deleting waits for
/// it, so a stray click can't. The server checks it again.
pub(super) fn username_matches(typed: &str, username: &str) -> bool {
    !username.is_empty() && typed.trim().eq_ignore_ascii_case(username)
}

/// What the sign-in screen says after asking: when it happens, and how to stop it.
pub(crate) fn deletion_notice(delete_at: time::OffsetDateTime, tz: &TimeZone) -> String {
    let day = jiff::Timestamp::from_second(delete_at.unix_timestamp())
        .map(|ts| ts.to_zoned(tz.clone()).strftime("%-d %b").to_string())
        .unwrap_or_else(|_| "in 7 days".into());
    format!("Your account will be deleted on {day}. Sign in before then to keep it.")
}

fn problem_text(e: &ClientError) -> String {
    match e {
        ClientError::WrongPassword => "That password is wrong.".into(),
        other => errors::user_message(other, "the server"),
    }
}

/// What deleting your account does, a line each.
const DELETE_NOTES: [&str; 5] = [
    "Every device signs out at once, this one too.",
    "Your account is deleted 7 days later; signing in before then cancels it.",
    "Bots and webhooks you set up then go quiet, until an admin renews them.",
    "Your username is kept from others for 90 days.",
    "If you own a workspace or made apps, hand them over or delete them first.",
];

/// What the box takes along, and what it leaves as it is: on a server with or without Docs, and
/// one that `deletes_comments` there or not.
fn what_goes(has_docs: bool, deletes_comments: bool) -> (&'static str, &'static str) {
    match (has_docs, deletes_comments) {
        (true, true) => (
            "Also delete my messages and comments",
            "Otherwise they stay, shown as from \u{201c}Deleted account\u{201d}. Pages in Docs stay \
             either way.",
        ),
        (true, false) => (
            "Also delete my messages",
            "Otherwise they stay, shown as from \u{201c}Deleted account\u{201d}. Pages and comments \
             in Docs stay either way.",
        ),
        (false, _) => (
            "Also delete my messages",
            "Otherwise they stay, shown as from \u{201c}Deleted account\u{201d}.",
        ),
    }
}

impl SettingsPanel {
    fn set_delete_messages(&mut self, on: bool, cx: &mut Context<Self>) {
        self.delete_account.delete_messages = on;
        cx.notify();
    }

    pub(super) fn delete_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let username = self.client.user().username.clone();
        let state = &mut self.delete_account;
        if state.busy {
            return;
        }
        let typed = state.username.read(cx).text().to_owned();
        let password = state.password.read(cx).text().to_owned();
        if !username_matches(&typed, &username) {
            state.problem = Some("Type your username to confirm.".into());
            cx.notify();
            return;
        }
        if password.is_empty() {
            state.problem = Some("Enter your password.".into());
            cx.notify();
            return;
        }
        state.busy = true;
        state.problem = None;
        let (messages, comments) = state.goes_along();
        // The server ends this session as it answers: the shell waits for the answer
        // instead of saying "signed out from another device".
        cx.emit(SettingsEvent::DeletingAccount);
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .delete_account(&password, &typed, messages, comments)
                .await
        });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.delete_account;
                state.busy = false;
                state.password.update(cx, |p, cx| p.clear(window, cx));
                match result {
                    Ok(Ok(delete_at)) => {
                        let notice = deletion_notice(delete_at, &this.tz);
                        cx.emit(SettingsEvent::AccountDeletionAsked { notice });
                    }
                    failed => {
                        state.problem = Some(match failed {
                            Ok(Err(e)) => problem_text(&e),
                            Err(e) => e.to_string(),
                            Ok(Ok(_)) => unreachable!(),
                        });
                        cx.emit(SettingsEvent::AccountDeletionRefused);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_delete_account(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let state = &self.delete_account;
        let problem = state
            .problem
            .clone()
            .map(|e| problem(e, &t).font_weight(FontWeight::MEDIUM));
        let typed = state.username.read(cx).text().to_owned();
        let ready = username_matches(&typed, &self.client.user().username);
        let label = if state.busy {
            "Deleting…"
        } else {
            "Delete account"
        };
        let has_docs = self.client.server_has_docs();
        let comments = has_docs && self.client.server_deletes_comments();
        state.said_comments.set(comments);
        let (label_of_box, detail) = what_goes(has_docs, comments);
        let messages = self.check_row(
            Check {
                id: "delete-my-messages",
                label: label_of_box,
                detail,
                checked: state.delete_messages,
                enabled: !state.busy,
            },
            |this, on, cx| this.set_delete_messages(on, cx),
            cx,
        );
        section(&t, "Delete account")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(DELETE_NOTES.map(|line| helper_text(line, &t))),
            )
            .child(form::field("Username", &state.username, &t, window, cx))
            .child(form::field("Password", &state.password, &t, window, cx))
            .child(messages)
            .children(problem)
            .child(
                div().flex().child(
                    // Too early, a press says what's missing.
                    button::answering_danger_button("delete-account", label, ready, state.busy, &t)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.delete_account(window, cx)),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::SettingsTab;
    use super::super::tests::{everything_on, panel};
    use super::*;
    use crate::a11y_tree;
    use time::macros::datetime;

    /// A press that comes too early says what's missing, so the button can be pressed then.
    #[gpui::test]
    fn delete_can_be_pressed_to_hear_whats_missing_but_not_twice(cx: &mut gpui::TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Account);
        everything_on(&view, cx, &rt, &client);
        let button = |cx: &mut gpui::VisualTestContext, label: &str| {
            let tree = a11y_tree::tree(cx);
            let mut buttons = tree.with_role("Button").into_iter();
            let found = buttons.find(|n| n.label.as_deref() == Some(label));
            found.map(|n| n.disabled)
        };
        assert_eq!(button(cx, "Delete account"), Some(false));
        cx.update(|window, cx| view.update(cx, |p, cx| p.delete_account(window, cx)));
        assert!(a11y_tree::tree(cx).times_said("Type your username to confirm.") > 0);
        view.update(cx, |p, cx| {
            p.delete_account.busy = true;
            cx.notify();
        });
        assert_eq!(button(cx, "Deleting…"), Some(true));
    }

    #[test]
    fn what_deleting_does_is_said_in_short_lines() {
        assert!(DELETE_NOTES.len() > 1, "not one wall of text");
        for line in DELETE_NOTES {
            assert!(line.len() <= 80 && line.ends_with('.'), "{line}");
        }
    }

    /// On an older server, or one whose answer changed since the box was drawn, comments stay as
    /// the box said.
    #[gpui::test]
    fn comments_go_only_if_the_box_said_so(cx: &mut gpui::TestAppContext) {
        use crate::settings::{SettingsTab, tests::panel};
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Account);
        let asks = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |p, _| p.delete_account.goes_along())
        };
        let redraw = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        };
        client.pretend_docs(true);
        redraw(cx);
        view.update(cx, |p, cx| p.set_delete_messages(true, cx));
        cx.run_until_parked();
        assert_eq!(asks(cx), (true, false), "an older server");
        client.pretend_comments_can_go(true);
        assert_eq!(asks(cx), (true, false), "the box doesn't say so yet");
        redraw(cx);
        assert_eq!(asks(cx), (true, true));
        view.update(cx, |p, cx| p.set_delete_messages(false, cx));
        cx.run_until_parked();
        assert_eq!(asks(cx), (false, false), "nothing goes along unasked");
    }

    #[test]
    fn delete_needs_your_username_typed() {
        assert!(username_matches("alice", "alice"));
        assert!(
            username_matches("  Alice ", "alice"),
            "any case, spaces around"
        );
        assert!(!username_matches("", "alice"));
        assert!(!username_matches("alic", "alice"));
        assert!(!username_matches("alice2", "alice"));
        assert!(!username_matches("", ""), "never for no name at all");
    }

    #[test]
    fn the_sign_in_screen_says_when_it_happens() {
        assert_eq!(
            deletion_notice(datetime!(2026-12-25 10:00:00 UTC), &TimeZone::UTC),
            "Your account will be deleted on 25 Dec. Sign in before then to keep it."
        );
    }
}
