//! Forum channels (docs/plans/2026-12-17-forum.md): listing a forum's posts. A post is
//! made by [`crate::messaging::post_message`] with a title ([`Content::as_post`]); its
//! replies are its thread, and each moves it up by activity.
//!
//! [`Content::as_post`]: crate::messaging::Content::as_post

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::forum::{ForumPageResponse, ForumSort, MAX_FORUM_PAGE};
use yapp_protocol::http::MessageDto;

use crate::authz;
use crate::error::AppError;
use crate::messaging::{MessageRow, select_messages};

/// A deleted post is listed only while its thread has replies.
macro_rules! shown {
    () => {
        "(m.deleted_at IS NULL OR EXISTS \
         (SELECT 1 FROM threads t WHERE t.root_id = m.id AND t.reply_count > 0))"
    };
}

/// Where the next page of a forum starts. Opaque to apps: [`Cursor::encode`] and
/// [`Cursor::decode`] are its only spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    /// By activity: the first page's time (`as_of`), and the last post listed. Later
    /// pages leave out posts active after `as_of`: only the latest activity is stored,
    /// so their old place is unknown, and the live frames already moved them to the top.
    Activity {
        as_of: OffsetDateTime,
        last_activity_at: OffsetDateTime,
        root: Uuid,
    },
    /// Newest first: the last post's seq.
    New { seq: i64 },
}

impl Cursor {
    pub fn encode(&self) -> String {
        match self {
            Cursor::Activity {
                as_of,
                last_activity_at,
                root,
            } => format!(
                "a.{}.{}.{}",
                as_of.unix_timestamp_nanos(),
                last_activity_at.unix_timestamp_nanos(),
                root.simple()
            ),
            Cursor::New { seq } => format!("n.{seq}"),
        }
    }

    pub fn decode(text: &str, sort: ForumSort) -> Result<Cursor, AppError> {
        let bad = || AppError::InvalidRequest("not a cursor from this forum's pages".into());
        let time = |n: &str| {
            n.parse::<i128>()
                .ok()
                .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n).ok())
                .ok_or_else(bad)
        };
        let parts: Vec<&str> = text.split('.').collect();
        match (sort, parts.as_slice()) {
            (ForumSort::Activity, ["a", as_of, last, root]) => Ok(Cursor::Activity {
                as_of: time(as_of)?,
                last_activity_at: time(last)?,
                root: Uuid::try_parse(root).map_err(|_| bad())?,
            }),
            (ForumSort::New, ["n", seq]) => Ok(Cursor::New {
                seq: seq.parse().map_err(|_| bad())?,
            }),
            _ => Err(bad()),
        }
    }
}

