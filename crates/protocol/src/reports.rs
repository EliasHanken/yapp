//! Reports (beta slice 5a, docs/plans/2026-12-17-beta-slice5.md, `moderation.v1`):
//! anyone may report a message they can read, or a person they share a workspace with,
//! to that workspace's moderators (or the server's admins), or a friend request waiting
//! on them, or how a workspace they're in looks (`look.v1`), to the server's admins. The
//! reporter learns nothing more; moderators see what was reported as it was then, and act
//! on it. A look is shown as it is now, and says whether it changed since.
//!
//! - `POST /v1/reports` ([`ReportRequest`]): `204`, also for a report already open.
//! - `GET /v1/workspaces/{id}/reports[?status=open|closed&before=<report id>]`
//!   ([`ReportsResponse`]): those with `WorkReports`, each shown a message report only
//!   if they can read its channel (or, when no moderator can, the admins and the owner);
//!   `GET /v1/admin/reports` the server's own, for instance admins.
//! - `POST /v1/reports/{id}/resolve` ([`ResolveReportRequest`]): `204`; every open report
//!   on the same message or person closes with it. `conflict` if it was closed already.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId, ReportId, UserId, WorkspaceId};

use crate::http::UserDto;
use crate::look::LookDto;

/// Longest note a reporter may add, in characters.
pub const MAX_REPORT_NOTE_CHARS: usize = 500;
/// Most report groups in a page of the queue.
pub const MAX_REPORTS_PAGE: usize = 50;

/// Why something was reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportReason {
    Spam,
    Harassment,
    Hate,
    Sexual,
    Violence,
    SelfHarm,
    /// Against the law: offered to the server's admins too.
    Illegal,
    Other,
    /// A reason a newer server knows.
    #[serde(other)]
    Unknown,
}

impl ReportReason {
    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ReportReason::Spam => "spam",
            ReportReason::Harassment => "harassment",
            ReportReason::Hate => "hate",
            ReportReason::Sexual => "sexual",
            ReportReason::Violence => "violence",
            ReportReason::SelfHarm => "self_harm",
            ReportReason::Illegal => "illegal",
            ReportReason::Other => "other",
            ReportReason::Unknown => "unknown",
        }
    }
}

/// A message to report: where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedMessage {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
}

/// A person to report, in a workspace you share with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedUser {
    pub user_id: UserId,
    pub workspace_id: WorkspaceId,
}

/// A friend request waiting on you (`friends.v1`), to report: the person who sent it.
/// Reports go to the server's admins (there may be no workspace in common), and
/// reporting also declines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedFriendRequest {
    pub user_id: UserId,
}

/// How a workspace you're in looks (`look.v1`): its name, icon and banner. Reports go to
/// the server's admins, as whoever runs the workspace may have chosen it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedLook {
    pub workspace_id: WorkspaceId,
}

/// Body of `POST /v1/reports`: a message, a person, a friend request or a workspace's look
/// (exactly one), and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<ReportedMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<ReportedUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friend_request: Option<ReportedFriendRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<ReportedLook>,
    #[serde(deserialize_with = "crate::strict::known")]
    pub reason: ReportReason,
    /// At most [`MAX_REPORT_NOTE_CHARS`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// To the server's admins instead of the workspace's moderators (something illegal,
    /// or about the server itself).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_instance: bool,
}

/// Where a report stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    Open,
    /// Something was done: the message deleted, the person removed or banned.
    Actioned,
    Dismissed,
    #[serde(other)]
    Unknown,
}

/// One person's report in a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportEntryDto {
    pub id: ReportId,
    /// `None` if their account is gone.
    pub reporter: Option<UserDto>,
    pub reason: ReportReason,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// A report of a friend request (in the server's queue): when the request was sent.
    /// The group's target is who sent it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "time::serde::rfc3339::option"
    )]
    pub friend_request_sent_at: Option<OffsetDateTime>,
    /// A report of a workspace's look: what they saw, oldest first. More than one if they
    /// reported it again after it changed; none 90 days after the report closed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<SeenLookDto>,
}

/// How a workspace looked and what it was called when someone reported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenLookDto {
    pub name: String,
    #[serde(default, skip_serializing_if = "LookDto::is_made_up")]
    pub look: LookDto,
}

/// A reported file, by name and size only: its bytes are never kept for a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFileDto {
    pub name: String,
    pub size: u64,
}

/// A reported message as it was when first reported, for moderators only. Kept until 90
/// days after the report closes, even if its author deletes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportSnapshotDto {
    /// `None` if their account is gone.
    pub author: Option<UserDto>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SnapshotFileDto>,
    /// The people its card named, by id as the bot gave them: an app names only those
    /// its moderator's own lists hold, as on the card.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<UserId>,
    /// The channels its card led to, likewise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChannelId>,
    #[serde(with = "time::serde::rfc3339")]
    pub sent_at: OffsetDateTime,
    /// Deleted since (by its author or a moderator).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted_since: bool,
}

/// A workspace whose look was reported, as it is now, for the server's admins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceLookDto {
    pub workspace_id: WorkspaceId,
    pub name: String,
    #[serde(default, skip_serializing_if = "LookDto::is_made_up")]
    pub look: LookDto,
    /// The look before this one, which those who may change it can put back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LookDto>,
    /// Its look or its name isn't what the first of these reports was about, while that's
    /// kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed_since: bool,
    /// Nobody there can change the look, or the name, until an admin of the server allows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub name_locked: bool,
}

/// Every open report on one message, on one person, or on one workspace's look: they're
/// acted on together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportGroupDto {
    /// The workspace; `None` for the server's own queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    /// Whom it's about: the message's author, or the person reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<UserDto>,
    pub status: ReportStatus,
    /// Oldest first.
    pub reports: Vec<ReportEntryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<ReportSnapshotDto>,
    /// The workspace whose look it's about; then there is no message and no `target`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<WorkspaceLookDto>,
}

/// A page of a queue, oldest open first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportsResponse {
    pub groups: Vec<ReportGroupDto>,
}

/// What resolving a report does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolveAction {
    /// Nothing: it was fine.
    Dismiss,
    DeleteMessage,
    /// Remove its author (or the person reported) from the workspace.
    Remove,
    /// Ban them, with `reason`.
    Ban,
    /// Take the workspace's look away, with its pictures and the look before it, and keep
    /// it from being changed until an admin of the server allows it (`look.v1`).
    TakeLookAway,
    #[serde(other)]
    Unknown,
}

/// Body of `POST /v1/reports/{id}/resolve`. The action runs with its own checks: a
/// moderator can't ban an admin from the queue either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveReportRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub action: ResolveAction,
    /// For a ban: shown to moderators, at most 200 characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

impl yapp_domain::Known for ReportReason {
    fn is_known(&self) -> bool {
        !matches!(self, ReportReason::Unknown)
    }
}

impl yapp_domain::Known for ResolveAction {
    fn is_known(&self) -> bool {
        !matches!(self, ResolveAction::Unknown)
    }
}
