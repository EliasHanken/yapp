//! Which threads you follow and how far you've read each (ADR-0015, threads slice 6), as
//! the server last said (`thread.state`, `GET /v1/account/threads`) or as you read here.
//! A thread's unread are others' replies after your mark, counted only while you follow.
//! `following` is NULL until the server has said (a mark only read here): then whether
//! you're in a thread falls back to having written in it (ADR-0015, slice 3).

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};
use yapp_domain::{ChannelId, MessageId, Seq, UserId};
use yapp_protocol::http::{FollowedThreadDto, MAX_FOLLOWED_LISTED, ThreadStateDto};

use super::codec::{blob, uuid_at};
use super::{Cache, seq};
use crate::error::Result;

/// Your state in one thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadFollow {
    pub following: bool,
    pub read_seq: Seq,
}

/// A thread you follow, for the Threads list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowedThread {
    pub channel_id: ChannelId,
    pub root_id: MessageId,
    /// Others' replies after your read mark.
    pub unread: u32,
    /// You've just unfollowed it, and the server hasn't answered: don't show it.
    pub leaving: bool,
}

/// Others' replies in the thread under `?1` after `?3` (a thread seq), `?2` being you.
const OTHERS_AFTER: &str = "SELECT count(*) FROM messages
     WHERE thread_root = ?1 AND thread_seq > ?3 AND author_id <> ?2 AND NOT deleted
       AND state = 'sent'";

/// Keep `following`, and the later of the held and the given read mark.
const UPSERT: &str = "INSERT INTO thread_follows (root_id, channel_id, following, read_seq)
     VALUES (?1, ?2, ?3, ?4)
     ON CONFLICT (root_id) DO UPDATE SET following = excluded.following,
         read_seq = max(thread_follows.read_seq, excluded.read_seq)
     WHERE thread_follows.following IS NOT excluded.following
        OR thread_follows.read_seq < excluded.read_seq";

