//! What a token reaches: `authz::mcp_reach!` in every query, and [`Reached`], the only
//! way a tool gets to a channel's messages.
//!
//! `messaging::history` and `threads::page` let someone a message request waits on read
//! it (`can_read_history`). A conversation has no workspace, so it's out of reach, but
//! only if the reach check runs: so this module alone calls them, and only with a
//! [`Reached`], which only [`reach`] makes, per call, never cached. They also leave out
//! the words of anyone the token's person blocked or was blocked by (ADR-0020 §4).

use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::MessageDto;

use crate::ai_tokens::AiTokenCaller;
use crate::authz::mcp_reach;
use crate::blocks;
use crate::error::AppError;
use crate::messaging::{self, Page};
use crate::threads;

/// A channel the token reaches, checked on this call. Its fields are private and only
/// [`reach`] makes one, so no tool can read a channel the check didn't let through.
#[derive(Debug)]
pub(super) struct Reached {
    id: ChannelId,
    name: String,
}

impl Reached {
    pub(super) fn id(&self) -> ChannelId {
        self.id
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }
}

/// A channel in reach, as `list_channels` shows it.
#[derive(Debug, sqlx::FromRow)]
pub(super) struct InReach {
    pub id: Uuid,
    pub name: String,
    pub topic: String,
    pub kind: String,
    pub medium: String,
}

/// `channel`, if `caller`'s token reaches it now; else `NotFound`, as for one that
/// doesn't exist.
pub(super) async fn reach(
    pool: &PgPool,
    caller: &AiTokenCaller,
    channel: ChannelId,
) -> Result<Reached, AppError> {
    const SQL: &str = concat!(
        "SELECT c.name FROM channels c WHERE c.id = $4 AND ",
        mcp_reach!("$1", "$2", "$3")
    );
    let name: Option<String> = sqlx::query_scalar(SQL)
        .bind(caller.user_id().as_uuid())
        .bind(caller.workspace.as_uuid())
        .bind(caller.private_channels)
        .bind(channel.as_uuid())
        .fetch_optional(pool)
        .await?;
    let name = name.ok_or(AppError::NotFound)?;
    Ok(Reached { id: channel, name })
}

/// Every channel `caller`'s token reaches, by name.
pub(super) async fn in_reach(
    pool: &PgPool,
    caller: &AiTokenCaller,
) -> Result<Vec<InReach>, AppError> {
    const SQL: &str = concat!(
        "SELECT c.id, c.name, c.topic, c.kind, c.medium FROM channels c WHERE ",
        mcp_reach!("$1", "$2", "$3"),
        " ORDER BY lower(c.name), c.id"
    );
    Ok(sqlx::query_as(SQL)
        .bind(caller.user_id().as_uuid())
        .bind(caller.workspace.as_uuid())
        .bind(caller.private_channels)
        .fetch_all(pool)
        .await?)
}

/// A page of `channel`'s history, as its person reads it, without the words of anyone
/// with a block between them (`authz::mcp_unblocked`): the page may come back shorter.
pub(super) async fn history(
    pool: &PgPool,
    caller: &AiTokenCaller,
    channel: &Reached,
    page: Page,
    limit: u16,
) -> Result<(Vec<MessageDto>, bool), AppError> {
    let (mut messages, has_more) =
        messaging::history(pool, caller.user_id(), channel.id, page, limit).await?;
    let blocked = blocks::either_way(pool, caller.user_id()).await?;
    messages.retain(|m| !blocked.contains(&m.author.id));
    Ok((messages, has_more))
}

/// The seq of `message` in `channel`, for reading before it; `NotFound` if it isn't
/// there or is only in a thread.
pub(super) async fn seq_of(
    pool: &PgPool,
    channel: &Reached,
    message: MessageId,
) -> Result<yapp_domain::Seq, AppError> {
    let seq: Option<i64> = sqlx::query_scalar(
        "SELECT seq FROM messages WHERE id = $1 AND channel_id = $2 AND seq IS NOT NULL",
    )
    .bind(message.as_uuid())
    .bind(channel.id.as_uuid())
    .fetch_optional(pool)
    .await?;
    let seq = seq.ok_or(AppError::NotFound)?;
    yapp_domain::Seq::try_from(seq).map_err(|e| AppError::Internal(e.into()))
}

/// `root`'s thread in `channel`: the root and its latest `limit` replies, without the
/// words of anyone with a block between them; the root is `None` if it's theirs.
pub(super) async fn thread(
    pool: &PgPool,
    caller: &AiTokenCaller,
    channel: &Reached,
    root: MessageId,
    limit: u16,
) -> Result<(Option<MessageDto>, Vec<MessageDto>, bool), AppError> {
    let (root, mut replies, has_more) = threads::page(
        pool,
        caller.user_id(),
        channel.id,
        root,
        Page::Latest,
        limit,
    )
    .await?;
    let blocked = blocks::either_way(pool, caller.user_id()).await?;
    replies.retain(|m| !blocked.contains(&m.author.id));
    let root = (!blocked.contains(&root.author.id)).then_some(root);
    Ok((root, replies, has_more))
}
