//! Server-side authorization. The single source of the "who may see a channel" rule.
//!
//! Rule: for a workspace channel, the user is a member of its workspace, and the channel
//! is public or the user is an explicit member of the (private) channel. A direct-message
//! conversation has no workspace: the user must be one of its members.

use sqlx::{PgConnection, PgPool};
use yapp_domain::{ChannelId, Seq, UserId};

use crate::error::AppError;

/// SQL predicate over a `channels c` row for the user bound at parameter `$u`.
/// A macro so every query stays a `&'static str` literal (sqlx `SqlSafeStr`).
macro_rules! readable_predicate {
    ($u:literal) => {
        concat!(
            "((c.kind = 'direct' AND EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = ", $u, ")) ",
            "OR (c.kind <> 'direct' ",
            "AND EXISTS (SELECT 1 FROM memberships m WHERE m.workspace_id = c.workspace_id AND m.user_id = ", $u, ") ",
            "AND (c.kind = 'public' OR EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = ", $u, "))))"
        )
    };
}
pub(crate) use readable_predicate;

/// May `user` read `channel`? False for nonexistent channels too.
pub async fn can_read(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, sqlx::Error> {
    const SQL: &str = concat!(
        "SELECT EXISTS (SELECT 1 FROM channels c WHERE c.id = $1 AND ",
        readable_predicate!("$2"),
        ")"
    );
    sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(user.as_uuid())
        .fetch_one(conn)
        .await
}

/// May `user` post in `channel`? Identical to read access in M0.
pub async fn can_post(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, sqlx::Error> {
    can_read(conn, user, channel).await
}

/// What someone may send into a voice room (M2b). Each right is its own hook, so a
/// workspace or a role can restrict one later without touching the others or the
/// protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaRights {
    /// Be in the room at all, listening.
    pub join: bool,
    /// Send their microphone.
    pub speak: bool,
    /// Share a window or a screen, and its sound.
    pub share_screen: bool,
}

/// What `user` may do in `channel`'s voice room. Joining needs read access and, in a
/// one-to-one conversation, no block either way (as for posting there). For now anyone
/// who may join may speak and share: the founder's decision for M2b.
pub async fn media_rights(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<MediaRights, AppError> {
    let join = can_read(conn, user, channel).await?
        && !crate::blocks::blocks_direct(conn, user, channel).await?;
    // Timed out (beta slice 5b): they may listen, not be heard or seen.
    let may_act = join
        && crate::peace::ensure_may_act(conn, user, channel)
            .await
            .is_ok();
    Ok(MediaRights {
        join,
        speak: may_act,
        share_screen: may_act,
    })
}

/// Every channel `user` may read, with its latest sequence number.
pub async fn readable_channels(
    pool: &PgPool,
    user: UserId,
) -> Result<Vec<(ChannelId, Seq)>, sqlx::Error> {
    const SQL: &str = concat!(
        "SELECT c.id, c.last_seq FROM channels c WHERE ",
        readable_predicate!("$1")
    );
    let rows: Vec<(uuid::Uuid, i64)> = sqlx::query_as(SQL)
        .bind(user.as_uuid())
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, seq)| {
            (
                ChannelId::from_uuid(id),
                Seq::try_from(seq).unwrap_or(Seq::ZERO),
            )
        })
        .collect())
}
