//! Threads (ADR-0015): replies under a message, each a row in `messages` with its own
//! gap-free `thread_seq` and no channel seq, and a summary per thread in `threads`.
//! Posting one goes through [`crate::messaging::post_message`], under the channel's lock.

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, Seq, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, ThreadDto, UserDto};

use crate::authz;
use crate::error::AppError;
use crate::hub::Audience;
use crate::messaging::{MAX_PAGE, MessageRow, Page, select_messages};
use crate::reactions;

/// Check that `root` can have a thread in `channel`: it's there, not itself a thread
/// reply, and not a call's record. Called under the channel's lock. Deleted roots keep
/// their thread open.
pub(crate) async fn check_root(
    tx: &mut PgConnection,
    channel: ChannelId,
    root: MessageId,
) -> Result<(), AppError> {
    let found: Option<(bool, bool)> = sqlx::query_as(
        "SELECT thread_root IS NOT NULL, call IS NOT NULL FROM messages \
         WHERE id = $1 AND channel_id = $2",
    )
    .bind(root.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let refuse = |why: &str| Err(AppError::InvalidRequest(why.to_owned()));
    match found {
        None => refuse("the thread's message isn't in this channel"),
        Some((true, _)) => refuse("a reply in a thread can't start a thread of its own"),
        Some((_, true)) => refuse("a call's record can't have a thread"),
        Some((false, false)) => Ok(()),
    }
}

/// Check that a reply in `root`'s thread quotes the root or another reply in it.
pub(crate) async fn check_quote(
    tx: &mut PgConnection,
    root: MessageId,
    quoted: MessageId,
) -> Result<(), AppError> {
    let here: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE id = $1 AND (id = $2 OR thread_root = $2))",
    )
    .bind(quoted.as_uuid())
    .bind(root.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if here {
        Ok(())
    } else {
        Err(AppError::InvalidRequest(
            "a reply in a thread can quote only its thread's messages".into(),
        ))
    }
}

/// Count a new reply by `author` in `root`'s thread, under the channel's lock: the
/// summary takes the channel revision `rev`. Returns the reply's `thread_seq`.
pub(crate) async fn take_reply_seq(
    tx: &mut PgConnection,
    channel: ChannelId,
    root: MessageId,
    author: UserId,
    rev: i64,
) -> Result<i64, AppError> {
    // `now()` is the transaction's start, as the message's own `created_at`.
    let seq: i64 = sqlx::query_scalar(
        "INSERT INTO threads (root_id, channel_id, last_seq, reply_count, last_reply_at, repliers, rev) \
         VALUES ($1, $2, 1, 1, now(), ARRAY[$3]::uuid[], $4) \
         ON CONFLICT (root_id) DO UPDATE SET \
             last_seq = threads.last_seq + 1, \
             reply_count = threads.reply_count + 1, \
             last_reply_at = now(), \
             repliers = (array_prepend($3, array_remove(threads.repliers, $3)))[1:3], \
             rev = $4 \
         RETURNING last_seq",
    )
    .bind(root.as_uuid())
    .bind(channel.as_uuid())
    .bind(author.as_uuid())
    .bind(rev)
    .fetch_one(&mut *tx)
    .await?;
    Ok(seq)
}

/// A thread's summary as stored, with its repliers' current names.
#[derive(sqlx::FromRow)]
struct SummaryRow {
    root_id: Uuid,
    channel_id: Uuid,
    last_seq: i64,
    reply_count: i64,
    last_reply_at: OffsetDateTime,
    repliers: sqlx::types::Json<Vec<UserDto>>,
    rev: i64,
}

/// The columns of [`SummaryRow`] for the `threads` row `t`.
macro_rules! summary_columns {
    () => {
        "t.root_id, t.channel_id, t.last_seq, t.reply_count, t.last_reply_at, t.rev, \
         (SELECT coalesce(json_agg(json_build_object('id', ru.id, 'username', ru.username, \
             'display_name', ru.display_name, 'avatar', ru.avatar_id, \
             'bot', ru.kind = 'bot') ORDER BY r.ord), '[]') \
          FROM unnest(t.repliers) WITH ORDINALITY AS r(id, ord) \
          JOIN users ru ON ru.id = r.id) AS repliers "
    };
}

impl SummaryRow {
    fn into_dto(self) -> Result<ThreadDto, AppError> {
        Ok(ThreadDto {
            root_id: MessageId::from_uuid(self.root_id),
            channel_id: ChannelId::from_uuid(self.channel_id),
            last_seq: Seq::try_from(self.last_seq).map_err(|e| AppError::Internal(e.into()))?,
            reply_count: u32::try_from(self.reply_count).unwrap_or(u32::MAX),
            last_reply_at: self.last_reply_at,
            repliers: self.repliers.0,
            rev: self.rev.max(0) as u64,
        })
    }
}

