//! A forum's posts as this device holds them (forum slice 1b): each post is a cached
//! root message with a `forum_posts` row (its title, and when it last moved), or, not
//! sent yet, with `messages.post_title`. The list is a query over them, so a forum
//! opened before reads offline in either order.

use rusqlite::{Connection, OptionalExtension as _, params};
use yapp_domain::{ChannelId, ClientMessageId, MessageBody, PostTitle};
use yapp_protocol::forum::ForumSort;
use yapp_protocol::http::{MessageDto, UserDto};

use super::codec::{blob, unix_ms};
use super::view::{SELECT_ROWS, map_row};
use super::{Cache, Draft, MessageView};
use crate::error::Result;

/// One post in a forum's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostView {
    /// The post's first message, with its thread's summary.
    pub root: MessageView,
    /// `None` once the post is deleted (it's listed only while it has replies).
    pub title: Option<String>,
    /// When it was posted or last replied to (ms since the epoch): the list's order.
    pub last_activity_ms: i64,
}

/// Every post held in `?1`: a root with a `forum_posts` row, or one not sent yet with a
/// title; a deleted one only while its thread has replies. Its activity is the later of
/// what the server last said and its thread's last reply (`thread.updated` brings that
/// first). `?2` is the limit.
macro_rules! posts_sql {
    ($order:literal) => {
        concat!(
            "SELECT m.local_id, \
             CASE WHEN fp.root_id IS NOT NULL THEN fp.title ELSE m.post_title END, \
             max(coalesce(fp.last_activity_at_ms, m.created_at_ms), \
                 coalesce(t.last_reply_at_ms, 0)) AS activity \
             FROM messages m \
             LEFT JOIN forum_posts fp ON fp.root_id = m.id \
             LEFT JOIN threads t ON t.root_id = m.id \
             WHERE m.channel_id = ?1 AND m.thread_root IS NULL \
             AND (fp.root_id IS NOT NULL OR m.post_title IS NOT NULL) \
             AND (NOT m.deleted OR coalesce(t.reply_count, 0) > 0) \
             ORDER BY ",
            $order,
            " LIMIT ?2"
        )
    };
}

const BY_ACTIVITY: &str = posts_sql!("activity DESC, m.local_id DESC");
/// Not sent yet is newest.
const BY_NEW: &str = posts_sql!("m.seq IS NULL DESC, m.seq DESC, m.local_id DESC");

/// Keep what `m` says of its post, if it's one: its title (as of its revision) and its
/// activity (which only moves forward). Returns whether anything changed.
pub(super) fn store_post(conn: &Connection, m: &MessageDto) -> Result<bool> {
    let Some(post) = &m.forum_post else {
        return Ok(false);
    };
    let changed = conn.execute(
        "INSERT INTO forum_posts (root_id, channel_id, title, last_activity_at_ms, rev)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (root_id) DO UPDATE SET
             title = CASE WHEN excluded.rev >= forum_posts.rev THEN excluded.title
                          ELSE forum_posts.title END,
             last_activity_at_ms = max(forum_posts.last_activity_at_ms,
                                       excluded.last_activity_at_ms),
             rev = max(forum_posts.rev, excluded.rev)
         WHERE excluded.last_activity_at_ms > forum_posts.last_activity_at_ms
            OR (excluded.rev >= forum_posts.rev AND excluded.title IS NOT forum_posts.title)",
        params![
            blob(m.id.as_uuid()),
            blob(m.channel_id.as_uuid()),
            post.title,
            unix_ms(post.last_activity_at),
            m.rev as i64
        ],
    )?;
    Ok(changed > 0)
}

impl Cache {
    /// `channel`'s posts held here, at most `limit`, by `sort`.
    pub fn forum_posts(
        &self,
        channel: ChannelId,
        sort: ForumSort,
        limit: usize,
    ) -> Result<Vec<PostView>> {
        let sql = match sort {
            ForumSort::Activity => BY_ACTIVITY,
            ForumSort::New => BY_NEW,
        };
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let over = self.inner.over.now();
        self.inner.reads().with(|conn| {
            let listed: Vec<(i64, Option<String>, i64)> = conn
                .prepare_cached(sql)?
                .query_map(params![blob(channel.as_uuid()), limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut one = conn.prepare_cached(&format!("{SELECT_ROWS} WHERE m.local_id = ?1"))?;
            let mut out = Vec::with_capacity(listed.len());
            for (local_id, title, last_activity_ms) in listed {
                // Gone between the two reads: the caller refreshes on the change.
                let root = one.query_row([local_id], |r| map_row(r, &over));
                if let Some(root) = root.optional()? {
                    out.push(PostView {
                        root,
                        title,
                        last_activity_ms,
                    });
                }
            }
            Ok(out)
        })
    }

    /// Record a new post in `channel` as `pending` and queue it, atomically: it goes out
    /// as a post (`POST /v1/channels/{id}/posts`) with its title.
    pub async fn enqueue_post(
        &self,
        channel: ChannelId,
        client_message_id: ClientMessageId,
        title: PostTitle,
        body: MessageBody,
        author: UserDto,
        now_ms: i64,
    ) -> Result<i64> {
        let draft = Draft {
            body: body.as_str().to_owned(),
            attachments: Vec::new(),
            reply_to: None,
            thread_root: None,
            also_in_channel: false,
            silent: false,
            // A post isn't held (Undo Send is for messages).
            held_until_ms: None,
            choice: None,
            post_title: Some(title.as_str().to_owned()),
        };
        self.enqueue_text(channel, client_message_id, draft, author, now_ms)
            .await
    }
}
