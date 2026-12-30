//! What writing, changing and deleting a message does to people's inboxes, each in the
//! message's own transaction. A message that names and quotes nobody, outside a thread,
//! costs nothing here. Each answers whose list changed, to tell their devices once it's
//! committed: only those who can read the channel now, so nobody hears from one they lost.

use std::collections::BTreeSet;

use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId, mentioned_names};

use super::MAX_OPEN;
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
) -> Result<Vec<UserId>, AppError> {
    add(tx, channel, message, author, &mentioned_names(body), quoted).await
}

/// `author` wrote a message that quotes `quoted`, in `thread` (its root, and the last
/// reply there they had seen): that answers what needed them there. The message quoted,
/// the root and what they had seen under it are finished.
///
/// The channel's row is locked meanwhile, so this waits for nothing (an item another
/// change holds is being finished or deleted by it), reads only what it finishes, and
/// finishes no more of a thread than [`MAX_OPEN`], the latest: a list grown far past that
/// between two sweeps costs the channel no more.
pub(crate) async fn after_answer(
    tx: &mut PgConnection,
    author: UserId,
    quoted: Option<MessageId>,
    thread: Option<(MessageId, i64)>,
) -> Result<Vec<UserId>, AppError> {
    let (root, seen) = thread.unzip();
    let named: Vec<Uuid> = quoted
        .into_iter()
        .chain(root)
        .map(|m| m.as_uuid())
        .collect();
    if named.is_empty() {
        return Ok(Vec::new());
    }
    let finished = sqlx::query(
        // Found once, whatever the planner thinks of a list it has no statistics on: as
        // `IN (…)` it looked each item up again for every other (0.5 s at 500 open).
        "WITH named AS MATERIALIZED \
             (SELECT message_id FROM inbox_items WHERE user_id = $1 \
              AND message_id = ANY($2) AND done_at IS NULL FOR UPDATE SKIP LOCKED), \
         under AS MATERIALIZED \
             (SELECT message_id FROM inbox_items WHERE user_id = $1 \
              AND thread_root = $3 AND thread_seq <= $4 AND done_at IS NULL \
              ORDER BY thread_seq DESC LIMIT $5 FOR UPDATE SKIP LOCKED) \
         UPDATE inbox_items i SET done_at = now() \
         FROM (SELECT message_id FROM named UNION SELECT message_id FROM under) a \
         WHERE i.user_id = $1 AND i.message_id = a.message_id",
    )
    .bind(author.as_uuid())
    .bind(named)
    .bind(root.map(|m| m.as_uuid()))
    .bind(seen)
    .bind(MAX_OPEN)
    .execute(tx)
    .await?
    .rows_affected();
    Ok(match finished {
        0 => Vec::new(),
        _ => vec![author],
    })
}

/// Whom `message` in `channel` needs, or needed until they finished it.
pub(crate) async fn needed_by(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
) -> Result<Vec<UserId>, AppError> {
    const SQL: &str = concat!(
        "SELECT i.user_id FROM inbox_items i JOIN channels c ON c.id = $1 \
         WHERE i.message_id = $2 AND ",
        readable_predicate!("i.user_id")
    );
    let people: Vec<Uuid> = sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(message.as_uuid())
        .fetch_all(tx)
        .await?;
    Ok(users(people))
}

/// Those whose Activity says the event of `message` was cancelled and who haven't finished
/// that line. Any other line about it, such as an earlier move's, is no sign they'd come.
pub(crate) async fn unfinished_cancelling(
    tx: &mut PgConnection,
    message: MessageId,
) -> Result<Vec<UserId>, AppError> {
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM inbox_items \
         WHERE message_id = $1 AND kind = $2 AND done_at IS NULL",
    )
    .bind(message.as_uuid())
    .bind(EventNews::Cancelled.kind())
    .fetch_all(tx)
    .await?;
    Ok(users(people))
}

fn users(ids: Vec<Uuid>) -> Vec<UserId> {
    ids.into_iter().map(UserId::from_uuid).collect()
}

/// What a message said, and what it says since it was changed.
pub(crate) struct Texts<'a> {
    pub old: &'a str,
    pub new: &'a str,
    /// Whether those it names only now hear of it.
    pub notifies: bool,
}

/// After `author` changed `message` in `channel`: it needs those it names only now, if it
/// notifies, and no longer those it doesn't, unless they finished it. Someone it named all
/// along hears nothing: an old message's typo isn't news.
pub(crate) async fn after_edit(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    author: UserId,
    texts: Texts<'_>,
) -> Result<Vec<UserId>, AppError> {
    let (old, new) = (mentioned_names(texts.old), mentioned_names(texts.new));
    let without = |these: &[String], those: &[String]| -> Vec<String> {
        let gone = these.iter().filter(|n| !those.contains(n));
        gone.cloned().collect()
    };
    let removed = without(&old, &new);
    let mut changed = Vec::new();
    if !removed.is_empty() {
        const SQL: &str = concat!(
            "WITH gone AS (DELETE FROM inbox_items i USING users u \
                 WHERE i.message_id = $2 AND i.kind = 'mention' AND i.done_at IS NULL \
                 AND u.id = i.user_id AND lower(u.username) = ANY($3) RETURNING i.user_id) \
             SELECT gone.user_id FROM gone JOIN channels c ON c.id = $1 WHERE ",
            readable_predicate!("gone.user_id")
        );
        let gone: Vec<Uuid> = sqlx::query_scalar(SQL)
            .bind(channel.as_uuid())
            .bind(message.as_uuid())
            .bind(&removed)
            .fetch_all(&mut *tx)
            .await?;
        changed = users(gone);
    }
    if texts.notifies {
        changed.extend(add(tx, channel, message, author, &without(&new, &old), None).await?);
    }
    Ok(changed)
}

