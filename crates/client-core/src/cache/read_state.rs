//! Read state (M1 slice 6): where you have read each channel up to, and unread counts.
//!
//! Your read position in a channel is the further of the stored mark and your own newest
//! message there (replying reads what came before). Every device derives this from its
//! own cache, so sending costs no extra request.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use yapp_domain::{ChannelId, MessageId, Seq, UserId};

use super::codec::{blob, uuid_at};
use super::view::{self, MessageView};
use super::{Cache, inbox, seq};
use crate::error::Result;

/// Unread counts stop at this many cached messages (the sidebar shows "99+").
pub const UNREAD_COUNT_CAP: u32 = 100;

/// SQL for a message you read in its thread: it's in the channel too ("Also send to
/// # channel"), where it may be unread still.
const READ_IN_THREAD: &str = "EXISTS (SELECT 1 FROM thread_follows f
    WHERE f.root_id = messages.thread_root AND messages.thread_seq <= f.read_seq)";

impl Cache {
    /// You have read `channel` up to its newest message here. Returns the new mark if it
    /// moved, to tell the server.
    pub async fn mark_read_to_newest(&self, channel: ChannelId) -> Result<Option<Seq>> {
        self.inner
            .writer
            .run(move |conn| {
                let id = blob(channel.as_uuid());
                let newest: Option<i64> = conn.query_row(
                    "SELECT max(seq) FROM messages WHERE channel_id = ?1",
                    [&id],
                    |r| r.get(0),
                )?;
                let Some(newest) = newest else {
                    return Ok(None);
                };
                let moved = conn.execute(
                    "UPDATE channels SET last_read_seq = ?2 WHERE id = ?1 AND last_read_seq < ?2",
                    params![id, newest],
                )?;
                if moved == 1 {
                    seq(newest).map(Some)
                } else {
                    Ok(None)
                }
            })
            .await
    }

    /// Another device read `channel` up to `seq` (the mark never moves back). Returns
    /// whether it moved.
    pub async fn set_read(&self, channel: ChannelId, seq: Seq) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let moved = conn.execute(
                    "UPDATE channels SET last_read_seq = ?2 WHERE id = ?1 AND last_read_seq < ?2",
                    params![blob(channel.as_uuid()), seq.get()],
                )?;
                Ok(moved == 1)
            })
            .await
    }

    /// You marked `channel` unread to just after `seq`: the mark goes back to it (never
    /// forward). Returns whether it moved.
    pub async fn set_read_back(&self, channel: ChannelId, seq: Seq) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let moved = conn.execute(
                    "UPDATE channels SET last_read_seq = ?2 WHERE id = ?1 AND last_read_seq > ?2",
                    params![blob(channel.as_uuid()), seq.get()],
                )?;
                Ok(moved == 1)
            })
            .await
    }

    /// Another device marked `channel` unread: the mark is `seq` now, wherever it was.
    /// Returns whether it moved.
    pub async fn set_read_exact(&self, channel: ChannelId, seq: Seq) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let moved = conn.execute(
                    "UPDATE channels SET last_read_seq = ?2 WHERE id = ?1 AND last_read_seq <> ?2",
                    params![blob(channel.as_uuid()), seq.get()],
                )?;
                Ok(moved == 1)
            })
            .await
    }

    /// Others' unread messages in `channel` for `me`; 0 for an unknown channel.
    pub fn unread(&self, channel: ChannelId, me: UserId) -> Result<u32> {
        self.inner.reads.with(|conn| {
            let id = blob(channel.as_uuid());
            let row: Option<(i64, i64)> = conn
                .query_row(
                    "SELECT last_read_seq, base_seq FROM channels WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match row {
                Some((mark, base)) => unread_count(conn, &id, &blob(me.as_uuid()), mark, base),
                None => Ok(0),
            }
        })
    }

    /// Whether every message after where `me` has read `channel` up to is held here (or
    /// was, until deleted), so the first new one is the first there is: not when this
    /// device was far behind and took only the newest page.
    pub fn holds_unread(&self, channel: ChannelId, me: UserId) -> Result<bool> {
        self.inner.reads.with(|conn| {
            let id = blob(channel.as_uuid());
            let row: Option<(i64, i64)> = conn
                .query_row(
                    "SELECT last_read_seq, base_seq FROM channels WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match row {
                Some((mark, base)) => {
                    let read = read_position(conn, &id, &blob(me.as_uuid()), mark)?;
                    Ok(never_held(conn, &id, read, base)? == 0)
                }
                None => Ok(true),
            }
        })
    }

    /// The channels the server has newer messages in than this device was given yet, unless
    /// they're read: what's unread there isn't all counted ([`Self::unread`]).
    pub fn still_catching_up(&self) -> Result<HashSet<ChannelId>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT id FROM channels WHERE latest_seq > contiguous_seq \
                 AND latest_seq > last_read_seq",
            )?;
            let behind = stmt.query_map([], |r| Ok(ChannelId::from_uuid(uuid_at(r, 0)?)))?;
            Ok(behind.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Unread messages in the conversation `channel` that were to reach `me`, as the sidebar
    /// lists count them: not those sent silently, nor any by someone `blocked`.
    pub fn waiting(
        &self,
        channel: ChannelId,
        me: UserId,
        blocked: impl Fn(UserId) -> bool,
    ) -> Result<u32> {
        self.inner.reads.with(|conn| {
            let id = blob(channel.as_uuid());
            let row: Option<(i64, i64)> = conn
                .query_row(
                    "SELECT last_read_seq, base_seq FROM channels WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match row {
                Some((mark, base)) => {
                    waiting_count(conn, &id, &blob(me.as_uuid()), mark, base, &blocked)
                }
                None => Ok(0),
            }
        })
    }

    /// Unread messages in `channel` that mention `username` (`me`'s), as the sidebar
    /// lists count them: none by someone `blocked`.
    pub fn unread_mentions(
        &self,
        channel: ChannelId,
        me: UserId,
        username: &str,
        blocked: impl Fn(UserId) -> bool,
    ) -> Result<u32> {
        self.inner.reads.with(|conn| {
            let id = blob(channel.as_uuid());
            let mark: Option<i64> = conn
                .query_row(
                    "SELECT last_read_seq FROM channels WHERE id = ?1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            match mark {
                Some(mark) => {
                    unread_mentions(conn, &id, &blob(me.as_uuid()), username, mark, &blocked)
                }
                None => Ok(0),
            }
        })
    }

    /// Where `me` has read `channel` up to: messages after it are new.
    pub fn read_up_to(&self, channel: ChannelId, me: UserId) -> Result<Seq> {
        self.inner.reads.with(|conn| {
            let id = blob(channel.as_uuid());
            let mark: Option<i64> = conn
                .query_row(
                    "SELECT last_read_seq FROM channels WHERE id = ?1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            seq(read_position(
                conn,
                &id,
                &blob(me.as_uuid()),
                mark.unwrap_or(0),
            )?)
        })
    }
}