impl Cache {
    /// Take the server's word on your state in one thread. Returns whether it changed.
    pub async fn apply_thread_state(&self, state: ThreadStateDto) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let changed = conn.execute(
                    UPSERT,
                    params![
                        blob(state.root_id.as_uuid()),
                        blob(state.channel_id.as_uuid()),
                        state.following,
                        state.read_seq.get()
                    ],
                )?;
                Ok(changed == 1)
            })
            .await
    }

    /// The threads you follow are those `listed` (the server's list, their roots
    /// already applied); any other held as followed isn't any more. But the server lists
    /// only the newest [`MAX_FOLLOWED_LISTED`]: from a full list, follows older than its
    /// oldest are kept, as unknown. And those in `changed_meanwhile` (a `thread.state`
    /// came while the list was on its way) keep what that said. Returns how far you've
    /// read those listed where that's further than the list says.
    pub async fn replace_followed(
        &self,
        listed: Vec<FollowedThreadDto>,
        changed_meanwhile: &HashSet<MessageId>,
    ) -> Result<Vec<(ChannelId, MessageId, Seq)>> {
        let newer_than = (listed.len() >= MAX_FOLLOWED_LISTED)
            .then(|| {
                (listed.iter())
                    .filter_map(|t| t.root.thread.as_ref())
                    .map(|t| (t.last_reply_at.unix_timestamp_nanos() / 1_000_000) as i64)
                    .min()
            })
            .flatten();
        let keep = changed_meanwhile.clone();
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let seen: Vec<MessageId> = {
                    let mut stmt = tx.prepare(
                        "SELECT root_id FROM thread_follows WHERE following
                         AND (?1 IS NULL OR root_id IN
                             (SELECT root_id FROM threads WHERE last_reply_at_ms >= ?1))",
                    )?;
                    let rows = stmt.query_map([newer_than], |r| uuid_at(r, 0))?;
                    rows.map(|r| r.map(MessageId::from_uuid))
                        .collect::<rusqlite::Result<_>>()?
                };
                for root in seen.iter().filter(|root| !keep.contains(root)) {
                    tx.execute(
                        "UPDATE thread_follows SET following = 0 WHERE root_id = ?1",
                        [blob(root.as_uuid())],
                    )?;
                }
                for t in listed.iter().filter(|t| !keep.contains(&t.root.id)) {
                    tx.execute(
                        UPSERT,
                        params![
                            blob(t.root.id.as_uuid()),
                            blob(t.root.channel_id.as_uuid()),
                            true,
                            t.read_seq.get()
                        ],
                    )?;
                }
                let mut ahead = Vec::new();
                for t in &listed {
                    let held: Option<i64> = tx
                        .prepare_cached(
                            "SELECT read_seq FROM thread_follows
                             WHERE root_id = ?1 AND following AND read_seq > ?2",
                        )?
                        .query_row(params![blob(t.root.id.as_uuid()), t.read_seq.get()], |r| {
                            r.get(0)
                        })
                        .optional()?;
                    if let Some(read) = held {
                        ahead.push((t.root.channel_id, t.root.id, seq(read)?));
                    }
                }
                tx.commit()?;
                Ok(ahead)
            })
            .await
    }

    /// You've read the thread under `root` up to its newest reply held here: the new
    /// mark, if it moved (to tell the server).
    pub async fn mark_thread_read_to_newest(&self, root: MessageId) -> Result<Option<Seq>> {
        self.inner
            .writer
            .run(move |conn| {
                let root = blob(root.as_uuid());
                let moved: Option<i64> = conn
                    .query_row(
                        "INSERT INTO thread_follows (root_id, channel_id, following, read_seq)
                         SELECT m.thread_root, m.channel_id, NULL, max(m.thread_seq)
                         FROM messages m WHERE m.thread_root = ?1 AND m.thread_seq IS NOT NULL
                         GROUP BY m.thread_root, m.channel_id
                         ON CONFLICT (root_id) DO UPDATE SET read_seq = excluded.read_seq
                         WHERE thread_follows.read_seq < excluded.read_seq
                         RETURNING read_seq",
                        [&root],
                        |r| r.get(0),
                    )
                    .optional()?;
                moved.map(seq).transpose()
            })
            .await
    }

    /// Your state in the thread under `root`, if any is held.
    pub fn thread_follow(&self, root: MessageId) -> Result<Option<ThreadFollow>> {
        self.inner.reads.with(|conn| {
            let row: Option<(Option<bool>, i64)> = conn
                .prepare_cached(
                    "SELECT following, read_seq FROM thread_follows WHERE root_id = ?1",
                )?
                .query_row([blob(root.as_uuid())], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            row.map(|(following, read)| {
                Ok(ThreadFollow {
                    following: following.unwrap_or(false),
                    read_seq: seq(read)?,
                })
            })
            .transpose()
        })
    }

    /// Others' replies you haven't read in the thread under `root`; 0 unless you follow
    /// it (an unfollowed thread never counts as unread).
    pub fn thread_unread(&self, root: MessageId, me: UserId) -> Result<u32> {
        let Some(follow) = self.thread_follow(root)? else {
            return Ok(0);
        };
        if !follow.following {
            return Ok(0);
        }
        self.inner.reads.with(|conn| {
            let n: i64 = conn.prepare_cached(OTHERS_AFTER)?.query_row(
                params![
                    blob(root.as_uuid()),
                    blob(me.as_uuid()),
                    follow.read_seq.get()
                ],
                |r| r.get(0),
            )?;
            Ok(u32::try_from(n).unwrap_or(u32::MAX))
        })
    }

    /// The threads you follow, the one replied to last first, with their unread.
    pub fn followed_threads(&self, me: UserId) -> Result<Vec<FollowedThread>> {
        let followed: Vec<(ChannelId, MessageId, i64)> = self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT f.channel_id, f.root_id, f.read_seq FROM thread_follows f
                 LEFT JOIN threads t ON t.root_id = f.root_id
                 WHERE f.following
                 ORDER BY t.last_reply_at_ms IS NULL, t.last_reply_at_ms DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    ChannelId::from_uuid(uuid_at(r, 0)?),
                    MessageId::from_uuid(uuid_at(r, 1)?),
                    r.get(2)?,
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        self.inner.reads.with(|conn| {
            let mut count = conn.prepare_cached(OTHERS_AFTER)?;
            followed
                .into_iter()
                .map(|(channel_id, root_id, read)| {
                    let n: i64 = count.query_row(
                        params![blob(root_id.as_uuid()), blob(me.as_uuid()), read],
                        |r| r.get(0),
                    )?;
                    Ok(FollowedThread {
                        channel_id,
                        root_id,
                        unread: u32::try_from(n).unwrap_or(u32::MAX),
                        leaving: false,
                    })
                })
                .collect()
        })
    }
}
