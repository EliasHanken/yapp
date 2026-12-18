//! What the cache knows of how far each thread is caught up (ADR-0015, threads plan
//! slice 3): a thread's resume cursor (`threads.contiguous_seq`) against how far its
//! summary says it goes, and which threads behind are yours to catch up at once.

use std::ops::RangeInclusive;

use rusqlite::OptionalExtension;
use yapp_domain::{ChannelId, MessageId, Seq, UserId};

use super::codec::{blob, uuid_at};
use super::{Cache, seq};
use crate::error::Result;

/// The thread under `t.root_id` is yours to keep caught up: you follow it, as the server
/// said (threads slice 6), or, with no word from it (an older server, or not yet), you're
/// in it: you wrote the message it's under, or a reply in it. All are index lookups (the
/// follow's key; the message's id; `messages_thread_author`).
const YOU_ARE_IN: &str =
    "coalesce((SELECT f.following FROM thread_follows f WHERE f.root_id = t.root_id),
     EXISTS (SELECT 1 FROM messages r WHERE r.id = t.root_id AND r.author_id = ?1)
     OR EXISTS (SELECT 1 FROM messages m
         WHERE m.thread_root = t.root_id AND m.author_id = ?1))";

/// Threads behind that you're in, the one active last first. Only threads with a hole
/// are visited (the partial index `threads_behind`, which also gives the order).
fn threads_behind_sql() -> String {
    format!(
        "SELECT t.channel_id, t.root_id FROM threads t
         WHERE t.contiguous_seq < t.last_seq AND {YOU_ARE_IN}
         ORDER BY t.last_reply_at_ms DESC"
    )
}

impl Cache {
    /// How far the thread under `root` is held without gaps, and how far its summary
    /// says it goes; `None` if no summary is held.
    pub(crate) fn thread_cursor(&self, root: MessageId) -> Result<Option<(Seq, Seq)>> {
        self.inner.reads.with(|conn| {
            let cursor: Option<(i64, i64)> = conn
                .query_row(
                    "SELECT contiguous_seq, last_seq FROM threads WHERE root_id = ?1",
                    [blob(root.as_uuid())],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            cursor
                .map(|(held, last)| Ok((seq(held)?, seq(last)?)))
                .transpose()
        })
    }

    /// The replies missing at the end of the thread under `root`: after those held
    /// without gaps, up to the last its summary counts (ADR-0015). `None` when caught
    /// up, or when no summary is held to say.
    pub fn thread_hole(&self, root: MessageId) -> Result<Option<RangeInclusive<Seq>>> {
        Ok(match self.thread_cursor(root)? {
            Some((held, last)) if held < last => Some(seq(held.get() + 1)?..=last),
            _ => None,
        })
    }

    /// The `before_seq` to fetch older replies of the thread under `root` from: the
    /// start of the newest run of replies held, or `None` once the thread's start is
    /// held (or none of it is: catching up fetches the newest page first).
    pub fn thread_older_cursor(&self, root: MessageId) -> Result<Option<Seq>> {
        self.inner.reads.with(|conn| {
            let start: Option<i64> = conn.query_row(
                "SELECT MAX(m.thread_seq) FROM messages m
                 WHERE m.thread_root = ?1 AND m.thread_seq IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM messages p
                     WHERE p.thread_root = m.thread_root AND p.thread_seq = m.thread_seq - 1)",
                [blob(root.as_uuid())],
                |r| r.get(0),
            )?;
            match start {
                None | Some(1) => Ok(None),
                Some(s) => Ok(Some(seq(s)?)),
            }
        })
    }

    /// Threads with a hole that you're in (you wrote the message they're under, or a
    /// reply in them), the one active last first, across channels. They are caught up
    /// without being opened; others wait to be. (Following by hand and by mention
    /// comes with the server's follow state, threads plan slice 6.)
    pub fn threads_behind(&self, me: UserId) -> Result<Vec<(ChannelId, MessageId)>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&threads_behind_sql())?;
            let rows = stmt.query_map([blob(me.as_uuid())], |r| {
                Ok((
                    ChannelId::from_uuid(uuid_at(r, 0)?),
                    MessageId::from_uuid(uuid_at(r, 1)?),
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The message in `channel` whose thread had a reply most recently (one with replies
    /// left, and its root held here), if any: what "Open the latest thread" opens.
    pub fn latest_thread(&self, channel: ChannelId) -> Result<Option<MessageId>> {
        self.inner.reads.with(|conn| {
            let root = conn
                .prepare_cached(
                    "SELECT t.root_id FROM threads t JOIN messages m ON m.id = t.root_id
                     WHERE t.channel_id = ?1 AND t.reply_count > 0
                     ORDER BY t.last_reply_at_ms DESC LIMIT 1",
                )?
                .query_row([blob(channel.as_uuid())], |r| uuid_at(r, 0))
                .optional()?;
            Ok(root.map(MessageId::from_uuid))
        })
    }

    /// Whether the thread under `root` is behind and you're in it: a summary that just
    /// arrived asks to be caught up.
    pub(crate) fn behind_and_yours(&self, root: MessageId, me: UserId) -> Result<bool> {
        self.inner.reads.with(|conn| {
            let sql = format!(
                "SELECT EXISTS (SELECT 1 FROM threads t
                 WHERE t.root_id = ?2 AND t.contiguous_seq < t.last_seq AND {YOU_ARE_IN})"
            );
            let yes: bool = conn
                .prepare_cached(&sql)?
                .query_row([blob(me.as_uuid()), blob(root.as_uuid())], |r| r.get(0))?;
            Ok(yes)
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn plan(cache: &Cache, sql: &str) -> String {
        cache
            .inner
            .reads
            .with(|conn| {
                let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                let rows =
                    stmt.query_map([blob(UserId::new().as_uuid())], |r| r.get::<_, String>(3))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.join("\n"))
            })
            .unwrap()
    }

    #[test]
    fn threads_behind_reads_only_threads_with_a_hole_through_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let plan = plan(&cache, &threads_behind_sql());
        assert!(
            plan.contains("SCAN t USING INDEX threads_behind"),
            "only threads with a hole, in order:\n{plan}"
        );
        assert!(
            plan.contains("USING COVERING INDEX messages_thread_author"),
            "your replies by index:\n{plan}"
        );
        assert!(
            !plan.contains("SCAN m") && !plan.contains("SCAN r"),
            "{plan}"
        );
        assert!(!plan.contains("TEMP B-TREE"), "no sort:\n{plan}");
    }
}
