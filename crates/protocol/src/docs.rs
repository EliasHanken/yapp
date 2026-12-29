//! A workspace's docs (docs/plans/2026-12-27-docs.md, `docs.v1`): pages of Markdown that every
//! member reads, unless a doc says that only some do (`docs.access.v1`). One you don't see is
//! answered as one that doesn't exist, everywhere.
//!
//! - `GET /v1/workspaces/{id}/docs` ([`DocsResponse`]): any member; without the texts. An app
//!   that doesn't name `docs.tree.v1` gets the pages, wherever they stand, and no folders.
//! - `POST /v1/workspaces/{id}/docs` ([`NewDocRequest`]): [`DocDto`]. Making, changing, moving
//!   and deleting are for those who may change the workspace's settings, unless the doc, or
//!   what it's in, says who may. The first and the last two change what it's in as well.
//! - `GET /v1/docs/{id}` ([`DocDto`]): whoever sees it. With what's being typed in it.
//! - `PUT /v1/docs/{id}` ([`SaveDocRequest`]): [`DocDto`]; `conflict` when somebody saved another
//!   version since the one it was written on.
//! - `DELETE /v1/docs/{id}` ([`DeleteDocQuery`]): `204`; everything inside it goes along.
//!   `conflict` if that isn't as many as you say. Nobody sees it any more, but it's kept for
//!   [`yapp_domain::DOC_BIN_DAYS`] days in the bin.
//! - `GET /v1/workspaces/{id}/docs/bin` ([`DocBinResponse`]): the deleted docs you may restore,
//!   which are those you might delete where they stood.
//! - `POST /v1/docs/{id}/restore`: `204`. It comes back from the bin with everything that was
//!   deleted with it, where it was and for whom it was. If that place is gone it stands at the
//!   top, for the owner and admins only until one of them says otherwise.
//! - `PUT /v1/docs/{id}/place` ([`MoveDocRequest`], `docs.tree.v1`): `204`.
//! - `GET` and `PUT /v1/docs/{id}/access` ([`DocAccessResponse`], [`SetDocAccessRequest`],
//!   `docs.access.v1`): for those who may change the workspace's settings, and that doc.
//!   `conflict` when someone set it since the version you name. It counts against the limit
//!   `roles`.
//! - `GET /v1/docs/{id}/versions` ([`DocVersionsResponse`]): the kept ones, newest first. For
//!   those who may change the doc, as is the next one; `forbidden` to others who see it.
//! - `GET /v1/docs/{id}/versions/{version}` ([`DocDto`]): the doc as it was then.
//! - `POST /v1/docs/{id}/pictures` (`docs.pictures.v1`), the file as the body: `201` and a
//!   [`DocPictureDto`]. For those who may change the doc, which must be a page. PNG, JPEG, GIF
//!   and WebP, no larger than an attachment may be, and against the same limit, `uploads`. The
//!   server takes out what a camera hides in it.
//! - `GET /v1/docs/{id}/pictures/{picture}`: the file, for whoever sees that doc. One that the
//!   doc doesn't show now, only an old version, is `not_found` to those who can't change it.
//!
//! In a text a picture is `![what it shows](yapp:<id>)` ([`picture_address`]). One that no kept
//! version names is deleted, a day after it was sent at the earliest; the others go with the doc.
//!
//! A doc of a workspace you aren't in is `not_found`, as one that doesn't exist.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{DocChangers, DocId, DocKind, DocPictureId, RoleId, UserId, WorkspaceId};

use crate::agents::AgentHereDto;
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
    /// Only some of those who see what it's in see it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// Whether you may change it, and what's in it. Not said of an old version, nor by a server
    /// without `docs.access.v1`: [`DocsResponse::may_write`] holds for every doc there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_change: Option<bool>,
    /// Whether you may delete it, if you may also change its place and delete what's in it: you
    /// made it, or you manage the workspace. Not said where [`Self::may_change`] isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_delete: Option<bool>,
    pub title: String,
    /// 1 for a new doc, and one more with each save.
    pub version: u32,
    /// Who saved this version, or wrote in it last; missing if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<UserDto>,
    #[serde(with = "time::serde::rfc3339")]
    pub changed_at: OffsetDateTime,
    /// Everybody who wrote since the version before, if that's more than `changed_by`: them first,
    /// and no more than [`MAX_AUTHORS_NAMED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<UserDto>,
    /// How many wrote besides `authors`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_authors: u32,
}

