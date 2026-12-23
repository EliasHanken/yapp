//! Messages held for review (beta slice 5b): kept out of `messages` until a moderator
//! releases them, so history, search, threads, pins, unread counts and notifications
//! never see one, with no filter in every read path.

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ClientMessageId, HeldMessageId, MessageId, Power, UserId, WorkspaceId,
};
use yapp_protocol::http::AuditAction;
use yapp_protocol::peace::{HeldDto, HeldForReviewDto};

use crate::authz::readable_predicate;
use crate::db;
use crate::error::AppError;
use crate::messaging::{self, Content, PostOutcome, Posted};
use crate::moderation::{name_in_log, record_in_channel};
use crate::profiles::user_dto;
use crate::standing;

/// Hold `content`, which `author` meant to post in `channel` and which matched
/// `pattern`, in the posting transaction.
pub(crate) async fn hold(
    tx: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    held: Holding<'_>,
    pattern: &str,
) -> Result<HeldDto, AppError> {
    let id = HeldMessageId::new();
    let workspace: Uuid = sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1")
        .bind(channel.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO held_messages (id, channel_id, author_id, client_message_id, body, \
         thread_root_id, reply_to, also_in_channel, silent, matched) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id.as_uuid())
    .bind(channel.as_uuid())
    .bind(author.as_uuid())
    .bind(client_message_id.as_uuid())
    .bind(held.body)
    .bind(held.thread_root.map(|m| m.as_uuid()))
    .bind(held.reply_to.map(|m| m.as_uuid()))
    .bind(held.also_in_channel)
    .bind(held.silent)
    .bind(pattern)
    .execute(&mut *tx)
    .await?;
    let place = name_in_log(&mut *tx, channel).await?;
    record_in_channel(
        &mut *tx,
        WorkspaceId::from_uuid(workspace),
        author,
        AuditAction::MessageHeld,
        Some(author),
        &format!("{place}: “{pattern}”"),
        channel,
    )
    .await?;
    replay(tx, author, client_message_id)
        .await?
        .ok_or(AppError::NotFound)
}

/// What of a message is held: text only (a message with files, a GIF, a poll, a title
/// or a forwarded mark is blocked instead).
pub(crate) struct Holding<'a> {
    pub body: &'a str,
    pub thread_root: Option<MessageId>,
    pub reply_to: Option<MessageId>,
    pub also_in_channel: bool,
    pub silent: bool,
}

/// The receipt for `author`'s held message sent with `client_message_id`, if one is
/// waiting: a resend of a held message is held still, not posted or held twice. Never
/// the entry it matched.
pub(crate) async fn replay(
    conn: &mut PgConnection,
    author: UserId,
    client_message_id: ClientMessageId,
) -> Result<Option<HeldDto>, AppError> {
    let row: Option<(Uuid, Uuid, OffsetDateTime)> = sqlx::query_as(
        "SELECT id, channel_id, held_at FROM held_messages \
         WHERE author_id = $1 AND client_message_id = $2",
    )
    .bind(author.as_uuid())
    .bind(client_message_id.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(id, channel, held_at)| HeldDto {
        id: HeldMessageId::from_uuid(id),
        channel_id: ChannelId::from_uuid(channel),
        client_message_id,
        held_at,
    }))
}

macro_rules! select_held {
    () => {
        "SELECT h.id, h.channel_id, h.body, h.thread_root_id, \
         h.matched, h.held_at, u.id AS author_id, u.username, u.display_name, u.avatar_id, \
         u.kind = 'bot' AS bot \
         FROM held_messages h JOIN users u ON u.id = h.author_id "
    };
}

#[derive(sqlx::FromRow)]
struct HeldRow {
    id: Uuid,
    channel_id: Uuid,
    body: String,
    thread_root_id: Option<Uuid>,
    matched: String,
    held_at: OffsetDateTime,
    author_id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
    bot: bool,
}

impl HeldRow {
    fn into_dto(self) -> HeldForReviewDto {
        HeldForReviewDto {
            id: HeldMessageId::from_uuid(self.id),
            channel_id: ChannelId::from_uuid(self.channel_id),
            author: user_dto(
                self.author_id,
                self.username,
                self.display_name,
                self.avatar_id,
                self.bot,
            ),
            body: self.body,
            thread_root: self.thread_root_id.map(MessageId::from_uuid),
            matched: self.matched,
            held_at: self.held_at,
        }
    }
}

/// Held messages in `workspace` that `actor` may work on: those in channels they can
/// read, oldest first.
pub async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<HeldForReviewDto>, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::WorkReports).await?;
    let rows: Vec<HeldRow> = sqlx::query_as(concat!(
        select_held!(),
        "JOIN channels c ON c.id = h.channel_id \
         WHERE c.workspace_id = $1 AND ",
        readable_predicate!("$2"),
        " ORDER BY h.held_at, h.id"
    ))
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(HeldRow::into_dto).collect())
}

