//! Passkeys (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md): signing in with Touch ID,
//! Windows Hello or a security key, through a page of the server's in the person's own
//! browser that hands back to the app.
//!
//! The app makes a random secret and keeps it, listens on a free port of `127.0.0.1`, and
//! starts a page with [`HandBack`]: the secret's SHA-256 and the port. It opens the page's
//! address in the browser. When the passkey was accepted, the page posts a form with two
//! fields to `http://127.0.0.1:<port>`[`HAND_BACK_PATH`]: `code`, and `server`, the address
//! of the server that made the page. If that's the server the app is connected to, it
//! finishes with the code and its secret ([`FinishPasskeyRequest`]); a code from any other,
//! or with no `server`, is dropped and goes nowhere. A page works once, for
//! [`PAGE_SECONDS`]; a code once, for [`CODE_SECONDS`].
//!
//! `server` is the server's public address from its own settings, never what a request
//! called it, written as the URL standard writes an origin: scheme, lower-case host, and
//! the port unless it's the scheme's usual one. The app compares it with its own server's
//! address as an origin, so `https://Chat.example.org:443/` is the same and
//! `http://127.0.0.1:7171` isn't `http://localhost:7171`. So passkeys work only in an app
//! connected through that address, not through another name of the same server.
//!
//! Signing in (no session):
//! - `GET /v1/sign-in` ([`SignInOptions`]) says whether to offer it. An older server
//!   answers `404`: it doesn't have it.
//! - `POST /v1/passkeys/pages` ([`HandBack`]) answers [`PasskeyPageResponse`].
//! - `POST /v1/passkeys/finish` ([`FinishPasskeyRequest`]) answers a
//!   [`crate::http::LoginResponse`]. No two-step code is asked: a passkey is the device
//!   and the person's finger, face or PIN.
//!
//! Your own passkeys (a session):
//! - `GET /v1/account/passkeys` ([`PasskeysResponse`]);
//! - `POST /v1/account/passkeys/pages` ([`AddPasskeyRequest`], with the password and, if
//!   it's on, the two-step code) answers [`PasskeyPageResponse`];
//! - `POST /v1/account/passkeys/finish` ([`FinishPasskeyRequest`]), from the session that
//!   started it: `201` with the new [`PasskeyDto`];
//! - `PATCH /v1/account/passkeys/{id}` ([`RenamePasskeyRequest`]);
//! - `POST /v1/account/passkeys/{id}/remove` ([`RemovePasskeyRequest`], with the
//!   password): `204`.
//!
//! What takes a password shares the password-change rate limit; starting a sign-in page
//! shares the per-address limit of signing in. Every change reaches the person's devices
//! as `passkeys.changed`.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::PasskeyId;

use crate::http::Redacted;

/// The most passkeys one account may have for the domain the server uses now.
pub const MAX_PASSKEYS: usize = 10;
/// Longest passkey name, in characters (the display-name rule otherwise).
pub const MAX_NAME_CHARS: usize = 40;
/// What a new passkey is called until its owner names it.
pub const DEFAULT_NAME: &str = "Passkey";
/// How long a page may be used after the app started it.
pub const PAGE_SECONDS: u64 = 5 * 60;
/// How long the app has to finish after the page handed back.
pub const CODE_SECONDS: u64 = 60;
/// Where on the app's loopback address the page posts its code.
pub const HAND_BACK_PATH: &str = "/passkey";

/// How this server lets people sign in, besides with a password (`GET /v1/sign-in`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInOptions {
    #[serde(default)]
    pub passkeys: bool,
}

/// Where a page hands back to, and what proves the app that finishes started it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandBack {
    /// SHA-256 of the app's secret as it sends it later, base64url without padding.
    pub challenge: String,
    /// The port of `127.0.0.1` the app listens on, 1024 or higher.
    pub port: u16,
}

/// Body of `POST /v1/account/passkeys/pages`: the password, so a session alone can't.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddPasskeyRequest {
    pub password: String,
    /// The two-step code, if two-step sign-in is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub hand_back: HandBack,
}

impl std::fmt::Debug for AddPasskeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddPasskeyRequest")
            .field("password", &Redacted)
            .field("code", &Redacted)
            .field("hand_back", &self.hand_back)
            .finish()
    }
}

/// The page to open in the person's browser. Its address is a secret while it lasts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasskeyPageResponse {
    pub url: String,
    pub expires_in_s: u64,
}

impl std::fmt::Debug for PasskeyPageResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasskeyPageResponse")
            .field("url", &Redacted)
            .field("expires_in_s", &self.expires_in_s)
            .finish()
    }
}

/// The code the page handed back, and the secret whose hash started the page.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishPasskeyRequest {
    pub code: String,
    pub secret: String,
}

impl std::fmt::Debug for FinishPasskeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinishPasskeyRequest")
            .field("code", &Redacted)
            .field("secret", &Redacted)
            .finish()
    }
}

/// One of your passkeys. Never its key: that's of use to nobody but the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasskeyDto {
    pub id: PasskeyId,
    pub name: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_used_at: Option<OffsetDateTime>,
    /// It was made for the domain this server uses now. One that wasn't can't sign in
    /// any more, only be removed.
    pub works: bool,
}

/// `GET /v1/account/passkeys`: oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasskeysResponse {
    pub passkeys: Vec<PasskeyDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenamePasskeyRequest {
    pub name: String,
}

/// Body of `POST /v1/account/passkeys/{id}/remove`: the password, so a session alone
/// can't.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovePasskeyRequest {
    pub password: String,
}

impl std::fmt::Debug for RemovePasskeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemovePasskeyRequest")
            .field("password", &Redacted)
            .finish()
    }
}
