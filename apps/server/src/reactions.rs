//! Reactions (M1.5 slice 1). Counts are the same for everyone; whether you reacted is
//! worked out per person, so it's only in answers sent to one person.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, MAX_REACTIONS_PER_MESSAGE, MessageId, ReactionEmoji, UserId};
use yapp_protocol::http::{MessageDto, ReactionDto};

use crate::apps::outbox;
use crate::error::AppError;
use crate::messaging;
use crate::{blocks, custom_emoji};

/// What a reaction change did.
pub struct Changed {
    /// The message's reactions afterwards, as the actor sees them.
    pub mine: Vec<ReactionDto>,
    /// The revision the change took, if it changed anything (adding a reaction you
    /// already have, or removing one you don't, changes nothing).
    pub rev: Option<u64>,
    /// The message's revision afterwards, changed or not.
    pub message_rev: u64,
    /// Who may hear of it: a reaction on a thread-only reply only reaches apps that
    /// speak threads (ADR-0015).
    pub audience: crate::hub::Audience,
}

impl Changed {
    /// The reactions as anyone sees them: without `me`.
    pub fn shared(&self) -> Vec<ReactionDto> {
        self.mine
            .iter()
            .map(|r| ReactionDto {
                me: false,
                ..r.clone()
            })
            .collect()
    }
}

/// Add (`on`) or remove `actor`'s `emoji` on `message`. Needs the access posting needs
/// (read access, today); deleted messages take none; in a one-to-one conversation with a block, neither may react.
pub async fn set(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
    emoji: &ReactionEmoji,
    on: bool,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let found = messaging::lock_for_change(&mut tx, actor, channel, message).await?;
    if found.deleted {
        return Err(AppError::NotFound);
    }
    if blocks::blocks_direct(&mut tx, actor, channel).await? {
        return Err(AppError::Forbidden);
    }
    // Timed out, or read-only in a lockdown (beta slice 5b): reactions too.
    crate::peace::ensure_may_act(&mut tx, actor, channel).await?;
    if on && let Some(name) = emoji.custom_name() {
        // A custom emoji only where its workspace's messages are, and only while it
        // exists (taking back one added before it was removed is fine).
        let here = match found.workspace {
            Some(ws) => custom_emoji::exists(&mut tx, ws, &name).await?,
            None => false,
        };
        if !here {
            return Err(AppError::InvalidRequest(format!(
                "there's no custom emoji :{name}: here"
            )));
        }
    }
    let changed = if on {
        add(&mut tx, actor, message, emoji).await?
    } else {
        sqlx::query(
            "DELETE FROM message_reactions WHERE message_id = $1 AND user_id = $2 AND emoji = $3",
        )
        .bind(message.as_uuid())
        .bind(actor.as_uuid())
        .bind(emoji.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0
    };
    if changed && on {
        outbox::reaction_added(&mut tx, channel, message, actor, emoji).await?;
    }
    let rev = if changed {
        messaging::take_rev(&mut tx, channel, message, found.rev).await?;
        Some(found.rev.max(0) as u64)
    } else {
        None
    };
    let mine = of_messages(&mut tx, actor, &[message])
        .await?
        .remove(&message)
        .unwrap_or_default();
    let message_rev: i64 = sqlx::query_scalar("SELECT rev FROM messages WHERE id = $1")
        .bind(message.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Changed {
        mine,
        rev,
        message_rev: message_rev.max(0) as u64,
        audience: if found.thread_only {
            crate::hub::Audience::Threads
        } else {
            crate::hub::Audience::Everyone
        },
    })
}

async fn add(
    tx: &mut PgConnection,
    actor: UserId,
    message: MessageId,
    emoji: &ReactionEmoji,
) -> Result<bool, AppError> {
    let (distinct, present): (i64, bool) = sqlx::query_as(
        "SELECT count(DISTINCT emoji), coalesce(bool_or(emoji = $2), false) \
         FROM message_reactions WHERE message_id = $1",
    )
    .bind(message.as_uuid())
    .bind(emoji.as_str())
    .fetch_one(&mut *tx)
    .await?;
    if !present && distinct as usize >= MAX_REACTIONS_PER_MESSAGE {
        return Err(AppError::InvalidRequest(format!(
            "a message can have at most {MAX_REACTIONS_PER_MESSAGE} different reactions"
        )));
    }
    let inserted = sqlx::query(
        "INSERT INTO message_reactions (message_id, user_id, emoji) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(message.as_uuid())
    .bind(actor.as_uuid())
    .bind(emoji.as_str())
    .execute(&mut *tx)
    .await?;
    Ok(inserted.rows_affected() > 0)
}

/// Fill in `messages`' reactions as `viewer` sees them, an empty list for none: an
/// answer to one person always says, since their device may hold reactions since taken
/// back.
pub async fn attach(
    conn: &mut PgConnection,
    viewer: UserId,
    messages: &mut [MessageDto],
) -> Result<(), AppError> {
    let ids: Vec<MessageId> = messages.iter().map(|m| m.id).collect();
    let mut found = of_messages(conn, viewer, &ids).await?;
    for m in messages {
        m.reactions = Some(found.remove(&m.id).unwrap_or_default());
    }
    Ok(())
}

/// Each message's reactions, first added first, as `viewer` sees them.
async fn of_messages(
    conn: &mut PgConnection,
    viewer: UserId,
    ids: &[MessageId],
) -> Result<HashMap<MessageId, Vec<ReactionDto>>, AppError> {
    let uuids: Vec<Uuid> = ids.iter().map(|m| m.as_uuid()).collect();
    let rows: Vec<(Uuid, String, i64, bool)> = sqlx::query_as(
        "SELECT message_id, emoji, count(*), bool_or(user_id = $2) FROM message_reactions \
         WHERE message_id = ANY($1) GROUP BY message_id, emoji \
         ORDER BY message_id, min(created_at), emoji",
    )
    .bind(&uuids)
    .bind(viewer.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let mut out: HashMap<MessageId, Vec<ReactionDto>> = HashMap::new();
    for (message, emoji, count, me) in rows {
        let emoji = ReactionEmoji::parse(&emoji)
            .map_err(|_| AppError::Internal(anyhow::anyhow!("stored reaction {emoji:?}")))?;
        out.entry(MessageId::from_uuid(message))
            .or_default()
            .push(ReactionDto {
                emoji,
                count: u32::try_from(count).unwrap_or(u32::MAX),
                me,
            });
    }
    Ok(out)
}
