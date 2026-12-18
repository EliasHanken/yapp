//! Your account's end (`account.v1`, beta slice 7): asking for it to be deleted.
//! `POST /v1/account/delete` takes your password and your username typed, revokes every
//! session at once and answers when the account will go; signing in before then cancels
//! it (`LoginResponse::deletion_cancelled`).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::http::Redacted;

/// `POST /v1/account/delete`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteAccountRequest {
    /// Your password: whoever has your session at an unlocked computer doesn't have it.
    pub password: String,
    /// Your username, typed to confirm (any case).
    pub username: String,
    /// Also delete every message you wrote, after the account is gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete_messages: bool,
}

impl std::fmt::Debug for DeleteAccountRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeleteAccountRequest")
            .field("password", &Redacted)
            .field("username", &self.username)
            .field("delete_messages", &self.delete_messages)
            .finish()
    }
}

/// The answer to [`DeleteAccountRequest`]: every session is revoked, and the account is
/// deleted at `delete_at` unless you sign in before then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteAccountResponse {
    #[serde(with = "time::serde::rfc3339")]
    pub delete_at: OffsetDateTime,
}
