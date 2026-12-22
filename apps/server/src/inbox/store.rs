//! Inboxes in the database, always by owner: an item is found only with its owner's id,
//! so nobody else can read or change it, or learn it exists.

use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{MessageId, UserId};
use yapp_protocol::inbox::{InboxItemDto, InboxKind, InboxResponse, MAX_INBOX_PAGE};

use crate::authz::readable_predicate;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging;

/// What the owner `$1` may see now of their items `i` (with `msg`, its message, and `c`,
/// its channel): only where they can read the message, it's still there, and they didn't
/// block its author. Someone who blocked *them* hides nothing: a gap would tell.
macro_rules! visible {
    () => {
        concat!(
            "i.user_id = $1 AND msg.deleted_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM user_blocks b \
                 WHERE b.blocker_id = $1 AND b.blocked_id = msg.author_id) AND ",
            readable_predicate!("$1")
        )
    };
}

/// An item and what decides whether it's [`visible!`].
macro_rules! from_items {
    () => {
        "FROM inbox_items i JOIN messages msg ON msg.id = i.message_id \
         JOIN channels c ON c.id = msg.channel_id "
    };
}

/// Where the next page starts: after this item. Opaque to apps: [`Cursor::encode`] and
/// [`Cursor::decode`] are its only spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    at: OffsetDateTime,
    message: Uuid,
}

impl Cursor {
    fn encode(&self) -> String {
        let at = self.at.unix_timestamp_nanos();
        format!("{at}.{}", self.message.simple())
    }

    pub fn decode(text: &str) -> Result<Cursor, AppError> {
        let read = || {
            let (at, message) = text.split_once('.')?;
            Some(Cursor {
                at: OffsetDateTime::from_unix_timestamp_nanos(at.parse().ok()?).ok()?,
                message: Uuid::try_parse(message).ok()?,
            })
        };
        read().ok_or_else(|| AppError::InvalidRequest("not a cursor from this list".into()))
    }
}

/// An item as listed, before its message is read.
#[derive(sqlx::FromRow)]
struct Held {
    message_id: Uuid,
    kind: String,
    since: OffsetDateTime,
    seen: bool,
}

/// A stored kind as the protocol's; one an older build doesn't know is left out by apps.
fn kind_of(stored: &str) -> InboxKind {
    match stored {
        "mention" => InboxKind::Mention,
        "reply" => InboxKind::Reply,
        _ => InboxKind::Unknown,
    }
}

/// A page of what needs `owner`, newest first, from `before` (a cursor from the page
/// before it). Replies only in a thread only for apps that speak threads, forums' only
/// for apps that show forums, as for reminders.
pub async fn list(
    pool: &PgPool,
    owner: UserId,
    features: ClientFeatures,
    before: Option<Cursor>,
) -> Result<InboxResponse, AppError> {
    const HELD: &str = concat!(
        "SELECT i.message_id, i.kind, i.since, \
         coalesce(msg.seq <= rs.seq, false) \
             OR coalesce(msg.thread_seq <= tf.read_seq, false) AS seen ",
        from_items!(),
        "LEFT JOIN read_states rs ON rs.user_id = $1 AND rs.channel_id = c.id \
         LEFT JOIN thread_follows tf ON tf.user_id = $1 AND tf.root_id = msg.thread_root \
         WHERE i.done_at IS NULL AND ($2 OR msg.seq IS NOT NULL) \
         AND ($3 OR c.medium <> 'forum') \
         AND ($4::timestamptz IS NULL OR (i.since, i.message_id) < ($4, $5)) AND ",
        visible!(),
        " ORDER BY i.since DESC, i.message_id DESC LIMIT $6"
    );
    let mut conn = pool.acquire().await?;
    let mut held: Vec<Held> = sqlx::query_as(HELD)
        .bind(owner.as_uuid())
        .bind(features.threads)
        .bind(features.forum)
        .bind(before.map(|b| b.at))
        .bind(before.map(|b| b.message))
        .bind(MAX_INBOX_PAGE as i64 + 1)
        .fetch_all(&mut *conn)
        .await?;
    let more = held.len() > MAX_INBOX_PAGE;
    held.truncate(MAX_INBOX_PAGE);
    let next_cursor = held.last().filter(|_| more).map(|last| {
        let cursor = Cursor {
            at: last.since,
            message: last.message_id,
        };
        cursor.encode()
    });
    let ids: Vec<Uuid> = held.iter().map(|h| h.message_id).collect();
    let mut messages = messaging::by_ids(&mut conn, &ids).await?;
    let items = held
        .into_iter()
        .filter_map(|h| {
            Some(InboxItemDto {
                message: messages.remove(&MessageId::from_uuid(h.message_id))?,
                kind: kind_of(&h.kind),
                since: h.since,
                seen: h.seen,
            })
        })
        .collect();
    Ok(InboxResponse { items, next_cursor })
}

/// An item as an export lists it: which message and whose, not its words, which are
/// someone else's.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub(crate) struct Exported {
    message_id: Uuid,
    channel_id: Uuid,
    author: String,
    kind: String,
    #[serde(with = "time::serde::rfc3339")]
    since: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    done_at: Option<OffsetDateTime>,
}

/// All of `owner`'s items they can see now, finished ones too, newest first.
pub(crate) async fn for_export(pool: &PgPool, owner: UserId) -> Result<Vec<Exported>, AppError> {
    const SQL: &str = concat!(
        "SELECT i.message_id, msg.channel_id, u.username AS author, i.kind, i.since, i.done_at ",
        from_items!(),
        "JOIN users u ON u.id = msg.author_id WHERE ",
        visible!(),
        " ORDER BY i.since DESC, i.message_id DESC"
    );
    let items = sqlx::query_as(SQL).bind(owner.as_uuid());
    Ok(items.fetch_all(pool).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_reads_back_as_written_and_nothing_else_does() {
        let cursor = Cursor {
            at: OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(1_234_567),
            message: Uuid::from_u128(7),
        };
        assert_eq!(Cursor::decode(&cursor.encode()).unwrap(), cursor);
        for bad in ["", ".", "1.", "a.b", "1.2.3"] {
            assert!(Cursor::decode(bad).is_err(), "{bad:?}");
        }
    }
}
