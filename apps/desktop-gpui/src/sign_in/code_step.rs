//! The code step of signing in (two-step sign-in, `two_factor.v1`): after a right
//! password, the same screen asks for the 6-digit code from the authenticator app. The
//! password is held (in its hidden field) only until this step ends: signed in, Back,
//! or "Lost your phone?", which opens setting a new password with a recovery code.
//! Signing in that way turns two-step sign-in off, and the chat then says so once.

use std::time::Duration;

use gpui::Context;
use yapp_client_core::ClientError;
use yapp_client_core::two_factor;

use crate::errors;
use crate::shell::Shell;

/// What the chat says after signing in with a recovery code, which turns two-step sign-in
/// off and removes the passkeys; nothing if there were neither.
fn after_recovery(two_factor_off: bool, passkeys_removed: bool) -> Option<&'static str> {
    match (two_factor_off, passkeys_removed) {
        (true, true) => Some(
            "Two-step sign-in was turned off and your passkeys were removed. Set them up \
             again in Settings › Account.",
        ),
        (true, false) => {
            Some("Two-step sign-in was turned off. Turn it on again in Settings › Account.")
        }
        (false, true) => Some("Your passkeys were removed. Add new ones in Settings › Account."),
        (false, false) => None,
    }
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

impl Shell {
    /// Signing in with a recovery code just now turned off other ways to sign in: say so,
    /// once, for long enough to read where to turn them on again.
    pub(crate) fn say_what_recovery_ended(&mut self, cx: &mut Context<Self>) {
        let two_factor_off = self.client.take_two_factor_turned_off();
        let passkeys_removed = self.client.take_passkeys_removed();
        if let Some(said) = after_recovery(two_factor_off, passkeys_removed) {
            self.show_toast_for(said, None, Some(Duration::from_secs(15)), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "http://127.0.0.1:7292";

    fn wrong_code() -> ClientError {
        ClientError::Refused(two_factor::WRONG_CODE.into())
    }

    #[test]
    fn a_recovery_code_says_all_it_ended() {
        assert_eq!(after_recovery(false, false), None);
        for (two_factor, passkeys) in [(true, true), (true, false), (false, true)] {
            let said = after_recovery(two_factor, passkeys).unwrap();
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