/// One page of `channel`'s posts as `viewer` sees them, sorted by `sort`, from `before`
/// (a cursor from the previous page), at most `limit`. Each post is its root with its
/// thread summary; a deleted post shows only while it has replies. A forum `viewer`
/// can't read is not found; a channel that isn't a forum has no posts to list.
pub async fn page(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    sort: ForumSort,
    before: Option<Cursor>,
    limit: usize,
) -> Result<ForumPageResponse, AppError> {
    if !(1..=MAX_FORUM_PAGE).contains(&limit) {
        return Err(AppError::InvalidRequest(format!(
            "a page lists 1 to {MAX_FORUM_PAGE} posts"
        )));
    }
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let medium: String = sqlx::query_scalar("SELECT medium FROM channels WHERE id = $1")
        .bind(channel.as_uuid())
        .fetch_one(&mut *conn)
        .await?;
    if medium != ChannelMedium::Forum.as_str() {
        return Err(AppError::InvalidRequest("not a forum".into()));
    }
    let fetch = limit as i64 + 1;
    let (ids, as_of): (Vec<(Uuid, OffsetDateTime, i64)>, Option<OffsetDateTime>) = match sort {
        ForumSort::Activity => {
            let (as_of, after) = match before {
                None => {
                    let now: OffsetDateTime = sqlx::query_scalar("SELECT now()")
                        .fetch_one(&mut *conn)
                        .await?;
                    (now, None)
                }
                Some(Cursor::Activity {
                    as_of,
                    last_activity_at,
                    root,
                }) => (as_of, Some((last_activity_at, root))),
                Some(Cursor::New { .. }) => return Err(not_this_sort()),
            };
            let rows = sqlx::query_as(concat!(
                "SELECT fp.root_id, fp.last_activity_at, m.seq FROM forum_posts fp \
                 JOIN messages m ON m.id = fp.root_id \
                 WHERE fp.channel_id = $1 AND fp.last_activity_at <= $2 \
                 AND ($3::timestamptz IS NULL OR (fp.last_activity_at, fp.root_id) < ($3, $4)) \
                 AND ",
                shown!(),
                " \
                 ORDER BY fp.last_activity_at DESC, fp.root_id DESC LIMIT $5"
            ))
            .bind(channel.as_uuid())
            .bind(as_of)
            .bind(after.map(|a| a.0))
            .bind(after.map(|a| a.1))
            .bind(fetch)
            .fetch_all(&mut *conn)
            .await?;
            (rows, Some(as_of))
        }
        ForumSort::New => {
            let after = match before {
                None => None,
                Some(Cursor::New { seq }) => Some(seq),
                Some(Cursor::Activity { .. }) => return Err(not_this_sort()),
            };
            let rows = sqlx::query_as(concat!(
                "SELECT fp.root_id, fp.last_activity_at, m.seq FROM forum_posts fp \
                 JOIN messages m ON m.id = fp.root_id \
                 WHERE fp.channel_id = $1 AND ($2::bigint IS NULL OR m.seq < $2) AND ",
                shown!(),
                " \
                 ORDER BY m.seq DESC LIMIT $3"
            ))
            .bind(channel.as_uuid())
            .bind(after)
            .bind(fetch)
            .fetch_all(&mut *conn)
            .await?;
            (rows, None)
        }
    };
    let more = ids.len() > limit;
    let listed = &ids[..ids.len().min(limit)];
    let next_cursor = match (more, listed.last(), as_of) {
        (false, _, _) | (_, None, _) => None,
        (true, Some(&(root, last_activity_at, _)), Some(as_of)) => Some(Cursor::Activity {
            as_of,
            last_activity_at,
            root,
        }),
        (true, Some(&(_, _, seq)), None) => Some(Cursor::New { seq }),
    };
    let wanted: Vec<Uuid> = listed.iter().map(|r| r.0).collect();
    let rows: Vec<MessageRow> = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = ANY($1)"))
        .bind(&wanted)
        .fetch_all(&mut *conn)
        .await?;
    let mut posts: Vec<MessageDto> = rows
        .into_iter()
        .map(MessageRow::into_dto)
        .collect::<Result<_, _>>()?;
    posts.sort_by_key(|m| wanted.iter().position(|id| *id == m.id.as_uuid()));
    crate::reactions::attach(&mut conn, viewer, &mut posts).await?;
    crate::polls::attach_mine(&mut conn, viewer, &mut posts).await?;
    crate::channel_events::attach_mine(&mut conn, viewer, &mut posts).await?;
    crate::threads::attach(&mut conn, &mut posts).await?;
    Ok(ForumPageResponse {
        pinned: Vec::new(),
        posts,
        next_cursor: next_cursor.map(|c| c.encode()),
    })
}

fn not_this_sort() -> AppError {
    AppError::InvalidRequest("a cursor from a page in another order".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn a_cursor_reads_back_as_written_and_only_for_its_sort() {
        let at = Cursor::Activity {
            as_of: datetime!(2026-12-17 10:00:00.123456 UTC),
            last_activity_at: datetime!(2026-12-17 09:59:00 UTC),
            root: Uuid::from_u128(7),
        };
        assert_eq!(
            Cursor::decode(&at.encode(), ForumSort::Activity).unwrap(),
            at
        );
        assert!(Cursor::decode(&at.encode(), ForumSort::New).is_err());
        let new = Cursor::New { seq: 41 };
        assert_eq!(Cursor::decode(&new.encode(), ForumSort::New).unwrap(), new);
        for bad in ["", "a.1.2", "n.x", "a.1.2.not-a-uuid", "n.1.2"] {
            assert!(Cursor::decode(bad, ForumSort::Activity).is_err(), "{bad}");
            assert!(Cursor::decode(bad, ForumSort::New).is_err(), "{bad}");
        }
    }
}
