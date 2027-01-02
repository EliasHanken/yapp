//! What you changed and the server hasn't taken yet (#1249), such as a reaction you gave in a
//! tunnel. It's on the disk, as the outbox is, so it arrives after a restart too: in each
//! channel in the order you did it, and once. Your last word on a thing takes the place of the
//! one before.
//!
//! It's laid over what's read here ([`crate::at_once::Over`]) and never mixed into it, so a
//! refusal goes back by forgetting it.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};
use yapp_protocol::http::ReactionDto;

use super::codec::{blob, uuid_at};
use super::{Cache, channel_exists, held_reactions, store_reactions};
use crate::error::{ClientError, Result};

pub(super) const TABLE: &str = include_str!("waiting.sql");

/// What you want to be so. Kept as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Wanted {
    /// Your `emoji` on `message`, or not any more.
    Reaction {
        message: MessageId,
        emoji: ReactionEmoji,
        on: bool,
    },
}

impl Wanted {
    /// What it's about: only your last word on that waits.
    fn about(&self) -> String {
        match self {
            Wanted::Reaction { message, emoji, .. } => format!("reaction {message} {emoji}"),
        }
    }
}

/// A change that waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waiting {
    /// Its place in the order, and its name: changed again, it has a new one.
    pub turn: i64,
    pub channel: ChannelId,
    pub wanted: Wanted,
    pub since_ms: i64,
    pub attempts: i64,
}

/// What's next, as [`Cache::next_changes`] says.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Next {
    /// To send now: the first in each channel.
    pub due: Vec<Waiting>,
    /// When the next of the others is.
    pub then_ms: Option<i64>,
    /// The channels where nothing goes before then.
    pub later: HashSet<ChannelId>,
}

/// All that waits, in order, each with when it's tried next. One this app can't read, as from a
/// newer one, is left alone.
fn all(conn: &Connection) -> Result<Vec<(Waiting, i64)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT turn, channel_id, wanted, since_ms, attempts, next_attempt_ms
         FROM waiting_changes ORDER BY turn",
    )?;
    let rows = stmt.query_map([], |r| {
        let wanted = serde_json::from_str(&r.get::<_, String>(2)?).ok();
        let (turn, channel) = (r.get(0)?, ChannelId::from_uuid(uuid_at(r, 1)?));
        let (since_ms, attempts, next) = (r.get(3)?, r.get(4)?, r.get(5)?);
        let waiting = |wanted| Waiting {
            turn,
            channel,
            wanted,
            since_ms,
            attempts,
        };
        Ok(wanted.map(|wanted| (waiting(wanted), next)))
    })?;
    Ok(rows
        .filter_map(rusqlite::Result::transpose)
        .collect::<rusqlite::Result<_>>()?)
}

/// All that waits, in order, to lay over what's read from `conn` after this.
pub(super) fn over(conn: &Connection) -> Result<Vec<Waiting>> {
    Ok(all(conn)?.into_iter().map(|(waiting, _)| waiting).collect())
}

/// `turn` waits no more. False if it didn't: you changed it again, or its channel is gone.
fn forget(conn: &Connection, turn: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM waiting_changes WHERE turn = ?1", [turn])? == 1)
}