/// A doc that was deleted and can be restored, with everything that was deleted with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocInBinDto {
    /// `parent` is what it goes back into, and missing where that isn't there any more, too.
    pub doc: DocSummaryDto,
    /// How many others that you see come back with it.
    pub inside: usize,
    /// It can't go back to where it was: that isn't there any more, or is too deep by now. It
    /// would stand at the top then, for the owner and admins only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub place_gone: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub deleted_at: OffsetDateTime,
    /// Missing if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_by: Option<UserDto>,
}

/// `GET /v1/workspaces/{id}/docs/bin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocBinResponse {
    /// Deleted last first. Each goes for good [`yapp_domain::DOC_BIN_DAYS`] days after it was
    /// deleted.
    pub docs: Vec<DocInBinDto>,
}

/// How many of those who wrote a version are named.
pub const MAX_AUTHORS_NAMED: usize = 3;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A doc with its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocDto {
    #[serde(flatten)]
    pub summary: DocSummaryDto,
    /// Markdown, as written. An app shows HTML in it as text.
    pub text: String,
    /// Of the newest edit in it ([`crate::docs_live`]), for [`SaveDocRequest::number`]: the text may
    /// say more than its version. Missing for a folder and an old version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
}

/// Answer to `GET /v1/workspaces/{id}/docs`, by title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsResponse {
    pub docs: Vec<DocSummaryDto>,
    /// You may make, change and delete them.
    #[serde(default)]
    pub may_write: bool,
    /// Whether you may say who sees and changes them, each that you may change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_set_access: Option<bool>,
}

/// Answer to `GET /v1/docs/{id}/versions`, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocVersionsResponse {
    pub versions: Vec<DocSummaryDto>,
    /// The doc says something else by now than the newest of them: a version of that is made when
    /// writing pauses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed_since: bool,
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
    /// The [`DocDto::number`] this was written on. Without it, it's refused if anything was typed
    /// since that version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
}

/// Answer of `GET` and `PUT /v1/docs/{id}/access`: what's said on the doc itself. It's seen only
/// by those who also see all it's in, and always by the owner and admins, who aren't listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocAccessResponse {
    /// Goes up with every change to it, for [`SetDocAccessRequest::from`].
    pub version: i32,
    /// Everyone who sees what it's in sees it.
    pub everyone: bool,
    /// The roles that see it, when not everyone does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleId>,
    /// The people who see it by name, when not everyone does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<UserDto>,
    #[serde(default, skip_serializing_if = "DocChangers::is_as_above")]
    pub changers: DocChangers,
    /// The roles that change it, when only some do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_roles: Vec<RoleId>,
    /// The people who change it by name, when only some do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_people: Vec<UserDto>,
    /// The agents that read it (`agents.v1`), as their owners let them in here or into something
    /// it's in. Not part of what's set with it: see [`crate::agents`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<AgentHereDto>,
}

/// Body of `PUT /v1/docs/{id}/access`: replaces all of it. Whoever sets it is added by name
/// where only some are named and they wouldn't be among them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetDocAccessRequest {
    /// The [`DocAccessResponse::version`] you're changing.
    pub from: i32,
    pub everyone: bool,
    /// None when everyone sees it. Not Everyone's own role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<UserId>,
    #[serde(
        default,
        deserialize_with = "crate::strict::known",
        skip_serializing_if = "DocChangers::is_as_above"
    )]
    pub changers: DocChangers,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_roles: Vec<RoleId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_people: Vec<UserId>,
}

/// A picture for a doc, as the server keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocPictureDto {
    pub id: DocPictureId,
    pub width: u32,
    pub height: u32,
}

/// What a doc's text calls a picture of its own.
pub fn picture_address(picture: DocPictureId) -> String {
    format!("yapp:{picture}")
}

/// The picture that `address` is of, if it's written as [`picture_address`] writes it.
pub fn picture_at(address: &str) -> Option<DocPictureId> {
    let id = address.strip_prefix("yapp:")?.parse().ok()?;
    (picture_address(id) == address).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_has_one_address_and_nothing_else_is_one() {
        let id = DocPictureId::new();
        assert_eq!(picture_at(&picture_address(id)), Some(id));
        for other in [
            format!("yapp:{}", id.to_string().to_uppercase()),
            format!("yapp: {id}"),
            format!("https://yapp.example/{id}"),
            id.to_string(),
            "yapp:".to_owned(),
        ] {
            assert_eq!(picture_at(&other), None, "{other}");
        }
    }
}
