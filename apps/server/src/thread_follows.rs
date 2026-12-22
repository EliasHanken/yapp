//! Following threads and reading them (ADR-0015, threads slice 6). Starting a thread,
//! replying in it or being mentioned in it follows you; unfollowing sticks until you
//! reply or are mentioned again. Read marks are thread seqs that move forward only. Each
//! change goes as `thread.state` to the person's own connections. Access is the
//! channel's, checked on every read: a follow outlives losing access, but stays hidden.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, Seq, UserId, mentioned_names};
use yapp_protocol::http::{FollowedThreadDto, MAX_FOLLOWED_LISTED, ThreadStateDto};

use crate::authz::{self, readable_predicate};
use crate::db;
use crate::error::AppError;
use crate::messaging::{MessageRow, select_messages};

/// One person's new state in a thread, to tell their connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub user: UserId,
    pub state: ThreadStateDto,
    /// The thread is a forum post: only apps that show forums may hear of it.
    pub in_forum: bool,
}

/// A row as `RETURNING user_id, following, read_seq` gives it.
type StateRow = (Uuid, bool, i64);

fn changed(
    channel: ChannelId,
    root: MessageId,
    in_forum: bool,
    row: StateRow,
) -> Result<Changed, AppError> {
    let (user, following, read_seq) = row;
    Ok(Changed {
        in_forum,
        user: UserId::from_uuid(user),
        state: ThreadStateDto {
            channel_id: channel,
            root_id: root,
            following,
            read_seq: Seq::try_from(read_seq).map_err(|e| AppError::Internal(e.into()))?,
        },
    })
}

