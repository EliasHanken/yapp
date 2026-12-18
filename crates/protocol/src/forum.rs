//! Forum channels (`forum.v1`, docs/plans/2026-12-17-forum.md): a forum holds posts,
//! each a thread root with a title, listed by recent activity.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{AttachmentId, ClientMessageId, MessageId};

use crate::http::{GifChoice, MessageDto};

/// The most posts one page of a forum lists.
pub const MAX_FORUM_PAGE: usize = 50;

/// On a post's root (a message in a forum that isn't in a thread): what makes it a post.
/// Only forum channels' messages carry it, and an app without `forum.v1` never keeps
/// those (it hides the channel), nor gets them in search, pins or saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumPostDto {
    /// 1 to 100 characters on one line; `None` only once the post is deleted, as a
    /// title can be the offending part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When it was posted or last replied to, whichever is later: the list's order.
    /// Edits don't count.
    #[serde(with = "time::serde::rfc3339")]
    pub last_activity_at: OffsetDateTime,
}

/// Body of `POST /v1/channels/{id}/posts`: a new post in a forum. Its body is a message
/// like any (text, files, a GIF, a quote); it takes the channel's next seq, and replies
/// go in its thread (`thread_root` on [`crate::http::PostMessageRequest`]). Idempotent
/// on `(author, client_message_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePostRequest {
    pub client_message_id: ClientMessageId,
    /// [`yapp_domain::PostTitle`]: 1 to 100 characters, one line.
    pub title: String,
    /// May be blank when the post carries files or a GIF.
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<AttachmentId>,
    /// A message in this forum it quotes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif: Option<GifChoice>,
}

/// How `GET /v1/channels/{id}/posts` orders a forum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForumSort {
    /// The most recently active first (posted or replied to).
    #[default]
    Activity,
    /// The newest posts first.
    New,
}

/// `GET /v1/channels/{id}/posts[?sort=activity|new][&before=<cursor>][&limit=]`: a page
/// of a forum's posts (at most [`MAX_FORUM_PAGE`]), each the root with its thread
/// summary and [`ForumPostDto`]. A deleted post is listed only while it has replies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumPageResponse {
    /// Pinned posts, on the first page only (forum slice 3; empty until then).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<MessageDto>,
    pub posts: Vec<MessageDto>,
    /// Pass as `before` for the next page; `None` on the last. Opaque. A page by
    /// activity leaves out posts active since the first page was read: the live
    /// `thread.updated` and `message.created` frames already moved them to the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}
