//! A workspace's docs (docs/plans/2026-12-27-docs.md, `docs.v1`): pages of Markdown that every
//! member reads.
//!
//! - `GET /v1/workspaces/{id}/docs` ([`DocsResponse`]): any member; without the texts. An app
//!   that doesn't name `docs.tree.v1` gets the pages, wherever they stand, and no folders.
//! - `POST /v1/workspaces/{id}/docs` ([`NewDocRequest`]): [`DocDto`]. Making, changing, moving
//!   and deleting are for those who may change the workspace's settings.
//! - `GET /v1/docs/{id}` ([`DocDto`]): any member of its workspace.
//! - `PUT /v1/docs/{id}` ([`SaveDocRequest`]): [`DocDto`]; `conflict` when the version it was
//!   written on isn't the newest.
//! - `DELETE /v1/docs/{id}` ([`DeleteDocQuery`]): `204`; its versions go with it, and
//!   everything inside it. `conflict` if that isn't as many as you say.
//! - `PUT /v1/docs/{id}/place` ([`MoveDocRequest`], `docs.tree.v1`): `204`.
//! - `GET /v1/docs/{id}/versions` ([`DocVersionsResponse`]): the kept ones, newest first.
//! - `GET /v1/docs/{id}/versions/{version}` ([`DocDto`]): the doc as it was then.
//!
//! A doc of a workspace you aren't in is `not_found`, as one that doesn't exist.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{DocId, DocKind, WorkspaceId};

use crate::http::UserDto;

/// A doc without its text, or one version of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSummaryDto {
    pub id: DocId,
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "DocKind::is_page")]
    pub kind: DocKind,
    /// What it stands in now; missing at the top of the workspace's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<DocId>,
    pub title: String,
    /// 1 for a new doc, and one more with each save.
    pub version: u32,
    /// Who saved this version; missing if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<UserDto>,
    #[serde(with = "time::serde::rfc3339")]
    pub changed_at: OffsetDateTime,
}

/// A doc with its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocDto {
    #[serde(flatten)]
    pub summary: DocSummaryDto,
    /// Markdown, as written. An app shows HTML in it as text.
    pub text: String,
}

/// Answer to `GET /v1/workspaces/{id}/docs`, by title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsResponse {
    pub docs: Vec<DocSummaryDto>,
    /// You may make, change and delete them.
    #[serde(default)]
    pub may_write: bool,
}

/// Answer to `GET /v1/docs/{id}/versions`, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocVersionsResponse {
    pub versions: Vec<DocSummaryDto>,
}

/// Body of `POST /v1/workspaces/{id}/docs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDocRequest {
    /// A [`yapp_domain::DocTitle`].
    pub title: String,
    /// A [`yapp_domain::DocText`]; none for a folder.
    #[serde(default)]
    pub text: String,
    /// Named only to a server with `docs.tree.v1`, like [`Self::parent`].
    #[serde(
        default,
        deserialize_with = "crate::strict::known",
        skip_serializing_if = "DocKind::is_page"
    )]
    pub kind: DocKind,
    /// What to make it in; missing for the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<DocId>,
}

/// Body of `PUT /v1/docs/{id}/place`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveDocRequest {
    /// What it goes into; `null` for the top.
    pub parent: Option<DocId>,
}

/// Query of `DELETE /v1/docs/{id}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteDocQuery {
    /// How many others stand in it, at any depth, as far as you see: what somebody was told
    /// before they said yes. An app from before trees says none.
    #[serde(default)]
    pub inside: usize,
}

/// Body of `PUT /v1/docs/{id}`: replaces both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveDocRequest {
    pub title: String,
    pub text: String,
    /// The version this was written on.
    pub version: u32,
}
