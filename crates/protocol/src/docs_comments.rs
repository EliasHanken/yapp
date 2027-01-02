//! Comments on a doc, and mentions in docs and comments
//! ([`DOCS_COMMENTS`](crate::version::DOCS_COMMENTS), docs/plans/2026-12-27-docs.md, slices 15
//! and 16). Goes with [`crate::docs_live`]: a comment's words are found by the edits' numbers.
//!
//! - `GET /v1/docs/{id}/comments` answers [`DocCommentsResponse`]; `POST` takes
//!   [`NewDocCommentRequest`] and answers [`NewDocCommentResponse`]. For everyone who sees the
//!   page; writing one not while timed out. Sent again with the same id, it's there once.
//! - `PUT /v1/docs/{id}/comments/{thread}/done` takes [`DocThreadDoneRequest`].
//! - `DELETE /v1/docs/{id}/comments/{comment}`: its author's, or anyone's for who may manage the
//!   workspace's settings and change the page. With the first of a thread go its answers.
//! - Whoever has the page open is told `doc.comments` when any of this changes, and asks again.
//! - `GET /v1/docs/{id}/cant-see?names=a,b` answers [`CantSeeResponse`].
//! - `GET /v1/account/doc-mentions` answers [`DocMentionsResponse`], and
//!   `PUT /v1/account/doc-mentions/{id}` takes [`DocMentionDoneRequest`]. `doc.mentions` says that
//!   the answer is another one now.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{DocCommentId, DocId, DocMentionId, WorkspaceId};

use crate::docs_live::DocSelection;
use crate::http::UserDto;

/// Everything said about a page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocCommentsResponse {
    /// The places are in the text after this edit.
    pub number: u64,
    /// The oldest first.
    pub threads: Vec<DocThreadDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocThreadDto {
    /// Its first comment's.
    pub id: DocCommentId,
    /// The words it's about. `None`: it's about the page, or its words are gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DocSelection>,
    /// What they were when it began, and "" if it was always about the page. To someone who may
    /// not change the page they're what's there now, and "" once they're gone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub words: String,
    /// Since when it's closed.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub done_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_by: Option<UserDto>,
    /// The oldest first; there's always one.
    pub comments: Vec<DocCommentDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocCommentDto {
    pub id: DocCommentId,
    /// `None` if their account is gone and took what they said along: the text is "Deleted" then,
    /// kept for what others answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<UserDto>,
    pub text: String,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// Whoever asked may delete it.
    #[serde(default)]
    pub may_delete: bool,
}

/// A comment to add. In a `thread`, or a new one `about` some words, or about the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDocCommentRequest {
    /// Made up by the app.
    pub id: DocCommentId,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<DocCommentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<DocWords>,
}

/// Some words of a page, in the text after the edit `on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocWords {
    pub on: u64,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDocCommentResponse {
    /// People it mentions who can't see the page, and so aren't told.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cant_see: Vec<UserDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocThreadDoneRequest {
    pub done: bool,
}

/// `GET /v1/docs/{id}/cant-see`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CantSeeQuery {
    /// Usernames with commas between them, 50 at the most.
    pub names: String,
}

/// Of the names asked about, the members of the workspace who can't see the page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CantSeeResponse {
    pub people: Vec<UserDto>,
}

/// Where you were mentioned in docs you see, the newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocMentionsResponse {
    pub mentions: Vec<DocMentionDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocMentionDto {
    pub id: DocMentionId,
    pub doc_id: DocId,
    pub workspace_id: WorkspaceId,
    /// The doc's title now.
    pub title: String,
    /// The thread it's in; `None`: it's in the page itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<DocCommentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<UserDto>,
    /// The line it's in, as it was then.
    pub line: String,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocMentionDoneRequest {
    pub done: bool,
}