/// After `author`'s reply with `body` under `root` in `channel` (a forum if `in_forum`),
/// inside the post's transaction: the author follows and has read up to `read` (their own
/// reply, or as far as they had seen when they wrote one sent later); the root's author
/// follows unless they unfollowed; and those it mentions follow if they can read the
/// channel. Returns whose state changed.
pub(crate) async fn after_reply(
    tx: &mut PgConnection,
    channel: ChannelId,
    root: MessageId,
    author: UserId,
    read: i64,
    body: &str,
    in_forum: bool,
) -> Result<Vec<Changed>, AppError> {
    let mut rows: Vec<StateRow> = sqlx::query_as(
        "INSERT INTO thread_follows (user_id, root_id, channel_id, following, read_seq) \
         VALUES ($1, $2, $3, true, $4) \
         ON CONFLICT (user_id, root_id) DO UPDATE \
             SET following = true, unfollowed = false, \
                 read_seq = GREATEST(thread_follows.read_seq, EXCLUDED.read_seq), updated_at = now() \
             WHERE NOT thread_follows.following OR thread_follows.read_seq < EXCLUDED.read_seq \
         RETURNING user_id, following, read_seq",
    )
    .bind(author.as_uuid())
    .bind(root.as_uuid())
    .bind(channel.as_uuid())
    .bind(read)
    .fetch_all(&mut *tx)
    .await?;
    // The root's author, on any reply, unless they unfollowed: a thread from before
    // following, or one they only read, still reaches them.
    let started: Vec<StateRow> = sqlx::query_as(concat!(
        // `root`, not `m`: the predicate names its memberships `m`.
        "INSERT INTO thread_follows (user_id, root_id, channel_id, following) \
         SELECT root.author_id, root.id, root.channel_id, true \
         FROM messages root JOIN channels c ON c.id = root.channel_id \
         WHERE root.id = $1 AND root.author_id <> $2 AND ",
        readable_predicate!("root.author_id"),
        " ON CONFLICT (user_id, root_id) DO UPDATE SET following = true, updated_at = now() \
             WHERE NOT thread_follows.following AND NOT thread_follows.unfollowed \
         RETURNING user_id, following, read_seq"
    ))
    .bind(root.as_uuid())
    .bind(author.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    rows.extend(started);
    let names = mentioned_names(body);
    if !names.is_empty() {
        let mentioned: Vec<StateRow> = sqlx::query_as(concat!(
            "INSERT INTO thread_follows (user_id, root_id, channel_id, following) \
             SELECT u.id, $2, c.id, true FROM users u JOIN channels c ON c.id = $3 \
             WHERE u.username = ANY($1) AND u.id <> $4 AND ",
            readable_predicate!("u.id"),
            " ON CONFLICT (user_id, root_id) DO UPDATE \
                 SET following = true, unfollowed = false, updated_at = now() \
                 WHERE NOT thread_follows.following \
             RETURNING user_id, following, read_seq"
        ))
        .bind(&names)
        .bind(root.as_uuid())
        .bind(channel.as_uuid())
        .bind(author.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
        rows.extend(mentioned);
    }
    rows.into_iter()
        .map(|row| changed(channel, root, in_forum, row))
        .collect()
}

/// Check that `user` can read `channel` and that `root` is a message there that can
/// have a thread; otherwise there is no such thread (`not_found`). Returns whether
/// `channel` is a forum.
async fn check_thread(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
    root: MessageId,
) -> Result<bool, AppError> {
    if !authz::can_read(&mut *conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let in_forum: Option<bool> = sqlx::query_scalar(
        "SELECT c.medium = 'forum' FROM messages m JOIN channels c ON c.id = m.channel_id \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.thread_root IS NULL AND m.call IS NULL",
    )
    .bind(root.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    in_forum.ok_or(AppError::NotFound)
}

/// `user` follows (`on`) or unfollows the thread under `root` in `channel`. Returns the
/// new state if it changed.
pub async fn set_following(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    root: MessageId,
    on: bool,
) -> Result<Option<Changed>, AppError> {
    let mut conn = pool.acquire().await?;
    let in_forum = check_thread(&mut conn, user, channel, root).await?;
    let row: Option<StateRow> = sqlx::query_as(
        "INSERT INTO thread_follows (user_id, root_id, channel_id, following, unfollowed) \
         VALUES ($1, $2, $3, $4, NOT $4) \
         ON CONFLICT (user_id, root_id) DO UPDATE \
             SET following = EXCLUDED.following, unfollowed = EXCLUDED.unfollowed, \
                 updated_at = now() \
             WHERE thread_follows.following <> EXCLUDED.following \
                OR thread_follows.unfollowed <> EXCLUDED.unfollowed \
         RETURNING user_id, following, read_seq",
    )
    .bind(user.as_uuid())
    .bind(root.as_uuid())
    .bind(channel.as_uuid())
    .bind(on)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db::not_found_if_gone)?;
    row.map(|row| changed(channel, root, in_forum, row))
        .transpose()
}

/// `user` has read the thread under `root` in `channel` up to `seq`: forward only, never
/// past its last reply, and without following it. Returns the new state if it moved.
pub async fn mark_read(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    root: MessageId,
    seq: Seq,
) -> Result<Option<Changed>, AppError> {
    let mut conn = pool.acquire().await?;
    let in_forum = check_thread(&mut conn, user, channel, root).await?;
    let row: Option<StateRow> = sqlx::query_as(
        "INSERT INTO thread_follows (user_id, root_id, channel_id, following, read_seq) \
         SELECT $1, t.root_id, t.channel_id, false, LEAST($3, t.last_seq) \
         FROM threads t WHERE t.root_id = $2 \
         ON CONFLICT (user_id, root_id) DO UPDATE \
             SET read_seq = EXCLUDED.read_seq, updated_at = now() \
             WHERE thread_follows.read_seq < EXCLUDED.read_seq \
         RETURNING user_id, following, read_seq",
    )
    .bind(user.as_uuid())
    .bind(root.as_uuid())
    .bind(seq.get())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db::not_found_if_gone)?;
    row.map(|row| changed(channel, root, in_forum, row))
        .transpose()
}

/// The threads `user` follows in channels they can read, the most recently active first:
/// each root with its summary, and how far they've read it. Forum posts only with
/// `forums` (an app with `forum.v1`): an older app has no forum to open them in.
pub async fn list(
    pool: &PgPool,
    user: UserId,
    forums: bool,
) -> Result<Vec<FollowedThreadDto>, AppError> {
    let mut conn = pool.acquire().await?;
    let followed: Vec<(Uuid, i64)> = sqlx::query_as(concat!(
        "SELECT f.root_id, f.read_seq FROM thread_follows f \
         JOIN threads t ON t.root_id = f.root_id JOIN channels c ON c.id = f.channel_id \
         WHERE f.user_id = $1 AND f.following AND ($3 OR c.medium <> 'forum') AND ",
        readable_predicate!("$1"),
        " ORDER BY t.last_reply_at DESC, f.root_id LIMIT $2"
    ))
    .bind(user.as_uuid())
    .bind(MAX_FOLLOWED_LISTED as i64)
    .bind(forums)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<Uuid> = followed.iter().map(|(id, _)| *id).collect();
    let rows: Vec<MessageRow> = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = ANY($1)"))
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await?;
    let mut roots = Vec::with_capacity(rows.len());
    for row in rows {
        roots.push(row.into_dto()?);
    }
    crate::threads::attach(&mut conn, &mut roots).await?;
    let mut by_id: HashMap<MessageId, _> = roots.into_iter().map(|m| (m.id, m)).collect();
    followed
        .into_iter()
        .filter_map(|(id, read)| Some((by_id.remove(&MessageId::from_uuid(id))?, read)))
        .map(|(root, read)| {
            Ok(FollowedThreadDto {
                root,
                read_seq: Seq::try_from(read).map_err(|e| AppError::Internal(e.into()))?,
            })
        })
        .collect()
}
