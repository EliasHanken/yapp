//! Inboxes in the database, always by owner: an item is found only with its owner's id,
//! so nobody else can read or change it, or learn it exists.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{MessageId, UserId};
use yapp_protocol::http::MessageDto;
use yapp_protocol::inbox::{InboxItemDto, InboxKind, InboxResponse, MAX_INBOX_PAGE};

use super::{OPEN_DAYS, PUT_BACK_DAYS};
use crate::channel_events;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging;

/// What the owner `$1` may see now of their items `i` (with `msg`, its message, and `c`,
/// its channel): only where they can read the message, it's still there, and they didn't
/// block its author. News of an event they had answered (which has an `event_at`) needs
/// only the first: it's their own plan, and they'd turn up to nothing. Someone who blocked *them* hides nothing: a gap would tell.
macro_rules! visible {
    () => {
        concat!(
            "i.user_id = $1 AND (i.event_at IS NOT NULL OR (msg.deleted_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM user_blocks b \
                 WHERE b.blocker_id = $1 AND b.blocked_id = msg.author_id))) AND ",
            $crate::authz::readable_predicate!("$1")
        )
    };
}
pub(super) use visible;

/// An item and what decides whether it's [`visible!`].
macro_rules! from_items {
    () => {
        "FROM inbox_items i JOIN messages msg ON msg.id = i.message_id \
         JOIN channels c ON c.id = msg.channel_id "
    };
}
pub(super) use from_items;

/// Which of someone's two lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// What needs them, the newest first.
    Open,
    /// What they finished, the last finished first.
    Done,
}

impl List {
    /// How its cursors start.
    fn tag(self) -> &'static str {
        match self {
            List::Open => "o",
            List::Done => "d",
        }
    }
}

/// Where the next page starts: after this item. Opaque to apps: [`Cursor::encode`] and
/// [`Cursor::decode`] are its only spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// When it came to need them, or in [`List::Done`] was finished.
    at: OffsetDateTime,
    message: Uuid,
}

impl Cursor {
    fn encode(&self, list: List) -> String {
        let at = self.at.unix_timestamp_nanos();
        format!("{}.{at}.{}", list.tag(), self.message.simple())
    }