/// `message` in `channel` was deleted: it needs nobody, finished or not.
pub(crate) async fn after_delete(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
) -> Result<Vec<UserId>, AppError> {
    let needed = needed_by(&mut *tx, channel, message).await?;
    sqlx::query("DELETE FROM inbox_items WHERE message_id = $1")
        .bind(message.as_uuid())
        .execute(tx)
        .await?;
    Ok(needed)
}

/// What became of an event someone had answered ([`crate::channel_events`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventNews {
    Moved,
    Cancelled,
    /// Gone with its message, which is empty by now.
    Removed,
}

impl EventNews {
    fn kind(self) -> &'static str {
        match self {
            EventNews::Moved => "event_moved",
            EventNews::Cancelled => "event_cancelled",
            EventNews::Removed => "event_removed",
        }
    }
}

/// `news` of the event `message` in `channel` shows, or showed, for those of `people` who
/// can read the channel: it starts `at` that time now, or would have. The latest news of an
/// event takes the place of what was said before, finished or not. Whose list changed.
pub(crate) async fn event_news(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    people: &[UserId],
    news: EventNews,
    at: OffsetDateTime,
) -> Result<Vec<UserId>, AppError> {
    const SQL: &str = concat!(
        "INSERT INTO inbox_items (user_id, message_id, kind, event_at) \
         SELECT u.id, $2, $4, $5 FROM users u JOIN channels c ON c.id = $1 \
         WHERE u.id = ANY($3) AND ",
        readable_predicate!("u.id"),
        " ON CONFLICT (user_id, message_id) DO UPDATE SET kind = excluded.kind, \
              event_at = excluded.event_at, since = now(), done_at = NULL RETURNING user_id"
    );
    let people: Vec<Uuid> = people.iter().map(|p| p.as_uuid()).collect();
    let told: Vec<Uuid> = sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(message.as_uuid())
        .bind(people)
        .bind(news.kind())
        .bind(at)
        .fetch_all(tx)
        .await?;
    Ok(users(told))
}

/// `channel` is about to be deleted with all its messages: whom they need, or needed until
/// they finished them. Their items are held until the transaction ends, in the order their
/// owners finish them (`store`), so neither waits for the other.
pub(crate) async fn before_channel_goes(
    tx: &mut PgConnection,
    channel: ChannelId,
) -> Result<BTreeSet<UserId>, AppError> {
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.user_id FROM inbox_items i JOIN messages m ON m.id = i.message_id \
         WHERE m.channel_id = $1 ORDER BY i.message_id, i.user_id FOR UPDATE OF i",
    )
    .bind(channel.as_uuid())
    .fetch_all(tx)
    .await?;
    Ok(people.into_iter().map(UserId::from_uuid).collect())
}

/// Write down that `message` needs those of `names`, and the author of `quoted`, who can
/// read `channel`: people, not apps' bots or deleted accounts, and not its own author. A
/// one-to-one conversation has none: its unread mark already says it. One a person, a
/// reply before a mention, so taking the name out again leaves the reply.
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
) -> Result<Vec<UserId>, AppError> {
    if names.is_empty() && quoted.is_none() {
        return Ok(Vec::new());
    }
    const SQL: &str = concat!(
        "INSERT INTO inbox_items (user_id, message_id, kind, thread_root, thread_seq) \
         SELECT u.id, $2, CASE WHEN u.id = (SELECT q.author_id FROM messages q WHERE q.id = $5) \
             THEN 'reply' ELSE 'mention' END, msg.thread_root, msg.thread_seq \
         FROM users u JOIN channels c ON c.id = $1 JOIN messages msg ON msg.id = $2 \
         WHERE (lower(u.username) = ANY($4) \
             OR u.id = (SELECT q.author_id FROM messages q WHERE q.id = $5)) \
         AND u.id <> $3 AND u.kind <> 'bot' AND u.deleted_at IS NULL \
         AND NOT (c.kind = 'direct' AND \
             (SELECT count(*) FROM channel_members t WHERE t.channel_id = c.id) <= 2) AND ",
        readable_predicate!("u.id"),
        " ON CONFLICT (user_id, message_id) DO NOTHING RETURNING user_id"
    );
    let added: Vec<Uuid> = sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(message.as_uuid())
        .bind(author.as_uuid())
        .bind(names)
        .bind(quoted.map(|m| m.as_uuid()))
        .fetch_all(tx)
        .await?;
    Ok(users(added))
}
