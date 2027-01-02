//! Forums in the app (forum slice 1b): a new post queues like any message, with its
//! title, and goes out as a post; a forum's list reads from the cache
//! ([`crate::cache::PostView`]) and catches up a page at a time from the server.

use yapp_domain::{ChannelId, ClientMessageId, PostTitle};
use yapp_protocol::forum::ForumSort;
use yapp_protocol::http::AttachmentDto;

use crate::cache::{Draft, PostView};
use crate::client::{ClientHandle, checked_body};
use crate::error::{ClientError, Result};

/// What fetching a page of a forum brought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumPage {
    /// How many posts it listed.
    pub posts: usize,
    /// Pass to [`ClientHandle::load_forum_page`] for the next page; `None` on the last.
    pub next_cursor: Option<String>,
}

impl ClientHandle {
    /// Whether the server has forum channels (`forum.v1`): offer making one only then.
    pub fn server_has_forums(&self) -> bool {
        self.shared
            .server_forums
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Queue a new post in the forum `channel`, titled `title`, with `text`, files or
    /// both. Shown in the forum's list at once, pending, and sent when it can be, as
    /// messages are.
    pub async fn create_post(
        &self,
        channel: ChannelId,
        title: &str,
        text: &str,
        attachments: Vec<AttachmentDto>,
    ) -> Result<ClientMessageId> {
        let title =
            PostTitle::parse(title).map_err(|e| ClientError::InvalidMessage(e.to_string()))?;
        let body = checked_body(text, &attachments)?;
        let draft = Draft {
            body,
            attachments,
            reply_to: None,
            thread_root: None,
            also_in_channel: false,
            silent: false,
            // A post isn't held (Undo Send is for messages).
            held_until_ms: None,
            choice: None,
            post_title: Some(title.as_str().to_owned()),
        };
        self.enqueue(channel, draft).await
    }

    /// The forum `channel`'s posts held here, at most `limit`, by `sort`: what to show
    /// at once, online or not.
    pub fn forum_posts(
        &self,
        channel: ChannelId,
        sort: ForumSort,
        limit: usize,
    ) -> Result<Vec<PostView>> {
        self.shared.cache.forum_posts(channel, sort, limit)
    }

    /// Fetch a page of the forum `channel`'s posts by `sort` into the cache: the first
    /// page, or the one after `before` (the cursor the last page gave). The list changes
    /// as a channel's messages do (`ClientEvent::MessagesChanged`).
    pub async fn load_forum_page(
        &self,
        channel: ChannelId,
        sort: ForumSort,
        before: Option<&str>,
    ) -> Result<ForumPage> {
        let sh = &self.shared;
        let page = sh.api.forum_page(channel, sort, before).await?;
        let posts = page.posts.len();
        let mut messages = page.pinned;
        messages.extend(page.posts);
        let delta = sh.cache.apply_messages(messages).await?;
        sh.applied(&delta);
        Ok(ForumPage {
            posts,
            next_cursor: page.next_cursor,
        })
    }
}