    pub fn decode(text: &str, list: List) -> Result<Cursor, AppError> {
        let read = || {
            let rest = text.strip_prefix(list.tag())?.strip_prefix('.')?;
            let (at, message) = rest.split_once('.')?;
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
    event_at: Option<OffsetDateTime>,
    done_at: Option<OffsetDateTime>,
    seen: bool,
}

/// A page of one list: the items `$state` picks, by `$at`, the latest first.
macro_rules! page_of {
    ($state:literal, $at:literal) => {
        concat!(
            "SELECT i.message_id, i.kind, i.since, i.event_at, i.done_at, \
             coalesce(msg.seq <= rs.seq, false) \
                 OR coalesce(msg.thread_seq <= tf.read_seq, false) AS seen ",
            from_items!(),
            "LEFT JOIN read_states rs ON rs.user_id = $1 AND rs.channel_id = c.id \
             LEFT JOIN thread_follows tf ON tf.user_id = $1 AND tf.root_id = msg.thread_root \
             WHERE ",
            $state,
            " AND ($2 OR msg.seq IS NOT NULL) AND ($3 OR c.medium <> 'forum') \
             AND ($7 OR i.event_at IS NULL) \
             AND ($4::timestamptz IS NULL OR (",
            $at,
            ", i.message_id) < ($4, $5)) AND ",
            visible!(),
            " ORDER BY ",
            $at,
            " DESC, i.message_id DESC LIMIT $6"
        )
    };
}

/// How many messages finished lately the first page names: past these, a device that was
/// away may show one as needing you by its own reading until it's read.
const DONE_NAMED: i64 = 200;

/// A stored kind as the protocol's; one this build doesn't know, apps leave out.
fn kind_of(stored: &str) -> InboxKind {
    match stored {
        "mention" => InboxKind::Mention,
        "reply" => InboxKind::Reply,
        "event_moved" => InboxKind::EventMoved,
        "event_cancelled" => InboxKind::EventCancelled,
        "event_removed" => InboxKind::EventRemoved,
        _ => InboxKind::Unknown,
    }
}

/// A page of `owner`'s `list`, from `before` (a cursor from the page before it). Replies
/// only in a thread only for apps that speak threads, forums' only for apps that show
/// forums, as for reminders; news of events only for apps that show events.
pub async fn list(
    pool: &PgPool,
    owner: UserId,
    features: ClientFeatures,
    list: List,
    before: Option<Cursor>,
) -> Result<InboxResponse, AppError> {
    let sql = match list {
        List::Open => page_of!("i.done_at IS NULL", "i.since"),
        List::Done => page_of!("i.done_at IS NOT NULL", "i.done_at"),
    };
    let mut conn = pool.acquire().await?;
    let mut held: Vec<Held> = sqlx::query_as(sql)
        .bind(owner.as_uuid())
        .bind(features.threads)
        .bind(features.forum)
        .bind(before.map(|b| b.at))
        .bind(before.map(|b| b.message))
        .bind(MAX_INBOX_PAGE as i64 + 1)
        .bind(features.events)
        .fetch_all(&mut *conn)
        .await?;
    let more = held.len() > MAX_INBOX_PAGE;
    held.truncate(MAX_INBOX_PAGE);
    let next_cursor = held.last().filter(|_| more).map(|last| {
        let cursor = Cursor {
            at: last.done_at.unwrap_or(last.since),
            message: last.message_id,
        };
        cursor.encode(list)
    });
    let ids: Vec<Uuid> = held.iter().map(|h| h.message_id).collect();
    let messages = messaging::by_ids(&mut conn, &ids).await?;
    // A copy of each, with what its event is to them: whether it's a plan of theirs.
    let mut theirs: Vec<MessageDto> = messages.into_values().collect();
    channel_events::attach_mine(&mut conn, owner, &mut theirs).await?;
    let mut messages: HashMap<_, _> = theirs.into_iter().map(|m| (m.id, m)).collect();
    let items = held
        .into_iter()
        .filter_map(|h| {
            Some(InboxItemDto {
                message: messages.remove(&MessageId::from_uuid(h.message_id))?,
                kind: kind_of(&h.kind),
                since: h.since,
                event_at: h.event_at,
                seen: h.seen,
                done_at: h.done_at,
            })
        })
        .collect();
    let done = match (list, before) {
        (List::Open, None) => done_lately(&mut conn, owner).await?,
        _ => Vec::new(),
    };
    Ok(InboxResponse {
        items,
        next_cursor,
        done,
    })
}

/// The messages `owner` finished last, the last first.
async fn done_lately(conn: &mut PgConnection, owner: UserId) -> Result<Vec<MessageId>, AppError> {
    const SQL: &str = concat!(
        "SELECT i.message_id ",
        from_items!(),
        "WHERE i.done_at IS NOT NULL AND ",
        visible!(),
        " ORDER BY i.done_at DESC, i.message_id DESC LIMIT $2"
    );
    let ids: Vec<Uuid> = sqlx::query_scalar(SQL)
        .bind(owner.as_uuid())
        .bind(DONE_NAMED)
        .fetch_all(conn)
        .await?;
    Ok(ids.into_iter().map(MessageId::from_uuid).collect())
}

/// Those of `messages` (`$2`) in `owner`'s list, open or finished as `$state` says, that
/// they can see now, as `theirs`. Locked in one order, so two devices changing the same
/// ones at once don't wait on each other.
macro_rules! with_theirs {
    ($state:literal) => {
        concat!(
            "WITH theirs AS MATERIALIZED (SELECT i.message_id ",
            from_items!(),
            "WHERE i.message_id = ANY($2) AND ",
            $state,
            " AND ",
            visible!(),
            " ORDER BY i.message_id FOR UPDATE OF i) "
        )
    };
}

/// Finish those of `messages` that need `owner`; whether that changed anything. Those
/// that don't, or that they can't see, are passed over.
pub async fn finish(
    pool: &PgPool,
    owner: UserId,
    messages: &[MessageId],
) -> Result<bool, AppError> {
    const SQL: &str = concat!(
        with_theirs!("i.done_at IS NULL"),
        "UPDATE inbox_items i SET done_at = now() FROM theirs t \
         WHERE i.user_id = $1 AND i.message_id = t.message_id"
    );
    let ids: Vec<Uuid> = messages.iter().map(|m| m.as_uuid()).collect();
    let changed = sqlx::query(SQL).bind(owner.as_uuid()).bind(ids);
    Ok(changed.execute(pool).await?.rows_affected() > 0)
}

/// Put those of `messages` that `owner` finished back where they were; whether that
/// changed anything. One so old that the sweep would soon finish it again counts as
/// newer, so it stays [`PUT_BACK_DAYS`].
pub async fn put_back(
    pool: &PgPool,
    owner: UserId,
    messages: &[MessageId],
) -> Result<bool, AppError> {
    const SQL: &str = concat!(
        with_theirs!("i.done_at IS NOT NULL"),
        "UPDATE inbox_items i SET done_at = NULL, \
             since = greatest(i.since, now() - make_interval(days => $3)) \
         FROM theirs t WHERE i.user_id = $1 AND i.message_id = t.message_id"
    );
    let ids: Vec<Uuid> = messages.iter().map(|m| m.as_uuid()).collect();
    let changed = sqlx::query(SQL)
        .bind(owner.as_uuid())
        .bind(ids)
        .bind(OPEN_DAYS - PUT_BACK_DAYS);
    Ok(changed.execute(pool).await?.rows_affected() > 0)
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
        let text = cursor.encode(List::Done);
        assert_eq!(Cursor::decode(&text, List::Done).unwrap(), cursor);
        for bad in ["", ".", "o.", "o.1.", "o.a.b", "1.2", &text] {
            assert!(Cursor::decode(bad, List::Open).is_err(), "{bad:?}");
        }
    }
}