impl Cache {
    /// Others' messages in `channel` after `after`, newest first, at most `limit`;
    /// not deleted ones. For telling what is new since a point (notifications).
    pub fn others_messages_after(
        &self,
        channel: ChannelId,
        me: UserId,
        after: Seq,
        limit: usize,
    ) -> Result<Vec<MessageView>> {
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "{} WHERE m.channel_id = ?1 AND m.seq > ?2 AND m.author_id <> ?3 \
                 AND NOT m.deleted ORDER BY m.seq DESC LIMIT ?4",
                view::SELECT_ROWS
            ))?;
            let rows = stmt.query_map(
                params![
                    blob(channel.as_uuid()),
                    after.get(),
                    blob(me.as_uuid()),
                    i64::try_from(limit).unwrap_or(i64::MAX)
                ],
                |r| view::map_row(r, &over),
            )?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

impl Cache {
    /// Others' replies in the thread under `root` after `after`, as
    /// [`Self::others_messages_after`] gives a channel's messages.
    pub fn others_replies_after(
        &self,
        root: MessageId,
        me: UserId,
        after: Seq,
        limit: usize,
    ) -> Result<Vec<MessageView>> {
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "{} WHERE m.thread_root = ?1 AND m.thread_seq > ?2 AND m.author_id <> ?3 \
                 AND NOT m.deleted ORDER BY m.thread_seq DESC LIMIT ?4",
                view::SELECT_ROWS
            ))?;
            let rows = stmt.query_map(
                params![
                    blob(root.as_uuid()),
                    after.get(),
                    blob(me.as_uuid()),
                    i64::try_from(limit).unwrap_or(i64::MAX)
                ],
                |r| view::map_row(r, &over),
            )?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

/// The further of the stored mark and `me`'s own newest message in the channel.
fn read_position(conn: &Connection, channel: &[u8], me: &[u8], mark: i64) -> Result<i64> {
    let own: Option<i64> = conn
        .prepare_cached("SELECT max(seq) FROM messages WHERE channel_id = ?1 AND author_id = ?2")?
        .query_row(params![channel, me], |r| r.get(0))?;
    Ok(mark.max(own.unwrap_or(0)))
}

