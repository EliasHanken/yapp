//! Your account's data and its end (`account.v1`, beta slice 7).
//!
//! Export: `POST /v1/account/export` takes your password and starts building a zip of
//! your data in the background; `GET /v1/account/export` says how it's going, an
//! `account.export` frame says when it's ready (or failed), and
//! `GET /v1/account/export/download` sends the zip, to your own sessions only, for 7
//! days.
//!
//! Deletion: `POST /v1/account/delete` takes your password and your username typed,
//! revokes every session at once and answers when the account will go; signing in
//! before then cancels it (`LoginResponse::deletion_cancelled`). A server with
//! [`ACCOUNT_COMMENTS`](crate::version::ACCOUNT_COMMENTS) deletes comments in docs too.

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
    /// And every comment they wrote in docs: only with `delete_messages`, only if the app said
    /// so before they asked, and only to a server with
    /// [`ACCOUNT_COMMENTS`](crate::version::ACCOUNT_COMMENTS). Others refuse it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete_comments: bool,
}

impl std::fmt::Debug for DeleteAccountRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeleteAccountRequest")
            .field("password", &Redacted)
            .field("username", &self.username)
            .field("delete_messages", &self.delete_messages)
            .field("delete_comments", &self.delete_comments)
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

/// `POST /v1/account/export`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// Your password: whoever has your session at an unlocked computer doesn't have it.
    pub password: String,
}

impl std::fmt::Debug for ExportRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportRequest")
            .field("password", &Redacted)
            .finish()
    }
}

/// Your latest export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExportDto {
    /// Being built; an `account.export` frame says when that's done.
    Building {
        #[serde(with = "time::serde::rfc3339")]
        requested_at: OffsetDateTime,
    },
    /// Ready to download until `expires_at`: `size` bytes.
    Ready {
        #[serde(with = "time::serde::rfc3339")]
        requested_at: OffsetDateTime,
        #[serde(with = "time::serde::rfc3339")]
        ready_at: OffsetDateTime,
        #[serde(with = "time::serde::rfc3339")]
        expires_at: OffsetDateTime,
        size: u64,
    },
    /// Building it failed; ask again (a failed one doesn't count against the day).
    Failed {
        #[serde(with = "time::serde::rfc3339")]
        requested_at: OffsetDateTime,
    },
    /// A state a newer server knows.
    #[serde(other)]
    Unknown,
}

/// The answer to `GET` and `POST /v1/account/export`: your latest export, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountExportResponse {
    pub export: Option<ExportDto>,
}