/// A held message, locked, for `actor` who may work on it: `NotFound` otherwise, and
/// `Forbidden` for their own and that of someone who isn't below them.
struct Found {
    workspace: WorkspaceId,
    channel: ChannelId,
    author: UserId,
    client_message_id: ClientMessageId,
    body: String,
    thread_root: Option<MessageId>,
    reply_to: Option<MessageId>,
    also_in_channel: bool,
    silent: bool,
}

async fn find(tx: &mut PgConnection, actor: UserId, id: HeldMessageId) -> Result<Found, AppError> {
    // Its channel before itself: releasing it posts there, and an ending room deletes it.
    let channel: Option<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM held_messages WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let channel = channel
        .map(ChannelId::from_uuid)
        .ok_or(AppError::NotFound)?;
    if !db::lock_channel(&mut *tx, channel).await? {
        return Err(AppError::NotFound);
    }
    type Row = (
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        String,
        Option<Uuid>,
        Option<Uuid>,
        bool,
        bool,
    );
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT c.workspace_id, c.id, h.author_id, h.client_message_id, h.body, \
         h.thread_root_id, h.reply_to, h.also_in_channel, h.silent \
         FROM held_messages h JOIN channels c ON c.id = h.channel_id \
         WHERE h.id = $1 AND ",
        readable_predicate!("$2"),
        " FOR UPDATE OF h"
    ))
    .bind(id.as_uuid())
    .bind(actor.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(r) = row else {
        return Err(AppError::NotFound);
    };
    let workspace = WorkspaceId::from_uuid(r.0);
    let standing = standing::ensure_may(&mut *tx, actor, workspace, Power::WorkReports)
        .await
        .map_err(|e| match e {
            // Someone who can read it but not work on held messages learns nothing more.
            AppError::Forbidden => AppError::NotFound,
            e => e,
        })?;
    let author = UserId::from_uuid(r.2);
    let theirs = standing::level_of(&mut *tx, author, workspace).await?;
    if author == actor || !standing.level().outranks(theirs) {
        return Err(AppError::Forbidden);
    }
    Ok(Found {
        workspace,
        channel: ChannelId::from_uuid(r.1),
        author,
        client_message_id: ClientMessageId::from_uuid(r.3),
        body: r.4,
        thread_root: r.5.map(MessageId::from_uuid),
        reply_to: r.6.map(MessageId::from_uuid),
        also_in_channel: r.7,
        silent: r.8,
    })
}

/// Release a held message: posted as if just sent (a new seq, now as its time, its
/// `client_message_id` kept so its author's app knows it). Returns what to publish.
pub async fn release(
    pool: &PgPool,
    actor: UserId,
    id: HeldMessageId,
) -> Result<(WorkspaceId, ChannelId, Posted), AppError> {
    let mut tx = pool.begin().await?;
    let found = find(&mut tx, actor, id).await?;
    sqlx::query("DELETE FROM held_messages WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    let content = Content::new(&found.body, Vec::new())?
        .replying_to(found.reply_to)
        .in_thread(found.thread_root)
        .also_in_channel(found.also_in_channel)
        .silently(found.silent)
        .released();
    let posted = match messaging::post_in(
        &mut tx,
        found.author,
        found.channel,
        found.client_message_id,
        &content,
    )
    .await?
    {
        PostOutcome::Created(p) | PostOutcome::Replayed(p) => p,
        PostOutcome::Held(_) => return Err(AppError::NotFound),
    };
    let place = name_in_log(&mut tx, found.channel).await?;
    record_in_channel(
        &mut tx,
        found.workspace,
        actor,
        AuditAction::MessageReleased,
        Some(found.author),
        &place,
        found.channel,
    )
    .await?;
    tx.commit().await?;
    Ok((found.workspace, found.channel, posted))
}

/// Drop a held message: it never reaches anyone. Returns its workspace.
pub async fn delete(
    pool: &PgPool,
    actor: UserId,
    id: HeldMessageId,
) -> Result<WorkspaceId, AppError> {
    let mut tx = pool.begin().await?;
    let found = find(&mut tx, actor, id).await?;
    sqlx::query("DELETE FROM held_messages WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    let place = name_in_log(&mut tx, found.channel).await?;
    record_in_channel(
        &mut tx,
        found.workspace,
        actor,
        AuditAction::MessageDeleted,
        Some(found.author),
        &format!("{place} (held for review)"),
        found.channel,
    )
    .await?;
    tx.commit().await?;
    Ok(found.workspace)
}
