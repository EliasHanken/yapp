//! The code step of signing in (two-step sign-in, `two_factor.v1`): after a right
//! password, the same screen asks for the 6-digit code from the authenticator app. The
//! password is held (in its hidden field) only until this step ends: signed in, back (at
//! the top, Escape, or the back key), or "Lost your phone?", which opens setting a new password with a recovery code.
//! Signing in that way turns two-step sign-in off, and the chat then says so once.

use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::ClientError;
use yapp_client_core::two_factor;

use super::SignIn;
use super::joining::said;
use crate::errors;
use crate::keys;
use crate::root::host_of;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::way_back::{self, back_button, out_of};

/// What the step is called.
pub(super) const TITLE: &str = "Two-step sign-in";

/// What the chat says after signing in with a recovery code, which turns two-step sign-in
/// off, removes the passkeys and stops bots and webhooks; nothing if there were none of them.
fn after_recovery(two_factor_off: bool, passkeys_removed: bool, stopped: u64) -> Option<String> {
    let ways = match (two_factor_off, passkeys_removed) {
        (true, true) => Some(
            "Two-step sign-in was turned off and your passkeys were removed. Set them up \
             again in Settings › Account.",
        ),
        (true, false) => {
            Some("Two-step sign-in was turned off. Turn it on again in Settings › Account.")
        }
        (false, true) => Some("Your passkeys were removed. Add new ones in Settings › Account."),
        (false, false) => None,
    };
    let stopped = match stopped {
        0 => None,
        1 => Some(
            "A bot or webhook you made has stopped until someone gives it a new token or URL."
                .to_owned(),
        ),
        n => Some(format!(
            "{n} bots and webhooks you made have stopped until someone gives them new tokens \
             or URLs."
        )),
    };
    let said: Vec<_> = ways.map(str::to_owned).into_iter().chain(stopped).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// Which part of signing in a failure came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// The username and password (or making an account, or a recovery code).
    Password,
    /// The code, after a right password.
    Code,
}

/// What the screen does after an attempt failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// The password was right, and the account uses two-step sign-in: ask for the code,
    /// holding the password until that step ends.
    AskCode,
    /// A newer YAPP kept this account here: trying again doesn't help, a newer one does.
    TooOld,
    /// The username asked for when joining is someone's: say so, and ask for another.
    AnotherUsername(String),
    /// Say why, and let them try another code (the code field emptied).
    AnotherCode(String),
    /// Back to the password, saying why. At the code step, only when the password no
    /// longer works (changed meanwhile).
    Password(String),
}

/// What a failure at `step` does on the screen. `server` names the server in "can't
/// reach" words.
pub(super) fn after_failure(step: Step, e: &ClientError, server: &str) -> Failed {
    match (step, e) {
        (_, ClientError::TwoFactorRequired) => Failed::AskCode,
        (_, ClientError::IncompatibleCache { .. }) => Failed::TooOld,
        (_, ClientError::UsernameTaken) => Failed::AnotherUsername(errors::user_message(e, server)),
        (Step::Code, ClientError::InvalidCredentials) | (Step::Password, _) => {
            Failed::Password(errors::user_message(e, server))
        }
        (Step::Code, _) => Failed::AnotherCode(errors::user_message(e, server)),
    }
}

/// The code to send, once all six digits are in: it goes by itself then.
pub(super) fn complete(typed: &str) -> Option<String> {
    two_factor::code(typed)
}

impl SignIn {
    /// The top of the step: the way back to the password, what this is, and which server
    /// the code goes to.
    pub(super) fn render_code_title(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let key = keys::BACK_SIGNING_IN.here(cx);
        let back = back_button("sign-in-back", "Sign in", Some(key), &t);
        let go = cx.listener(|this, _, window, cx| this.back_to_password(window, cx));
        let path = div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.title))
            .child(out_of(back, "Sign in", go, &t))
            .child(way_back::inside(&t))
            .child(
                div()
                    .id("sign-in-step")
                    .role(Role::Heading)
                    .aria_label(TITLE)
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(TITLE),
            );
        let server = self.code_for.as_ref();
        let server = server.map(|s| said("code-server", format!("on {}", host_of(s)), &t));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(path)
            .children(server)
            .into_any_element()
    }
}