impl Cache {
    /// Keep what you want in `channel` until the server takes it. Its turn, and that of what you
    /// wanted of the same thing before, if that still waited.
    pub(crate) async fn keep_change(
        &self,
        channel: ChannelId,
        wanted: Wanted,
        now_ms: i64,
    ) -> Result<(i64, Option<i64>)> {
        let json =
            serde_json::to_string(&wanted).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                if !channel_exists(&tx, channel)? {
                    return Err(ClientError::UnknownChannel);
                }
                let before = tx
                    .query_row(
                        "DELETE FROM waiting_changes WHERE about = ?1 RETURNING turn",
                        [wanted.about()],
                        |r| r.get(0),
                    )
                    .optional()?;
                tx.execute(
                    "INSERT INTO waiting_changes (channel_id, about, wanted, since_ms, next_attempt_ms)
                     VALUES (?1, ?2, ?3, ?4, ?4)",
                    params![blob(channel.as_uuid()), wanted.about(), json, now_ms],
                )?;
                let turn = tx.last_insert_rowid();
                tx.commit()?;
                Ok((turn, before))
            })
            .await
    }

    /// What to send at `now_ms`: in each channel only the first, so that the next one goes once
    /// that's answered.
    pub(crate) fn next_changes(&self, now_ms: i64) -> Result<Next> {
        let all = self.inner.reads.with(all)?;
        let (mut next, mut seen) = (Next::default(), HashSet::new());
        for (waiting, at) in all {
            if !seen.insert(waiting.channel) {
                continue;
            }
            match at <= now_ms {
                true => next.due.push(waiting),
                false => {
                    next.then_ms = Some(next.then_ms.map_or(at, |then| then.min(at)));
                    next.later.insert(waiting.channel);
                }
            }
        }
        Ok(next)
    }

    /// The server took the reaction that waited at `turn`: `message`'s are `reactions` at `rev`.
    /// Both in one step, so that it's never counted twice or not at all.
    pub(crate) async fn reaction_taken(
        &self,
        turn: i64,
        message: MessageId,
        rev: u64,
        reactions: Vec<ReactionDto>,
    ) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let id = blob(message.as_uuid());
                // As new as what's held, or newer: it's the whole truth for you.
                if held_reactions(&tx, &id)?.is_some_and(|(held, _)| rev >= held) {
                    store_reactions(&tx, &id, rev, &reactions)?;
                }
                forget(&tx, turn)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// The server refused what waited at `turn`. Whether you still wanted it.
    pub(crate) async fn change_refused(&self, turn: i64) -> Result<bool> {
        self.inner.writer.run(move |conn| forget(conn, turn)).await
    }

    /// Try `turn` again at `at_ms`; not before then if the server `said` so.
    pub(crate) async fn put_off_change(&self, turn: i64, at_ms: i64, said: bool) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE waiting_changes SET attempts = attempts + 1, next_attempt_ms = ?2,
                     told_to_wait = ?3 WHERE turn = ?1",
                    params![turn, at_ms, said],
                )?;
                Ok(())
            })
            .await
    }

    /// There's a connection: try everything now, except what the server told to wait.
    pub(crate) async fn make_changes_due(&self, now_ms: i64) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE waiting_changes SET next_attempt_ms = ?1
                     WHERE next_attempt_ms > ?1 AND NOT told_to_wait",
                    [now_ms],
                )?;
                Ok(())
            })
            .await
    }

    /// How many changes the server hasn't taken yet.
    pub fn changes_waiting(&self) -> Result<u32> {
        self.inner.reads.with(|conn| {
            Ok(conn.query_row("SELECT count(*) FROM waiting_changes", [], |r| r.get(0))?)
        })
    }
}

#[cfg(test)]
mod tests {
    use yapp_protocol::http::{DirectDto, UserDto};

    use super::*;

    async fn cache(dir: &tempfile::TempDir, channels: &[ChannelId]) -> Cache {
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let direct = |id: &ChannelId| {
            let json = serde_json::json!({ "id": id, "members": Vec::<UserDto>::new(),
                "latest_seq": 0 });
            serde_json::from_value::<DirectDto>(json).unwrap()
        };
        let all = channels.iter().map(direct).collect();
        cache.upsert_directory(Vec::new(), all).await.unwrap();
        cache
    }

    fn reaction(message: MessageId, emoji: &str, on: bool) -> Wanted {
        let emoji = ReactionEmoji::parse(emoji).unwrap();
        Wanted::Reaction { message, emoji, on }
    }

    fn turns(next: &Next) -> Vec<i64> {
        next.due.iter().map(|w| w.turn).collect()
    }

