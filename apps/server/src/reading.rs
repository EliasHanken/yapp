//! Read state: where each person has read each channel up to (M1 slice 6). Clients
//! derive unread counts and the "new messages" line from it.

use sqlx::PgPool;
use yapp_domain::{ChannelId, Seq, UserId};

use crate::authz;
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
    .await?;
    moved
        .filter(|s| *s > 0)
        .map(|s| Seq::try_from(s).map_err(|e| AppError::Internal(e.into())))
        .transpose()
}
