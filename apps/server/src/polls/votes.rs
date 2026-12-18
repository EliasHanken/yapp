//! Voting and closing: each a short transaction under the channel's lock
//! (`messaging::lock_for_change`), which also serializes votes with edits, so options
//! can't change under a vote and fifty votes at once count exactly.

use sqlx::{PgConnection, PgPool};
use yapp_domain::{ChannelId, MessageId, PollChoice, PollOptionId, UserId};
use yapp_protocol::polls::PollDto;

use super::store::{StoredPoll, picks, poll_column};
use crate::blocks;
use crate::error::AppError;
use crate::hub::Audience;
use crate::messaging::{self, Changing};

/// What a vote or a close did.
pub struct Changed {
    /// The poll afterwards, with the actor's picks as `mine`.
    pub poll: PollDto,
    /// The revision the change took, if it changed anything (voting for your choice
    /// again, or closing a closed poll, changes nothing).
    pub rev: Option<u64>,
    /// The message's revision afterwards, changed or not.
    pub message_rev: u64,
    /// Who may hear of it: a poll in a thread-only reply only reaches apps that speak
    /// threads (ADR-0015).
    pub audience: Audience,
}

/// The poll of `message` as locked for a change: its choice mode and whether it ended.
struct Locked {
    message: Changing,
    choice: PollChoice,
    closed: bool,
}

/// Lock `channel` and find the poll on `message` in it, if `actor` may post there and
/// the message isn't deleted. Anyone else, and a message without a poll, gets
/// `NotFound`; in a one-to-one conversation with a block, neither may change it.
async fn lock(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Locked, AppError> {
    let found = messaging::lock_for_change(tx, actor, channel, message).await?;
    if found.deleted {
        return Err(AppError::NotFound);
    }
    if blocks::blocks_direct(tx, actor, channel).await? {
        return Err(AppError::Forbidden);
    }
    let poll: Option<(String, bool)> = sqlx::query_as(
        "SELECT choice, coalesce(ends_at <= now(), false) FROM polls WHERE message_id = $1",
    )
    .bind(message.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (choice, closed) = poll.ok_or(AppError::NotFound)?;
    let choice = PollChoice::parse(&choice)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("stored poll choice {choice:?}")))?;
    Ok(Locked {
        message: found,
        choice,
        closed,
    })
}

/// Vote for (`on`) or take back `actor`'s vote for `option` in the poll on `message`.
/// In one-choice mode a vote replaces the old one. An ended poll refuses both.
pub async fn vote(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
    option: PollOptionId,
    on: bool,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let locked = lock(&mut tx, actor, channel, message).await?;
    if locked.closed {
        return Err(AppError::PollClosed);
    }
    crate::peace::ensure_may_act(&mut tx, actor, channel).await?;
    let ours: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM poll_options WHERE id = $1 AND message_id = $2)",
    )
    .bind(option.as_uuid())
    .bind(message.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if !ours {
        return Err(AppError::InvalidRequest(
            "that option isn't in this poll".into(),
        ));
    }
    let mut changed = 0;
    if on && locked.choice == PollChoice::One {
        changed += sqlx::query(
            "DELETE FROM poll_votes WHERE message_id = $1 AND user_id = $2 AND option_id <> $3",
        )
        .bind(message.as_uuid())
        .bind(actor.as_uuid())
        .bind(option.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    let sql = if on {
        "INSERT INTO poll_votes (option_id, message_id, user_id) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM poll_votes WHERE option_id = $1 AND message_id = $2 AND user_id = $3"
    };
    changed += sqlx::query(sql)
        .bind(option.as_uuid())
        .bind(message.as_uuid())
        .bind(actor.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    finish(tx, actor, channel, message, locked.message, changed > 0).await
}

/// Close the poll on `message` now: only its author may. Closing an ended poll changes
/// nothing.
pub async fn close(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let locked = lock(&mut tx, actor, channel, message).await?;
    if locked.message.author != actor {
        return Err(AppError::Forbidden);
    }
    if !locked.closed {
        sqlx::query("UPDATE polls SET ends_at = now() WHERE message_id = $1")
            .bind(message.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    finish(tx, actor, channel, message, locked.message, !locked.closed).await
}

/// Take the change's revision if there was one, read the poll back as `actor` sees it,
/// and commit.
async fn finish(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
    found: Changing,
    changed: bool,
) -> Result<Changed, AppError> {
    let rev = if changed {
        messaging::take_rev(&mut tx, channel, message, found.rev).await?;
        Some(found.rev.max(0) as u64)
    } else {
        None
    };
    let (stored, message_rev): (Option<sqlx::types::Json<StoredPoll>>, i64) =
        sqlx::query_as(concat!(
            "SELECT ",
            poll_column!(),
            ", m.rev FROM messages m WHERE m.id = $1"
        ))
        .bind(message.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    let mut poll = stored.ok_or(AppError::NotFound)?.0.into_dto()?;
    let mut mine = picks(&mut tx, actor, &[message.as_uuid()]).await?;
    poll.mine = Some(mine.remove(&message.as_uuid()).unwrap_or_default());
    tx.commit().await?;
    Ok(Changed {
        poll,
        rev,
        message_rev: message_rev.max(0) as u64,
        audience: if found.thread_only {
            Audience::Threads
        } else {
            Audience::Everyone
        },
    })
}