impl Shell {
    /// Signing in with a recovery code just now turned off other ways to sign in: say so,
    /// once, for long enough to read where to turn them on again.
    pub(crate) fn say_what_recovery_ended(&mut self, cx: &mut Context<Self>) {
        let two_factor_off = self.client.take_two_factor_turned_off();
        let passkeys_removed = self.client.take_passkeys_removed();
        let stopped = self.client.take_bots_and_webhooks_ended();
        if let Some(said) = after_recovery(two_factor_off, passkeys_removed, stopped) {
            self.show_toast_for(said, None, Some(Duration::from_secs(15)), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y_tree;
    use crate::servers::Servers;

    const SERVER: &str = "http://127.0.0.1:7292";

    #[test]
    fn after_a_recovery_code_it_says_what_stopped() {
        let one = after_recovery(false, false, 1).unwrap();
        assert!(
            one.starts_with("A bot or webhook you made has stopped"),
            "{one}"
        );
        let all = after_recovery(true, true, 3).unwrap();
        assert!(all.starts_with("Two-step sign-in was turned off"), "{all}");
        assert!(
            all.contains(" 3 bots and webhooks you made have stopped"),
            "{all}"
        );
    }

    fn wrong_code() -> ClientError {
        ClientError::Refused(two_factor::WRONG_CODE.into())
    }

    /// The step is on the screen after a right password, the keys in its field.
    #[gpui::test]
    fn the_way_back_is_at_the_top_and_leads_to_the_password(cx: &mut gpui::TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        // Nothing listens there: this form asks nobody.
        let nobody: url::Url = "http://127.0.0.1:9".parse().unwrap();
        let servers = Servers::new(Some(nobody.clone()), dir.path().into());
        let handle = crate::job::Jobs::on(rt.handle());
        let (form, cx) =
            cx.add_window_view(|window, cx| SignIn::new(handle, servers, None, None, window, cx));
        let ask = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| form.update(cx, |f, cx| f.ask_code(nobody.clone(), window, cx)));
            cx.run_until_parked();
            assert!(a11y_tree::tree(cx).has("Heading", TITLE));
        };
        let has_keys = |cx: &mut gpui::VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
            on.and_then(|n| n.label.clone())
        };
        ask(cx);
        let buttons = a11y_tree::tree(cx);
        let buttons = buttons.with_role("Button").into_iter();
        let buttons: Vec<_> = buttons.filter_map(|b| b.label.clone()).collect();
        let lost = "Lost your phone? Use a recovery code";
        assert_eq!(buttons, ["Back to Sign in", "Verify", lost], "one way back");
        let round = crate::reach_tests::round(cx);
        assert_eq!(
            round,
            ["Verify", lost, "Back to Sign in", "Sign in", "Code"]
        );
        ask(cx);
        let back = cx.debug_bounds("sign-in-back").expect("drawn");
        cx.simulate_click(back.center(), gpui::Modifiers::none());
        assert_eq!(has_keys(cx).as_deref(), Some("Password"));

        // By key: from the field, and from a button.
        let here = cx.update(|_, cx| keys::BACK_SIGNING_IN.here(cx));
        for keys in ["escape", "tab escape", "shift-tab enter", "cmd-[", &here] {
            ask(cx);
            cx.simulate_keystrokes(keys);
            if keys.ends_with("enter") {
                // A button acts as the key comes up.
                let keystroke = gpui::Keystroke::parse("enter").unwrap();
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
            }
            assert_eq!(has_keys(cx).as_deref(), Some("Password"), "{keys}");
        }
    }

    #[test]
    fn a_recovery_code_says_all_it_ended() {
        assert_eq!(after_recovery(false, false, 0), None);
        for (two_factor, passkeys) in [(true, true), (true, false), (false, true)] {
            let said = after_recovery(two_factor, passkeys, 0).unwrap();
            assert_eq!(said.contains("wo-step sign-in"), two_factor, "{said}");
            assert_eq!(said.contains("passkeys"), passkeys, "{said}");
            assert!(said.ends_with("in Settings › Account."), "{said}");
        }
    }

    #[test]
    fn a_right_password_asks_for_the_code() {
        let e = ClientError::TwoFactorRequired;
        assert_eq!(after_failure(Step::Password, &e, SERVER), Failed::AskCode);
        let e = ClientError::InvalidCredentials;
        assert_eq!(
            after_failure(Step::Password, &e, SERVER),
            Failed::Password("Wrong username or password.".into())
        );
    }

    /// The code was right, or none was asked for: neither is to be typed again.
    #[test]
    fn what_a_newer_yapp_kept_here_blames_neither_password_nor_code() {
        let e = ClientError::IncompatibleCache { version: 99 };
        for step in [Step::Password, Step::Code] {
            assert_eq!(after_failure(step, &e, SERVER), Failed::TooOld);
        }
    }

    #[test]
    fn a_wrong_code_stays_on_the_code_step_in_plain_words() {
        assert_eq!(
            after_failure(Step::Code, &wrong_code(), SERVER),
            Failed::AnotherCode(
                "That code didn't work. Codes change every 30 seconds; try the current one.".into()
            )
        );
        // Offline or too many tries: still the code step, saying why.
        let offline = ClientError::Network("connection refused".into());
        assert!(matches!(
            after_failure(Step::Code, &offline, SERVER),
            Failed::AnotherCode(m) if m.starts_with("Can't reach")
        ));
        let limited = ClientError::RateLimited {
            retry_after_s: 60,
            limit: None,
        };
        assert!(matches!(
            after_failure(Step::Code, &limited, SERVER),
            Failed::AnotherCode(m) if m.starts_with("Too many attempts")
        ));
    }

    #[test]
    fn a_password_that_stopped_working_goes_back_to_the_password() {
        assert_eq!(
            after_failure(Step::Code, &ClientError::InvalidCredentials, SERVER),
            Failed::Password("Wrong username or password.".into())
        );
    }

    #[test]
    fn the_code_goes_by_itself_at_the_sixth_digit() {
        use crate::form::code_digits;
        assert_eq!(complete(&code_digits("12345")), None);
        assert_eq!(complete(&code_digits("123 456")).as_deref(), Some("123456"));
        assert_eq!(
            complete(&code_digits("123 456 7")).as_deref(),
            Some("123456")
        );
    }
}
