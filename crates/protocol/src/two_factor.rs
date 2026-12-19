//! Two-step sign-in (`two_factor.v1`, docs/plans/2026-12-19-two-factor.md): a 6-digit
//! code from an authenticator app (TOTP, RFC 6238: SHA-1, 30 s) after the password.
//!
//! - `GET /v1/account/two-factor` says whether it's on ([`TwoFactorStatus`]).
//! - `POST /v1/account/two-factor/setup` takes the password and answers a new secret
//!   ([`TwoFactorSetup`]), kept waiting until a code from it turns it on; it replaces any
//!   setup not finished. `409 conflict` when it's on already.
//! - `POST /v1/account/two-factor/enable` takes a code from that secret and turns it on.
//! - `POST /v1/account/two-factor/disable` takes the password and a current code.
//!
//! `enable` and `disable` answer the new [`TwoFactorStatus`]. Setting up, turning on and
//! turning off share the password-change rate limit.
//!
//! Signing in to an account with it on takes [`crate::http::LoginRequest::code`]; a
//! recovery code turns it off (`two_factor_turned_off` in the login response).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::http::Redacted;

/// Whether two-step sign-in is on (`GET /v1/account/two-factor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwoFactorStatus {
    /// When it was turned on; `None` while it's off (a setup not finished is off).
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub enabled_at: Option<OffsetDateTime>,
}

/// Body of `POST /v1/account/two-factor/setup`: the password, so a session alone can't.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorSetupRequest {
    pub password: String,
}

impl std::fmt::Debug for TwoFactorSetupRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwoFactorSetupRequest")
            .field("password", &Redacted)
            .finish()
    }
}

/// A new secret for the authenticator app, said once. The app shows it as a QR code of
/// `uri` and as `secret` to type; neither is logged or kept after setup.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwoFactorSetup {
    /// Base32 (RFC 4648, no padding), 32 characters: 160 random bits.
    pub secret: String,
    /// `otpauth://totp/YAPP:<username>?secret=…&issuer=YAPP&algorithm=SHA1&digits=6&period=30`.
    pub uri: String,
}

impl std::fmt::Debug for TwoFactorSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwoFactorSetup")
            .field("secret", &Redacted)
            .field("uri", &Redacted)
            .finish()
    }
}

/// Body of `POST /v1/account/two-factor/enable`: a code from the new secret, which shows
/// the authenticator has it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorEnableRequest {
    pub code: String,
}

impl std::fmt::Debug for TwoFactorEnableRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwoFactorEnableRequest")
            .field("code", &Redacted)
            .finish()
    }
}

/// Body of `POST /v1/account/two-factor/disable`: the password and a current code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorDisableRequest {
    pub password: String,
    pub code: String,
}

impl std::fmt::Debug for TwoFactorDisableRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwoFactorDisableRequest")
            .field("password", &Redacted)
            .field("code", &Redacted)
            .finish()
    }
}
