//! Message persistence: idempotent, sequenced writes and paged history (ADR-0004).

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ChannelKind, ClientMessageId, MessageBody, MessageId, Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::http::{ChannelDto, MessageDto, UserDto, WorkspaceDto};

use crate::authz;
use crate::db::is_unique_violation;
use crate::error::AppError;

/// Result of a post: a new message, or the original one for a repeated idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostOutcome {
    Created(MessageDto),
    Replayed(MessageDto),
}

impl PostOutcome {
    pub fn message(&self) -> &MessageDto {
        match self {
            PostOutcome::Created(m) | PostOutcome::Replayed(m) => m,
        }
    }
}

/// Which page of history to read. Results are always ascending by seq.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Latest,
    Before(Seq),
    After(Seq),
}

#[derive(FromRow)]
struct MessageRow {
    id: Uuid,
    channel_id: Uuid,
    seq: i64,
    client_message_id: Uuid,
    body: String,
    created_at: OffsetDateTime,
    author_id: Uuid,
    username: String,
    display_name: String,
}

impl MessageRow {
    fn into_dto(self) -> Result<MessageDto, AppError> {
        Ok(MessageDto {
            id: MessageId::from_uuid(self.id),
            channel_id: ChannelId::from_uuid(self.channel_id),
            seq: Seq::try_from(self.seq).map_err(|e| AppError::Internal(e.into()))?,
            author: UserDto {
                id: UserId::from_uuid(self.author_id),
                username: self.username,
                display_name: self.display_name,
            },
            client_message_id: ClientMessageId::from_uuid(self.client_message_id),
            body: self.body,
            created_at: self.created_at,
        })
    }
}

/// `SELECT ... FROM messages m JOIN users u` prefix shared by message queries.
macro_rules! select_messages {
    () => {
        "SELECT m.id, m.channel_id, m.seq, m.client_message_id, m.body, m.created_at, \
         m.author_id, u.username, u.display_name FROM messages m JOIN users u ON u.id = m.author_id "
    };
}

/// Post a message: authorize, lock the channel row, deduplicate by
/// `(author, client_message_id)`, assign the next seq, commit, then return.
pub async fn post_message(
    pool: &PgPool,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    body: MessageBody,
) -> Result<PostOutcome, AppError> {
    match try_post(pool, author, channel, client_message_id, &body).await {
        // A concurrent insert of the same key in a different channel: look again.
        Err(PostError::Db(e)) if is_unique_violation(&e) => {
            try_post(pool, author, channel, client_message_id, &body)
                .await
                .map_err(Into::into)
        }
        other => other.map_err(Into::into),
    }
}

