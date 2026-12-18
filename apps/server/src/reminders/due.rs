//! Bringing reminders due, from the scheduled messages' loop. Each is decided in one
//! transaction, with its row locked (skipped if a change holds it, and tried on the next
//! round) and still waiting: so it comes due at most once, whatever runs at the same
//! time. At its time a reminder becomes due, unless its owner can't read the message
//! any more, the message is deleted, or it was "only if nobody replies" and someone
//! replied: then it's dropped, without a trace for its owner to see.

use std::collections::BTreeSet;

use uuid::Uuid;
use yapp_domain::{ChannelId, UserId};

use crate::app::AppState;
use crate::authz;
use crate::error::AppError;

/// The most decided in one round; the rest wait for the next.
const BATCH: i64 = 100;

/// Decide every reminder whose time has come, and tell their owners' devices.
pub async fn bring_due(state: &AppState) -> Result<(), AppError> {
    let waiting: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT user_id, message_id FROM message_reminders \
         WHERE due_since IS NULL AND remind_at <= now() ORDER BY remind_at LIMIT $1",
    )
    .bind(BATCH)
    .fetch_all(&state.pool)
    .await?;
    let mut owners = BTreeSet::new();
    for (owner, message) in waiting {
        // One failing doesn't hold up the rest; it's tried again next round.
        match decide(state, owner, message).await {
            Ok(true) => {
                owners.insert(owner);
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "deciding a reminder failed"),
        }
    }
    for owner in owners {
        super::http::announce(state, UserId::from_uuid(owner));
    }
    Ok(())
}

/// The message a waiting reminder is about, as far as deciding it needs.
#[derive(sqlx::FromRow)]
struct About {
    only_if_no_reply: bool,
    channel_id: Uuid,
    seq: Option<i64>,
    thread_root: Option<Uuid>,
    thread_seq: Option<i64>,
    deleted: bool,
}

/// Bring `owner`'s reminder on `message` due, or drop it; `false` if it wasn't
/// waiting and due (changed meanwhile, or held by a change).
async fn decide(state: &AppState, owner: Uuid, message: Uuid) -> Result<bool, AppError> {
    let mut tx = state.pool.begin().await?;
    let about: Option<About> = sqlx::query_as(
        "SELECT r.only_if_no_reply, m.channel_id, m.seq, m.thread_root, m.thread_seq, \
         m.deleted_at IS NOT NULL AS deleted \
         FROM message_reminders r JOIN messages m ON m.id = r.message_id \
         WHERE r.user_id = $1 AND r.message_id = $2 AND r.due_since IS NULL \
         AND r.remind_at <= now() FOR UPDATE OF r SKIP LOCKED",
    )
    .bind(owner)
    .bind(message)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(about) = about else {
        return Ok(false);
    };
    let readable = authz::can_read(
        &mut tx,
        UserId::from_uuid(owner),
        ChannelId::from_uuid(about.channel_id),
    )
    .await?;
    let keep = readable
        && !about.deleted
        && !(about.only_if_no_reply && replied(&mut tx, owner, message, &about).await?);
    let sql = match keep {
        true => {
            "UPDATE message_reminders SET due_since = now() WHERE user_id = $1 AND message_id = $2"
        }
        false => "DELETE FROM message_reminders WHERE user_id = $1 AND message_id = $2",
    };
    sqlx::query(sql)
        .bind(owner)
        .bind(message)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Whether a person other than `owner` has written after `message` (theirs) where it
/// is: a reply in its thread (if it's a root), a later reply in the thread it's in, or
/// a later message in the channel. Bots' messages don't count, nor deleted ones.
async fn replied(
    conn: &mut sqlx::PgConnection,
    owner: Uuid,
    message: Uuid,
    about: &About,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages o JOIN users u ON u.id = o.author_id \
         WHERE o.channel_id = $1 AND o.author_id <> $2 AND u.kind <> 'bot' \
         AND o.deleted_at IS NULL AND (o.thread_root = $3 \
             OR ($4::uuid IS NOT NULL AND o.thread_root = $4 AND o.thread_seq > $5) \
             OR ($6::bigint IS NOT NULL AND o.seq > $6)))",
    )
    .bind(about.channel_id)
    .bind(owner)
    .bind(message)
    .bind(about.thread_root)
    .bind(about.thread_seq)
    .bind(about.seq)
    .fetch_one(conn)
    .await?)
}
