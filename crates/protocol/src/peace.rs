//! Keeping the peace (beta slice 5b, docs/plans/2026-12-17-beta-slice5.md,
//! `moderation.v1`): slow mode, time-outs and a raid lockdown. The server enforces all
//! three; apps only show them.
//!
//! - `PUT /v1/channels/{id}/slow-mode` ([`SetSlowModeRequest`]): `204`; those with
//!   `SetSlowMode`. Members' apps hear of it as a directory change.
//! - `PUT /v1/workspaces/{id}/timeouts/{user}` ([`TimeOutRequest`]) and `DELETE` to lift
//!   it early: `204`; those with `TimeOut`, on someone they outrank. The person hears
//!   `moderation.you`.
//! - `PUT /v1/workspaces/{id}/lockdown` ([`LockdownRequest`]) and `DELETE` to lift it:
//!   `204`, `conflict` if it was started or lifted already; those with `Lockdown`.
//!   Everyone in the workspace hears `workspace.lockdown`.
//!
//! A post refused by these answers `timed_out` (with `until`), `forbidden` (someone who
//! joined in the hour before a lockdown), or `rate_limited` with the limit `slow_mode`
//! and `Retry-After`.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Shortest slow mode, in seconds (0 is off).
pub const SLOW_MODE_MIN_S: u32 = 5;
/// Longest slow mode, in seconds: 6 hours.
pub const SLOW_MODE_MAX_S: u32 = 21_600;
/// Every channel's slow mode is at least this while a lockdown lasts.
pub const LOCKDOWN_SLOW_MODE_S: u32 = 30;
/// Shortest time-out, in minutes.
pub const TIMEOUT_MIN_MINUTES: u32 = 5;
/// Longest time-out, in minutes: a week.
pub const TIMEOUT_MAX_MINUTES: u32 = 10_080;
/// Longest reason for a time-out or a lockdown, in characters.
pub const MAX_PEACE_REASON_CHARS: usize = 200;

/// Body of `PUT /v1/channels/{id}/slow-mode`: 0 (off), or
/// [`SLOW_MODE_MIN_S`]–[`SLOW_MODE_MAX_S`] seconds between one person's posts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSlowModeRequest {
    pub seconds: u32,
}

/// Body of `PUT /v1/workspaces/{id}/timeouts/{user}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeOutRequest {
    pub minutes: u32,
    #[serde(default)]
    pub reason: String,
}

/// Body of `PUT /v1/workspaces/{id}/lockdown`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockdownRequest {
    #[serde(default)]
    pub reason: String,
}

/// A lockdown going on: every invite paused, the last hour's joiners read-only, every
/// channel slowed to at least [`LOCKDOWN_SLOW_MODE_S`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockdownDto {
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Someone timed out, in `GET /v1/workspaces/{id}/timeouts` (those with `TimeOut`):
/// shown in the moderators' members list, not to everyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutDto {
    pub user: crate::http::UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// `GET /v1/workspaces/{id}/timeouts`: time-outs going on, ending soonest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutsResponse {
    pub timeouts: Vec<TimeoutDto>,
}