enum PostError {
    App(AppError),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for PostError {
    fn from(e: sqlx::Error) -> Self {
        PostError::Db(e)
    }
}

impl From<PostError> for AppError {
    fn from(e: PostError) -> Self {
        match e {
            PostError::App(a) => a,
            PostError::Db(d) => d.into(),
        }
    }
}

async fn try_post(
    pool: &PgPool,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    body: &MessageBody,
) -> Result<PostOutcome, PostError> {
    let mut tx = pool.begin().await?;
    if !authz::can_post(&mut tx, author, channel).await? {
        return Err(PostError::App(AppError::NotFound));
    }
    // Serializes writers per channel; seq order == commit order.
    let last_seq: i64 =
        sqlx::query_scalar("SELECT last_seq FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel.as_uuid())
            .fetch_one(&mut *tx)
            .await?;

    let existing: Option<MessageRow> = sqlx::query_as(concat!(
        select_messages!(),
        "WHERE m.author_id = $1 AND m.client_message_id = $2"
    ))
    .bind(author.as_uuid())
    .bind(client_message_id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = existing {
        if row.channel_id != channel.as_uuid() {
            return Err(PostError::App(AppError::InvalidRequest(
                "client_message_id reused".to_owned(),
            )));
        }
        tx.rollback().await?;
        return Ok(PostOutcome::Replayed(
            row.into_dto().map_err(PostError::App)?,
        ));
    }

    let seq = last_seq + 1;
    let id = MessageId::new();
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id.as_uuid())
    .bind(channel.as_uuid())
    .bind(seq)
    .bind(author.as_uuid())
    .bind(client_message_id.as_uuid())
    .bind(body.as_str())
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE channels SET last_seq = $1 WHERE id = $2")
        .bind(seq)
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    let row: MessageRow = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = $1"))
        .bind(id.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(PostOutcome::Created(
        row.into_dto().map_err(PostError::App)?,
    ))
}

/// Maximum page size for history reads.
pub const MAX_PAGE: u16 = 100;

/// Read one page of history. Returns messages ascending by seq and whether more exist
/// in the direction of the page.
pub async fn history(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    page: Page,
    limit: u16,
) -> Result<(Vec<MessageDto>, bool), AppError> {
    let limit = i64::from(limit.clamp(1, MAX_PAGE));
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let (sql, bound): (&'static str, _) = match page {
        Page::Latest => (
            concat!(
                select_messages!(),
                "WHERE m.channel_id = $1 ORDER BY m.seq DESC LIMIT $2"
            ),
            None,
        ),
        Page::Before(s) => (
            concat!(
                select_messages!(),
                "WHERE m.channel_id = $1 AND m.seq < $3 ORDER BY m.seq DESC LIMIT $2"
            ),
            Some(s),
        ),
        Page::After(s) => (
            concat!(
                select_messages!(),
                "WHERE m.channel_id = $1 AND m.seq > $3 ORDER BY m.seq ASC LIMIT $2"
            ),
            Some(s),
        ),
    };
    let mut q = sqlx::query_as::<_, MessageRow>(sql)
        .bind(channel.as_uuid())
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
    rows.into_iter()
        .map(MessageRow::into_dto)
        .collect::<Result<_, _>>()
        .map(|v| (v, has_more))
}

#[derive(FromRow)]
struct ChannelRow {
    id: Uuid,
    workspace_id: Uuid,
    name: String,
    kind: String,
    last_seq: i64,
}

/// Workspaces `viewer` belongs to, each with only the channels `viewer` may read.
pub async fn list_workspaces(pool: &PgPool, viewer: UserId) -> Result<Vec<WorkspaceDto>, AppError> {
    let workspaces: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT w.id, w.name, m.role FROM workspaces w JOIN memberships m ON m.workspace_id = w.id \
         WHERE m.user_id = $1 ORDER BY w.name, w.id",
    )
    .bind(viewer.as_uuid())
    .fetch_all(pool)
    .await?;
    let channels: Vec<ChannelRow> = sqlx::query_as(concat!(
        "SELECT c.id, c.workspace_id, c.name, c.kind, c.last_seq FROM channels c \
         WHERE c.kind <> 'direct' AND ",
        authz::readable_predicate!("$1"),
        " ORDER BY c.created_at, c.name"
    ))
    .bind(viewer.as_uuid())
    .fetch_all(pool)
    .await?;

    workspaces
        .into_iter()
        .map(|(id, name, role)| {
            let role = Role::parse(&role).ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!("unknown role {role:?} in database"))
            })?;
            let chans = channels
                .iter()
                .filter(|c| c.workspace_id == id)
                .map(|c| {
                    Ok(ChannelDto {
                        id: ChannelId::from_uuid(c.id),
                        workspace_id: WorkspaceId::from_uuid(c.workspace_id),
                        name: c.name.clone(),
                        kind: ChannelKind::parse(&c.kind).ok_or_else(|| {
                            AppError::Internal(anyhow::anyhow!("unknown channel kind {:?}", c.kind))
                        })?,
                        latest_seq: Seq::try_from(c.last_seq)
                            .map_err(|e| AppError::Internal(e.into()))?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok(WorkspaceDto {
                id: WorkspaceId::from_uuid(id),
                name,
                role,
                channels: chans,
            })
        })
        .collect()
}