    #[tokio::test]
    async fn the_first_in_each_channel_goes_and_one_that_fails_holds_up_only_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, m) = (ChannelId::new(), ChannelId::new(), MessageId::new());
        let c = cache(&dir, &[a, b]).await;
        let keep = async |channel, wanted| c.keep_change(channel, wanted, 100).await.unwrap();
        let (one, _) = keep(a, reaction(m, "🍕", true)).await;
        let (two, _) = keep(a, reaction(m, "🎬", true)).await;
        let (other, _) = keep(b, reaction(MessageId::new(), "🍕", true)).await;
        assert_eq!(turns(&c.next_changes(99).unwrap()), [] as [i64; 0]);
        assert_eq!(c.next_changes(99).unwrap().then_ms, Some(100));
        assert_eq!(turns(&c.next_changes(100).unwrap()), [one, other]);

        c.put_off_change(one, 500, false).await.unwrap();
        let next = c.next_changes(100).unwrap();
        assert_eq!((turns(&next), next.then_ms), (vec![other], Some(500)));
        assert_eq!(next.later, HashSet::from([a]));
        c.make_changes_due(200).await.unwrap();
        assert_eq!(turns(&c.next_changes(200).unwrap()), [one, other]);
        c.put_off_change(one, 500, true).await.unwrap();
        c.make_changes_due(200).await.unwrap();
        assert_eq!(
            turns(&c.next_changes(200).unwrap()),
            [other],
            "told to wait"
        );

        assert!(c.change_refused(one).await.unwrap());
        assert_eq!(turns(&c.next_changes(200).unwrap()), [two, other]);
    }

    #[tokio::test]
    async fn changed_again_on_its_way_it_goes_again_and_the_old_answer_ends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (a, m) = (ChannelId::new(), MessageId::new());
        let c = cache(&dir, &[a]).await;
        let (on, none) = (c.keep_change(a, reaction(m, "🍕", true), 1).await).unwrap();
        let off = reaction(m, "🍕", false);
        let (again, before) = c.keep_change(a, off.clone(), 2).await.unwrap();
        assert_eq!((none, before), (None, Some(on)));
        c.reaction_taken(on, m, 1, Vec::new()).await.unwrap();
        let next = c.next_changes(2).unwrap().due.remove(0);
        assert_eq!((next.turn, next.wanted), (again, off));
        assert!(!c.change_refused(on).await.unwrap(), "not wanted any more");
        assert_eq!(c.changes_waiting().unwrap(), 1);
    }

    /// As from a newer app. It stays, and what comes after it goes.
    #[tokio::test]
    async fn one_this_app_cant_read_holds_nothing_up() {
        let dir = tempfile::tempdir().unwrap();
        let (a, m) = (ChannelId::new(), MessageId::new());
        let c = cache(&dir, &[a]).await;
        let (odd, _) = (c.keep_change(a, reaction(m, "🎬", true), 1).await).unwrap();
        let (one, _) = (c.keep_change(a, reaction(m, "🍕", true), 1).await).unwrap();
        let sql = "UPDATE waiting_changes SET wanted = '{\"kind\":\"later\"}' WHERE turn = ?1";
        let odd = c
            .inner
            .writer
            .run(move |conn| Ok(conn.execute(sql, [odd])?));
        assert_eq!(odd.await.unwrap(), 1);
        assert_eq!(turns(&c.next_changes(1).unwrap()), [one]);
        assert_eq!(c.changes_waiting().unwrap(), 2);
    }

    #[tokio::test]
    async fn what_waits_in_a_channel_goes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let (a, m) = (ChannelId::new(), MessageId::new());
        let c = cache(&dir, &[a]).await;
        let wanted = reaction(m, "🍕", true);
        c.keep_change(a, wanted.clone(), 1).await.unwrap();
        c.remove_channel(a).await.unwrap();
        assert_eq!(c.changes_waiting().unwrap(), 0);
        let late = c.keep_change(a, wanted, 1).await;
        assert!(matches!(late, Err(ClientError::UnknownChannel)));
    }
}
