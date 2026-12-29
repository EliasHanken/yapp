//! Two-step sign-in (`two_factor.v1`, docs/plans/2026-12-19-two-factor.md): a 6-digit
//! code from an authenticator app after the password. Signing in with it is
//! [`ClientHandle::login`]'s `code`; this is turning it on and off, and the code as
//! people type it.
//!
//! The setup secret ([`TwoFactorSetup`]) is never logged or kept here: its `Debug` is
//! redacted, and the app holds it only while it's shown.

use std::sync::atomic::Ordering;

use time::OffsetDateTime;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::two_factor::{
    TwoFactorDisableRequest, TwoFactorEnableRequest, TwoFactorSetup, TwoFactorSetupRequest,
};

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// How many digits a code has.
pub const CODE_DIGITS: usize = 6;

/// What a wrong, expired or used code says.
pub const WRONG_CODE: &str =
    "That code didn't work. Codes change every 30 seconds; try the current one.";

/// What a code that isn't 6 digits says, before it's sent.
pub const NOT_A_CODE: &str = "Enter the 6-digit code from your authenticator app.";

/// The code as the server takes it: `typed` without its spaces (apps show `123 456`),
/// if what's left is exactly 6 digits.
pub fn code(typed: &str) -> Option<String> {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    (digits.len() == CODE_DIGITS && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// [`code`], or the words for one that isn't.
pub(crate) fn checked_code(typed: &str) -> Result<String> {
    code(typed).ok_or_else(|| ClientError::Refused(NOT_A_CODE.into()))
}

/// A wrong password says so; the rest as usual.
pub(crate) fn password_error(e: ApiError) -> ClientError {
    match e {
        ApiError::Status {
            code: ErrorCode::WrongPassword,
            ..
        } => ClientError::WrongPassword,
        other => other.into(),
    }
}

impl ClientHandle {
    /// Whether the server has two-step sign-in (`two_factor.v1`), as of the last
    /// connection: offer it only then; false until connected once.
    pub fn server_has_two_factor(&self) -> bool {
        self.shared.server_two_factor.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has it, for an app's tests
    /// with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_two_factor(&self, has: bool) {
        self.shared.server_two_factor.store(has, Ordering::Relaxed);
    }

    /// Asked of a server without it, nothing is sent.
    fn need_two_factor(&self) -> Result<()> {
        match self.server_has_two_factor() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// When two-step sign-in was turned on for this account; `None` while it's off.
    pub async fn two_factor_status(&self) -> Result<Option<OffsetDateTime>> {
        self.need_two_factor()?;
        Ok(self.shared.api.two_factor_status().await?.enabled_at)
    }

    /// Start turning it on, with the account's `password`: a new secret for the
    /// authenticator app, to show as a QR code and as a key to type. It counts only
    /// once [`Self::two_factor_enable`] gets a code from it; asking again replaces it.
    /// Already on is [`ClientError::Refused`].
    pub async fn two_factor_setup(&self, password: &str) -> Result<TwoFactorSetup> {
        self.need_two_factor()?;
        let req = TwoFactorSetupRequest {
            password: password.to_owned(),
        };
        self.shared
            .api
            .two_factor_setup(&req)
            .await
            .map_err(password_error)
    }

    /// Turn it on with a `code` from the new secret, which shows the authenticator app
    /// has it. A wrong one is [`ClientError::Refused`] with [`WRONG_CODE`].
    pub async fn two_factor_enable(&self, code: &str) -> Result<()> {
        self.need_two_factor()?;
        let req = TwoFactorEnableRequest {
            code: checked_code(code)?,
        };
        Ok(self.shared.api.two_factor_enable(&req).await?)
    }

    /// Turn it off, with the account's `password` and a current `code`.
    pub async fn two_factor_disable(&self, password: &str, code: &str) -> Result<()> {
        self.need_two_factor()?;
        let req = TwoFactorDisableRequest {
            password: password.to_owned(),
            code: checked_code(code)?,
        };
        self.shared
            .api
            .two_factor_disable(&req)
            .await
            .map_err(password_error)
    }

    /// Signing in with a recovery code just now turned two-step sign-in off (the phone
    /// may be what was lost): say so, once. Then `false`.
    pub fn take_two_factor_turned_off(&self) -> bool {
        self.shared
            .two_factor_turned_off
            .swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_six_digits_and_its_spaces_dont_count() {
        assert_eq!(code("123456").as_deref(), Some("123456"));
        assert_eq!(code("123 456").as_deref(), Some("123456"));
        assert_eq!(code(" 12 34 56 ").as_deref(), Some("123456"));
        assert_eq!(code("12345"), None, "too short");
        assert_eq!(code("1234567"), None, "too long");
        assert_eq!(code("12345a"), None, "letters");
        assert_eq!(code("１２３４５６"), None, "only ASCII digits");
        assert_eq!(code("123-456"), None);
        assert_eq!(code(""), None);
    }

    #[test]
    fn a_code_that_isnt_one_is_refused_in_words_before_its_sent() {
        let e = checked_code("12").unwrap_err();
        assert!(matches!(e, ClientError::Refused(ref m) if m == NOT_A_CODE));
    }
}