/// `root`'s thread summary, if it has one.
pub async fn summary(
    conn: &mut PgConnection,
    root: MessageId,
) -> Result<Option<ThreadDto>, AppError> {
    let row: Option<SummaryRow> = sqlx::query_as(concat!(
        "SELECT ",
        summary_columns!(),
        "FROM threads t WHERE t.root_id = $1"
    ))
    .bind(root.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    row.map(SummaryRow::into_dto).transpose()
}

/// The summaries in `channel` that changed after revision `after`, up to `up_to`, by
/// revision, at most `limit`, and whether more remain: what a reconnecting app missed
/// (ADR-0015), replayed before `channel.revised` as edits are.
pub async fn changed(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    after: u64,
    up_to: u64,
    limit: u16,
) -> Result<(Vec<ThreadDto>, bool), AppError> {
    let limit = i64::from(limit.clamp(1, MAX_PAGE));
    let mut conn = pool.acquire().await?;
    if !authz::can_read_history(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let mut rows: Vec<SummaryRow> = sqlx::query_as(concat!(
        "SELECT ",
        summary_columns!(),
        "FROM threads t WHERE t.channel_id = $1 AND t.rev > $2 AND t.rev <= $3 \
         ORDER BY t.rev LIMIT $4"
    ))
    .bind(channel.as_uuid())
    .bind(after as i64)
    .bind(up_to as i64)
    .bind(limit + 1)
    .fetch_all(&mut *conn)
    .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let threads = rows
        .into_iter()
        .map(SummaryRow::into_dto)
        .collect::<Result<_, _>>()?;
    Ok((threads, more))
}

/// How many of `channel`'s summaries changed after revision `after`, counting no
/// further than `cap` (resume replays them only up to a limit).
pub async fn changed_count(
    pool: &PgPool,
    channel: ChannelId,
    after: u64,
    cap: i64,
) -> Result<i64, AppError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT 1 FROM threads \
         WHERE channel_id = $1 AND rev > $2 LIMIT $3) changed",
    )
    .bind(channel.as_uuid())
    .bind(after as i64)
    .bind(cap)
    .fetch_one(pool)
    .await?;
    Ok(n)
}

/// A reply in the thread under `root` was deleted, at channel revision `rev`: one reply
/// fewer. `last_seq` stays, as the thread's cursor.
pub(crate) async fn reply_deleted(
    tx: &mut PgConnection,
    root: MessageId,
    rev: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE threads SET reply_count = reply_count - 1, rev = $2 \
         WHERE root_id = $1 AND reply_count > 0",
    )
    .bind(root.as_uuid())
    .bind(rev)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The summaries of those of `messages` that have a thread, put on them.
pub(crate) async fn attach(
    conn: &mut PgConnection,
    messages: &mut [MessageDto],
) -> Result<(), AppError> {
    let ids: Vec<Uuid> = messages
        .iter()
        .filter(|m| m.thread_root.is_none())
        .map(|m| m.id.as_uuid())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let rows: Vec<SummaryRow> = sqlx::query_as(concat!(
        "SELECT ",
        summary_columns!(),
        "FROM threads t WHERE t.root_id = ANY($1)"
    ))
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let thread = row.into_dto()?;
        if let Some(m) = messages.iter_mut().find(|m| m.id == thread.root_id) {
            m.thread = Some(thread);
        }
    }
    Ok(())
}

/// One page of `root`'s thread in `channel` as `viewer` sees it: the root (with its
/// summary), replies ascending by `thread_seq`, and whether more exist in the page's
/// direction. A thread `viewer` can't read, or that isn't in `channel`, is not found.
pub async fn page(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    root: MessageId,
    page: Page,
    limit: u16,
) -> Result<(MessageDto, Vec<MessageDto>, bool), AppError> {
    let limit = i64::from(limit.clamp(1, MAX_PAGE));
    let mut conn = pool.acquire().await?;
    // As for the channel's history: someone it waits on may read it to decide.
    if !authz::can_read_history(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let root_row: Option<MessageRow> = sqlx::query_as(concat!(
        select_messages!(),
        "WHERE m.id = $1 AND m.channel_id = $2 AND m.thread_root IS NULL"
    ))
    .bind(root.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let root_dto = root_row.ok_or(AppError::NotFound)?.into_dto()?;
    let (sql, bound): (&'static str, _) = match page {
        Page::Latest => (
            concat!(
                select_messages!(),
                "WHERE m.thread_root = $1 ORDER BY m.thread_seq DESC LIMIT $2"
            ),
            None,
        ),
        Page::Before(s) => (
            concat!(
                select_messages!(),
                "WHERE m.thread_root = $1 AND m.thread_seq < $3 ORDER BY m.thread_seq DESC LIMIT $2"
            ),
            Some(s),
        ),
        Page::After(s) => (
            concat!(
                select_messages!(),
                "WHERE m.thread_root = $1 AND m.thread_seq > $3 ORDER BY m.thread_seq ASC LIMIT $2"
            ),
            Some(s),
        ),
    };
    let mut q = sqlx::query_as::<_, MessageRow>(sql)
        .bind(root.as_uuid())
        .bind(limit + 1);
    if let Some(s) = bound {
        q = q.bind(s.get());
    }
    let mut rows = q.fetch_all(&mut *conn).await?;
    let has_more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    if !matches!(page, Page::After(_)) {
        rows.reverse();
    }
    let mut messages: Vec<MessageDto> = std::iter::once(Ok(root_dto))
        .chain(rows.into_iter().map(MessageRow::into_dto))
        .collect::<Result<_, _>>()?;
    reactions::attach(&mut conn, viewer, &mut messages).await?;
    crate::polls::attach_mine(&mut conn, viewer, &mut messages).await?;
    crate::channel_events::attach_mine(&mut conn, viewer, &mut messages).await?;
    attach(&mut conn, &mut messages[..1]).await?;
    let root = messages.remove(0);
    Ok((root, messages, has_more))
}

/// The frame telling others of `message`'s new state after an edit, delete or
/// reaction, and who may get it: a reply only in a thread goes as
/// `thread.reply_updated`, to `threads.v1` connections only.
pub fn updated(message: MessageDto) -> (ServerFrame, Audience) {
    let audience = Audience::of(&message);
    let frame = if audience == Audience::Everyone {
        ServerFrame::MessageUpdated { message }
    } else {
        ServerFrame::ThreadReplyUpdated { message }
    };
    (frame, audience)
}
