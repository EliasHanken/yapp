//! What was lately brought to a channel: its messages with a file or a web address, for
//! the details panel. As with pins, everyone who can read the channel sees the list.

use sqlx::PgPool;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::MessageDto;

use crate::authz;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging::{MessageRow, select_messages};
use crate::search::{STATEMENT_TIMEOUT, ran_out};

/// How many messages are listed at most.
pub const LISTED: i64 = 30;

/// How far back in the channel they're looked for. A channel where nobody shares anything
/// is read this far for an empty list, and no further.
pub const LOOKS_BACK: i64 = 2000;

/// The latest messages in `channel` itself with a file or a web address, newest first, if
/// `user` can read it; a forum's only for apps that show forums. As a search, it stops
/// after a while rather than tie up a connection.
pub async fn list(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    features: ClientFeatures,
) -> Result<Vec<MessageDto>, AppError> {
    let mut conn = pool.begin().await?;
    sqlx::query(STATEMENT_TIMEOUT).execute(&mut *conn).await?;
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    const SQL: &str = concat!(
        select_messages!(),
        "JOIN channels c ON c.id = m.channel_id ",
        "WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND ($2 OR c.medium <> 'forum') ",
        "AND m.seq > (SELECT coalesce(max(seq), 0) FROM messages WHERE channel_id = $1) - $3 ",
        "AND (m.body ~* 'https?://|\\mwww[.]' OR EXISTS (SELECT 1 FROM attachments f ",
        "WHERE f.message_id = m.id AND NOT f.sticker)) ",
        "ORDER BY m.seq DESC LIMIT $4"
    );
    let rows: Vec<MessageRow> = sqlx::query_as(SQL)
        .bind(channel.as_uuid())
        .bind(features.forum)
        .bind(LOOKS_BACK)
        .bind(LISTED)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| match ran_out(&e) {
            true => AppError::Unavailable("looking for files and links took too long: try again"),
            false => e.into(),
        })?;
    rows.into_iter().map(MessageRow::into_dto).collect()
}
