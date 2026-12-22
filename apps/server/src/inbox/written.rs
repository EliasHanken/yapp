//! What writing, changing and deleting a message does to people's inboxes, each in the
//! message's own transaction. A message that names and quotes nobody costs nothing here.

use sqlx::PgConnection;
use yapp_domain::{ChannelId, MessageId, UserId, mentioned_names};

use crate::authz::readable_predicate;
use crate::error::AppError;

/// After `author`'s new `message` in `channel`: it needs whoever `body` names, and the
/// author of the message it `quoted`.
pub(crate) async fn after_post(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    author: UserId,
    body: &str,
    quoted: Option<MessageId>,
) -> Result<(), AppError> {
    add(tx, channel, message, author, &mentioned_names(body), quoted).await
}

/// After `author` changed `message` in `channel` from `old` to `new`: it needs those it
/// names only now, and no longer those it doesn't, unless they finished it. Someone it
/// named all along hears nothing: an old message's typo isn't news.
pub(crate) async fn after_edit(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    author: UserId,
    old: &str,
    new: &str,
) -> Result<(), AppError> {
    let (old, new) = (mentioned_names(old), mentioned_names(new));
    let without = |these: &[String], those: &[String]| -> Vec<String> {
        let gone = these.iter().filter(|n| !those.contains(n));
        gone.cloned().collect()
    };
    let removed = without(&old, &new);
    if !removed.is_empty() {
        sqlx::query(
            "DELETE FROM inbox_items i USING users u \
             WHERE i.message_id = $1 AND i.kind = 'mention' AND i.done_at IS NULL \
             AND u.id = i.user_id AND lower(u.username) = ANY($2)",
        )
        .bind(message.as_uuid())
        .bind(&removed)
        .execute(&mut *tx)
        .await?;
    }
    add(tx, channel, message, author, &without(&new, &old), None).await
}

/// `message` was deleted: it needs nobody, finished or not.
pub(crate) async fn after_delete(
    tx: &mut PgConnection,
    message: MessageId,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM inbox_items WHERE message_id = $1")
        .bind(message.as_uuid())
        .execute(tx)
        .await?;
    Ok(())
}

/// Write down that `message` needs those of `names`, and the author of `quoted`, who can
/// read `channel`: people, not apps' bots, and not its own author. A one-to-one
/// conversation has none: its unread mark already says it. One a person, a reply before a
/// mention, so taking the name out again leaves the reply.
///
/// One statement, as the channel's row is locked meanwhile: at most
/// [`yapp_domain::MAX_MENTIONED`] names and one author, each found by an index.
async fn add(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    author: UserId,
    names: &[String],
    quoted: Option<MessageId>,
) -> Result<(), AppError> {
    if names.is_empty() && quoted.is_none() {
        return Ok(());
    }
    const SQL: &str = concat!(
        "INSERT INTO inbox_items (user_id, message_id, kind) \
         SELECT u.id, $2, CASE WHEN u.id = (SELECT q.author_id FROM messages q WHERE q.id = $5) \
             THEN 'reply' ELSE 'mention' END \
         FROM users u JOIN channels c ON c.id = $1 \
         WHERE (lower(u.username) = ANY($4) \
             OR u.id = (SELECT q.author_id FROM messages q WHERE q.id = $5)) \
         AND u.id <> $3 AND u.kind <> 'bot' \
         AND NOT (c.kind = 'direct' AND \
             (SELECT count(*) FROM channel_members t WHERE t.channel_id = c.id) <= 2) AND ",
        readable_predicate!("u.id"),
        " ON CONFLICT (user_id, message_id) DO NOTHING"
    );
    sqlx::query(SQL)
        .bind(channel.as_uuid())
        .bind(message.as_uuid())
        .bind(author.as_uuid())
        .bind(names)
        .bind(quoted.map(|m| m.as_uuid()))
        .execute(tx)
        .await?;
    Ok(())
}