/// Unread messages in a channel that mention `username` (`me`'s): others' messages after
/// the read position that the cache holds, counted up to [`UNREAD_COUNT_CAP`].
/// One sent silently (#165) isn't counted, nor a forwarded copy (its `@name`s were for
/// the original's readers), nor one you finished in Activity or read in its thread, nor one
/// by someone `blocked`: unread, but no badge.
pub(super) fn unread_mentions(
    conn: &Connection,
    channel: &[u8],
    me: &[u8],
    username: &str,
    mark: i64,
    blocked: &impl Fn(UserId) -> bool,
) -> Result<u32> {
    let read = read_position(conn, channel, me, mark)?;
    let needle = format!("@{}", username.to_lowercase());
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT body, id, author_id FROM messages WHERE channel_id = ?1 AND seq > ?2
         AND NOT deleted AND NOT silent AND forwarded IS NULL AND author_id <> ?3
         AND instr(lower(body), ?4) > 0 AND NOT {READ_IN_THREAD} ORDER BY seq DESC"
    ))?;
    let found = stmt.query_map(params![channel, read, me, needle], |r| {
        let author = UserId::from_uuid(uuid_at(r, 2)?);
        Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?, author))
    })?;
    let mut count = 0;
    for mention in found {
        let (body, message, author) = mention?;
        if !blocked(author)
            && yapp_domain::mentions(&body, username)
            && !inbox::finished(conn, &message)?
        {
            count += 1;
            if count == UNREAD_COUNT_CAP {
                break;
            }
        }
    }
    Ok(count)
}

/// Unread messages in a conversation that were to reach `me`: of what [`unread_count`]
/// counts, not those sent silently (#165), read in their thread, or by someone `blocked`. Of
/// what the cache never held nobody knows, so it's counted, unless you're there with only
/// someone blocked.
pub(super) fn waiting_count(
    conn: &Connection,
    channel: &[u8],
    me: &[u8],
    mark: i64,
    base_seq: i64,
    blocked: &impl Fn(UserId) -> bool,
) -> Result<u32> {
    let read = read_position(conn, channel, me, mark)?;
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT author_id FROM messages WHERE channel_id = ?1 AND seq > ?2 AND NOT deleted
         AND NOT silent AND author_id <> ?3 AND NOT {READ_IN_THREAD} ORDER BY seq DESC"
    ))?;
    let author = |r: &rusqlite::Row<'_>| Ok(UserId::from_uuid(uuid_at(r, 0)?));
    let mut count = 0;
    for by in stmt.query_map(params![channel, read, me], author)? {
        if !blocked(by?) {
            count += 1;
            if count == UNREAD_COUNT_CAP {
                break;
            }
        }
    }
    let missing = never_held(conn, channel, read, base_seq)?;
    if missing == 0 {
        return Ok(count);
    }
    let others: Vec<UserId> = conn
        .prepare_cached(
            "SELECT user_id FROM direct_members WHERE channel_id = ?1 AND user_id <> ?2",
        )?
        .query_map(params![channel, me], author)?
        .collect::<rusqlite::Result<_>>()?;
    match others[..] {
        [one] if blocked(one) => Ok(count),
        _ => Ok(count.saturating_add(u32::try_from(missing).unwrap_or(u32::MAX))),
    }
}

/// Unread messages in a channel for `me`: others' messages after the read position that
/// aren't deleted, counted up to [`UNREAD_COUNT_CAP`] in the cache, plus any history
/// after the read position that this cache never held.
pub(super) fn unread_count(
    conn: &Connection,
    channel: &[u8],
    me: &[u8],
    mark: i64,
    base_seq: i64,
) -> Result<u32> {
    let read = read_position(conn, channel, me, mark)?;
    let cached: i64 = conn
        .prepare_cached(
            "SELECT count(*) FROM (SELECT 1 FROM messages WHERE channel_id = ?1 AND seq > ?2
             AND NOT deleted AND author_id <> ?3 LIMIT ?4)",
        )?
        .query_row(params![channel, read, me, UNREAD_COUNT_CAP], |r| r.get(0))?;
    let missing = never_held(conn, channel, read, base_seq)?;
    Ok(u32::try_from(cached + missing).unwrap_or(u32::MAX))
}

/// How many messages after `read` this cache never held: those up to `base_seq` (below
/// the page it adopted when far behind) that no older page has brought since.
fn never_held(conn: &Connection, channel: &[u8], read: i64, base_seq: i64) -> Result<i64> {
    if base_seq <= read {
        return Ok(0);
    }
    let back: i64 = conn
        .prepare_cached(
            "SELECT count(*) FROM messages WHERE channel_id = ?1 AND seq > ?2 AND seq <= ?3",
        )?
        .query_row(params![channel, read, base_seq], |r| r.get(0))?;
    Ok((base_seq - read - back).max(0))
}
