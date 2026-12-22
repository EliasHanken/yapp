//! Read state: where each person has read each channel up to (M1 slice 6). Clients
//! derive unread counts and the "new messages" line from it.

use sqlx::PgPool;
use yapp_domain::{ChannelId, Seq, UserId};

use crate::authz;
use crate::db;
use crate::error::AppError;

/// `user` has read `channel` up to `seq`. Moves forward only, and never past the
/// channel's newest message. Returns the new position if it moved (so the user's other
/// devices can be told), `None` if it was already there or further.
pub async fn mark(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    seq: Seq,
) -> Result<Option<Seq>, AppError> {
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let moved: Option<i64> = sqlx::query_scalar(
        "INSERT INTO read_states (user_id, channel_id, seq) \
         SELECT $1, c.id, LEAST($3, c.last_seq) FROM channels c WHERE c.id = $2 \
         ON CONFLICT (user_id, channel_id) DO UPDATE \
             SET seq = EXCLUDED.seq, updated_at = now() \
             WHERE read_states.seq < EXCLUDED.seq \
         RETURNING seq",
    )
    .bind(user.as_uuid())
    .bind(channel.as_uuid())
    .bind(seq.get())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db::not_found_if_gone)?;
    moved
        .filter(|s| *s > 0)
        .map(|s| Seq::try_from(s).map_err(|e| AppError::Internal(e.into())))
        .transpose()
}

/// `user` marked `channel` unread from the message at `from` on: the mark goes to just
/// before it, but only back (forward would mark more read). Returns the new position if
/// it moved, `None` if it was already there or before. `from` is a message's place, so
/// at least 1.
pub async fn mark_unread(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    from: Seq,
) -> Result<Option<Seq>, AppError> {
    if from == Seq::ZERO {
        return Err(AppError::InvalidRequest(
            "marked unread from a message: from is at least 1".into(),
        ));
    }
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let moved: Option<i64> = sqlx::query_scalar(
        "UPDATE read_states SET seq = $3, updated_at = now() \
         WHERE user_id = $1 AND channel_id = $2 AND seq > $3 RETURNING seq",
    )
    .bind(user.as_uuid())
    .bind(channel.as_uuid())
    .bind(from.get() - 1)
    .fetch_optional(&mut *conn)
    .await?;
    moved
        .map(|s| Seq::try_from(s).map_err(|e| AppError::Internal(e.into())))
        .transpose()
}
