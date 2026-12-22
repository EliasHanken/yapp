//! Activity (`inbox.v1`) on this device: the mentions and replies the server last listed,
//! and what you finished or put back that it hasn't taken yet.
//!
//! An item shows as open by, in this order: the later of your own waiting change and an
//! answer of yours still in the outbox (it finishes the item when it arrives, so it's
//! finished here at once, and as before if the answer is taken back or refused); what the
//! server said.
//!
//! Each write to an item gives it a new `stamp`. A list read from the server is only
//! believed about items not written since the read began: it may be older than they are.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use yapp_domain::{ChannelId, MessageId, Seq, UserId, WorkspaceId};
use yapp_protocol::http::MessageDto;
use yapp_protocol::inbox::{InboxItemDto, MAX_INBOX_DONE};

use super::codec::{blob, opt_uuid_at, uuid_at};
use super::view::MessageView;
use super::{Cache, read_state};
use crate::error::{ClientError, Result};

/// Whether message `m` answers item `i`, as the server decides it: `m` quotes it, or is
/// in its thread and its author had read that far.
macro_rules! answers {
    () => {
        "(m.reply_to = i.message_id OR m.thread_root = i.message_id
          OR (m.thread_root = i.thread_root AND i.thread_seq <= m.thread_read_seq))"
    };
}

/// Whether an answer to item `i` waits in the outbox, `$and` holding for it too. `CROSS JOIN` has SQLite start from
/// the few in there, not from every message held.
macro_rules! answer_waits {
    ($and:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM outbox o CROSS JOIN messages m ON m.local_id = o.local_id
              WHERE ",
            answers!(),
            $and,
            ")"
        )
    };
}

/// Whether item `i`, with your waiting change `c` to it if any, needs you.
macro_rules! needs_you {
    () => {
        concat!(
            "CASE WHEN c.turn IS NOT NULL AND NOT ",
            answer_waits!(" AND m.local_id > c.after_message"),
            "     THEN NOT c.done
                  WHEN NOT i.open THEN 0
                  ELSE NOT ",
            answer_waits!(""),
            " END"
        )
    };
}

/// Every item there is, with your waiting change to it if any.
macro_rules! items_and_changes {
    () => {
        "inbox_items i LEFT JOIN inbox_changes c ON c.message_id = i.message_id"
    };
}

/// Where every item stands: [`Cache::inbox_states`].
const STATES: &str = concat!(
    "SELECT i.message_id, i.stamp, ",
    needs_you!(),
    " FROM ",
    items_and_changes!()
);

/// Whether the message `?1` is an item you finished.
const FINISHED: &str = concat!(
    "SELECT EXISTS (SELECT 1 FROM ",
    items_and_changes!(),
    " WHERE i.message_id = ?1 AND NOT ",
    needs_you!(),
    ")"
);

/// Whether you finished `message` in Activity: it doesn't call for you any more, though
/// it may be unread.
pub(super) fn finished(conn: &Connection, message: &[u8]) -> Result<bool> {
    Ok((conn.prepare_cached(FINISHED)?).query_row([message], |r| r.get(0))?)
}

/// The changes to send next, oldest first: [`Cache::next_inbox_changes`].
const NEXT_CHANGES: &str = concat!(
    "SELECT c.turn, c.message_id, c.done FROM inbox_changes c
     LEFT JOIN inbox_items i ON i.message_id = c.message_id
     WHERE c.done OR NOT ",
    answer_waits!(""),
    " ORDER BY c.turn LIMIT ?1"
);

/// Where an item stands here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemState {
    /// It needs you; finished ones are kept a while, to put back.
    pub(crate) open: bool,
    /// Changes with everything the server or a message said of it.
    pub(crate) stamp: i64,
}

/// What a list from the server did here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Replaced {
    pub(crate) changed: bool,
    /// Something was written here while the list was on its way: read it again.
    pub(crate) stale: bool,
}

/// Changes of yours to send together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InboxChanges {
    pub(crate) done: bool,
    pub(crate) messages: Vec<MessageId>,
    /// Which changes they are: one made after these replaces them.
    turns: Vec<i64>,
}

/// What's unread in a one-to-one conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UnreadNews {
    pub(crate) unread: u32,
    /// Not everything of it was sent silently (#165).
    pub(crate) loud: bool,
    /// The newest of it, as far as it's held here.
    pub(crate) latest: Option<MessageView>,
}

/// Someone's replies you haven't read in a thread you follow, less those that are items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThreadNews {
    pub(crate) channel: ChannelId,
    pub(crate) root: MessageId,
    pub(crate) author: UserId,
    /// They're in the channel too ("Also send to # channel").
    pub(crate) in_channel: bool,
    pub(crate) replies: u32,
    /// Of `replies`, those not sent silently.
    pub(crate) loud: u32,
    pub(crate) last_at_ms: i64,
}

/// A channel's name and workspace; a conversation has neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelPlace {
    pub(crate) name: String,
    pub(crate) workspace: Option<(WorkspaceId, String)>,
}

fn encoded(item: &InboxItemDto) -> Result<String> {
    serde_json::to_string(item)
        .map_err(|e| ClientError::Corrupt(format!("encoding an inbox item: {e}")))
}

/// The stamp for what this transaction writes.
fn next_stamp(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT coalesce(max(stamp), 0) + 1 FROM inbox_items",
        [],
        |r| r.get(0),
    )?)
}

impl Cache {
    /// The newest stamp: note it before reading the server's list, for
    /// [`Self::replace_inbox`].
    pub(crate) fn inbox_stamp(&self) -> Result<i64> {
        self.inner.reads.with(|conn| {
            Ok(
                conn.query_row("SELECT coalesce(max(stamp), 0) FROM inbox_items", [], |r| {
                    r.get(0)
                })?,
            )
        })
    }

    /// Where every item held here stands.
    pub(crate) fn inbox_states(&self) -> Result<HashMap<MessageId, ItemState>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(STATES)?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    MessageId::from_uuid(uuid_at(r, 0)?),
                    ItemState {
                        stamp: r.get(1)?,
                        open: r.get(2)?,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The item of `message`. One this build can't read (a newer app wrote it) reads as
    /// none: the server's next list replaces it.
    pub(crate) fn inbox_item(&self, message: MessageId) -> Result<Option<InboxItemDto>> {
        self.inner.reads.with(|conn| {
            let json: Option<String> = conn
                .prepare_cached("SELECT item FROM inbox_items WHERE message_id = ?1")?
                .query_row([blob(message.as_uuid())], |r| r.get(0))
                .optional()?;
            Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
        })
    }

    /// The server's whole list is `listed`, and `done` what it says was finished lately,
    /// read when the newest stamp was `began`. An item no longer listed is finished if
    /// `done` names it or a change of yours waits on it; otherwise it's gone.
    pub(crate) async fn replace_inbox(
        &self,
        listed: Vec<InboxItemDto>,
        done: HashSet<MessageId>,
        began: i64,
    ) -> Result<Replaced> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let mut out = Replaced::default();
                let stamp = next_stamp(&tx)?;
                for item in &listed {
                    list_item(&tx, item, began, stamp, &mut out)?;
                }
                let listed: HashSet<MessageId> = listed.iter().map(|i| i.message.id).collect();
                unlist_others(&tx, &listed, &done, began, stamp, &mut out)?;
                tx.commit()?;
                Ok(out)
            })
            .await
    }

    /// You finished `messages` (`done`), or put them back: kept until the server took
    /// it. Your latest word on a message replaces the one before.
    pub(crate) async fn change_inbox(&self, messages: Vec<MessageId>, done: bool) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                for message in messages {
                    tx.execute(
                        "INSERT OR REPLACE INTO inbox_changes (message_id, done, after_message)
                         VALUES (?1, ?2, (SELECT coalesce(max(local_id), 0) FROM messages))",
                        params![blob(message.as_uuid()), done],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// The oldest changes waiting, as many as go in one request. One put back waits
    /// for an answer to it that's still in the outbox: if you answered first, that
    /// arriving later would finish it again; if after, it finishes the item for good.
    pub(crate) fn next_inbox_changes(&self) -> Result<Option<InboxChanges>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(NEXT_CHANGES)?;
            let rows = stmt.query_map([i64::try_from(MAX_INBOX_DONE).unwrap_or(1)], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    MessageId::from_uuid(uuid_at(r, 1)?),
                    r.get::<_, bool>(2)?,
                ))
            })?;
            let mut next: Option<InboxChanges> = None;
            for row in rows {
                let (turn, message, done) = row?;
                let changes = next.get_or_insert_with(|| InboxChanges {
                    done,
                    messages: Vec::new(),
                    turns: Vec::new(),
                });
                // A message waits only once, so sending one kind first changes nothing.
                if changes.done == done {
                    changes.messages.push(message);
                    changes.turns.push(turn);
                }
            }
            Ok(next)
        })
    }

    /// How many changes the server hasn't taken yet.
    pub(crate) fn inbox_changes_waiting(&self) -> Result<u32> {
        self.inner.reads.with(|conn| {
            Ok(conn.query_row("SELECT count(*) FROM inbox_changes", [], |r| r.get(0))?)
        })
    }

    /// The server took `changes` (`taken`), or refused them for good: they wait no more,
    /// unless you changed your mind about one meanwhile.
    pub(crate) async fn settle_inbox_changes(
        &self,
        changes: InboxChanges,
        taken: bool,
    ) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let stamp = next_stamp(&tx)?;
                for (message, turn) in changes.messages.iter().zip(&changes.turns) {
                    if taken {
                        tx.execute(
                            "UPDATE inbox_items SET open = ?2, stamp = ?3 WHERE message_id = ?1",
                            params![blob(message.as_uuid()), !changes.done, stamp],
                        )?;
                    }
                    tx.execute("DELETE FROM inbox_changes WHERE turn = ?1", [turn])?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// The server has no Activity: hold nothing of it.
    pub(crate) async fn forget_inbox(&self) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute_batch(
                    "BEGIN; DELETE FROM inbox_changes; DELETE FROM inbox_items; COMMIT;",
                )?;
                Ok(())
            })
            .await
    }

    /// The last reply held here of the thread under `root`: 0 for none.
    pub(crate) fn thread_held_to(&self, root: MessageId) -> Result<Seq> {
        self.inner
            .reads
            .with(|conn| super::seq(newest_reply(conn, &blob(root.as_uuid()))?))
    }

    /// What `me` hasn't read in `channel`.
    pub(crate) fn unread_news(&self, channel: ChannelId, me: UserId) -> Result<UnreadNews> {
        let unread = self.unread(channel, me)?;
        if unread == 0 {
            return Ok(UnreadNews::default());
        }
        let read = self.read_up_to(channel, me)?;
        let latest = self.others_messages_after(channel, me, read, 1)?.pop();
        let loud = self.inner.reads.with(|conn| {
            let (held, loud): (u32, u32) = conn
                .prepare_cached(
                    "SELECT count(*), count(*) FILTER (WHERE NOT silent) FROM
                     (SELECT silent FROM messages WHERE channel_id = ?1 AND seq > ?2
                      AND NOT deleted AND author_id <> ?3 ORDER BY seq DESC LIMIT ?4)",
                )?
                .query_row(
                    params![
                        blob(channel.as_uuid()),
                        read.get(),
                        blob(me.as_uuid()),
                        read_state::UNREAD_COUNT_CAP
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
            // Of what was never held here nobody knows: count it.
            Ok(loud > 0 || unread > held)
        })?;
        Ok(UnreadNews {
            unread,
            loud,
            latest,
        })
    }

    /// Others' unread replies in the threads `me` follows, by thread and author, less
    /// those with an item of their own.
    pub(crate) fn thread_news(&self, me: UserId) -> Result<Vec<ThreadNews>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT f.channel_id, f.root_id, m.author_id, m.seq IS NOT NULL, count(*),
                        count(*) FILTER (WHERE NOT m.silent), max(m.created_at_ms)
                 FROM thread_follows f
                 JOIN messages m ON m.thread_root = f.root_id AND m.thread_seq > f.read_seq
                 WHERE f.following AND m.author_id <> ?1 AND NOT m.deleted AND m.state = 'sent'
                   AND NOT EXISTS (SELECT 1 FROM inbox_items i WHERE i.message_id = m.id)
                 GROUP BY f.root_id, f.channel_id, m.author_id, m.seq IS NOT NULL",
            )?;
            let rows = stmt.query_map([blob(me.as_uuid())], |r| {
                Ok(ThreadNews {
                    channel: ChannelId::from_uuid(uuid_at(r, 0)?),
                    root: MessageId::from_uuid(uuid_at(r, 1)?),
                    author: UserId::from_uuid(uuid_at(r, 2)?),
                    in_channel: r.get(3)?,
                    replies: r.get(4)?,
                    loud: r.get(5)?,
                    last_at_ms: r.get(6)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn workspace_names(&self) -> Result<HashMap<WorkspaceId, String>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached("SELECT id, name FROM workspaces")?;
            let rows = stmt.query_map([], |r| {
                Ok((WorkspaceId::from_uuid(uuid_at(r, 0)?), r.get(1)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Every channel's name and workspace.
    pub(crate) fn channel_places(&self) -> Result<HashMap<ChannelId, ChannelPlace>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT c.id, c.name, w.id, w.name FROM channels c
                 LEFT JOIN workspaces w ON w.id = c.workspace_id",
            )?;
            let rows = stmt.query_map([], |r| {
                let workspace = opt_uuid_at(r, 2)?
                    .map(|id| Ok::<_, rusqlite::Error>((id, r.get::<_, String>(3)?)))
                    .transpose()?;
                Ok((
                    ChannelId::from_uuid(uuid_at(r, 0)?),
                    ChannelPlace {
                        name: r.get(1)?,
                        workspace: workspace.map(|(id, name)| (WorkspaceId::from_uuid(id), name)),
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

/// The server lists `item`: hold it as open, unless it was written here since.
fn list_item(
    tx: &Transaction<'_>,
    item: &InboxItemDto,
    began: i64,
    stamp: i64,
    out: &mut Replaced,
) -> Result<()> {
    let id = blob(item.message.id.as_uuid());
    let json = encoded(item)?;
    let held: Option<(bool, i64, bool)> = tx
        .prepare_cached("SELECT open, stamp, item = ?2 FROM inbox_items WHERE message_id = ?1")?
        .query_row(params![id, json], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    match held {
        Some((_, written, _)) if written > began => out.stale = true,
        Some((true, _, true)) => {}
        _ => {
            tx.prepare_cached(
                "INSERT INTO inbox_items (message_id, thread_root, thread_seq, open, stamp, item)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5)
                 ON CONFLICT (message_id) DO UPDATE SET open = 1, stamp = excluded.stamp,
                     item = excluded.item",
            )?
            .execute(params![
                id,
                item.message.thread_root.map(|r| blob(r.as_uuid())),
                item.message.thread_seq.map(Seq::get),
                stamp,
                json
            ])?;
            out.changed = true;
        }
    }
    Ok(())
}

/// What the server didn't list: finished, or gone (see [`Cache::replace_inbox`]).
fn unlist_others(
    tx: &Transaction<'_>,
    listed: &HashSet<MessageId>,
    done: &HashSet<MessageId>,
    began: i64,
    stamp: i64,
    out: &mut Replaced,
) -> Result<()> {
    let held: Vec<(MessageId, bool, i64, bool)> = tx
        .prepare_cached(
            "SELECT i.message_id, i.open, i.stamp, c.turn IS NOT NULL FROM inbox_items i
             LEFT JOIN inbox_changes c ON c.message_id = i.message_id",
        )?
        .query_map([], |r| {
            Ok((
                MessageId::from_uuid(uuid_at(r, 0)?),
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (message, open, written, waits) in held {
        if listed.contains(&message) {
            continue;
        }
        if written > began {
            out.stale = true;
        } else if !(done.contains(&message) || waits) {
            tx.prepare_cached("DELETE FROM inbox_items WHERE message_id = ?1")?
                .execute([blob(message.as_uuid())])?;
            out.changed = true;
        } else if open {
            tx.prepare_cached("UPDATE inbox_items SET open = 0, stamp = ?2 WHERE message_id = ?1")?
                .execute(params![blob(message.as_uuid()), stamp])?;
            out.changed = true;
        }
    }
    Ok(())
}

fn newest_reply(conn: &Connection, root: &[u8]) -> Result<i64> {
    Ok(conn
        .prepare_cached("SELECT coalesce(max(thread_seq), 0) FROM messages WHERE thread_root = ?1")?
        .query_row([root], |r| r.get(0))?)
}

/// The new message `local_id` was queued. A reply in a thread notes how far that thread
/// was held, so read, by then.
pub(super) fn queued(tx: &Transaction<'_>, local_id: i64, root: Option<&[u8]>) -> Result<()> {
    if let Some(root) = root {
        tx.execute(
            "UPDATE messages SET thread_read_seq = ?2 WHERE local_id = ?1",
            params![local_id, newest_reply(tx, root)?],
        )?;
    }
    Ok(())
}

/// The failed message `local_id` was queued again: that's your last word on what it
/// answers, though you may have put it back since writing it.
pub(super) fn queued_again(tx: &Transaction<'_>, local_id: i64) -> Result<()> {
    tx.prepare_cached(concat!(
        "UPDATE inbox_changes SET after_message = ?1 - 1
         WHERE after_message >= ?1 AND message_id IN
         (SELECT i.message_id FROM inbox_items i JOIN messages m ON m.local_id = ?1 WHERE ",
        answers!(),
        ")"
    ))?
    .execute([local_id])?;
    Ok(())
}

/// The queued message `local_id` arrived: the server finished what it answers with it,
/// also what you had put back before.
pub(super) fn answered(tx: &Transaction<'_>, local_id: i64) -> Result<()> {
    let stamp = next_stamp(tx)?;
    tx.prepare_cached(concat!(
        "UPDATE inbox_items AS i SET open = 0, stamp = ?2 FROM messages m
         WHERE m.local_id = ?1 AND i.open AND ",
        answers!()
    ))?
    .execute(params![local_id, stamp])?;
    tx.prepare_cached(concat!(
        "DELETE FROM inbox_changes WHERE NOT done AND after_message < ?1 AND message_id IN
         (SELECT i.message_id FROM inbox_items i JOIN messages m ON m.local_id = ?1 WHERE ",
        answers!(),
        ")"
    ))?
    .execute([local_id])?;
    Ok(())
}

/// `m` was edited or deleted: an item of it says so too. The server announces only
/// edits that change whom it names.
pub(super) fn message_changed(tx: &Transaction<'_>, m: &MessageDto) -> Result<()> {
    if m.rev == 0 {
        return Ok(());
    }
    let id = blob(m.id.as_uuid());
    let json: Option<String> = tx
        .prepare_cached("SELECT item FROM inbox_items WHERE message_id = ?1")?
        .query_row([&id], |r| r.get(0))
        .optional()?;
    let Some(mut item) = json.and_then(|j| serde_json::from_str::<InboxItemDto>(&j).ok()) else {
        return Ok(());
    };
    if item.message.rev >= m.rev {
        return Ok(());
    }
    item.message = MessageDto {
        // A frame for everyone leaves these out.
        reactions: m.reactions.clone().or(item.message.reactions),
        thread: m.thread.clone().or(item.message.thread),
        ..m.clone()
    };
    let stamp = next_stamp(tx)?;
    tx.execute(
        "UPDATE inbox_items SET item = ?2, open = open AND NOT ?3, stamp = ?4
         WHERE message_id = ?1",
        params![id, encoded(&item)?, m.deleted, stamp],
    )?;
    if m.deleted {
        tx.execute("DELETE FROM inbox_changes WHERE message_id = ?1", [&id])?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use yapp_domain::ClientMessageId;
    use yapp_protocol::http::{DirectDto, UserDto};

    use super::*;
    use crate::cache::Draft;
    use crate::inbox::testing::{item, message, reply, seq, user};

    struct Fx {
        cache: Cache,
        channel: ChannelId,
        bob: UserDto,
        me: UserDto,
        dir: tempfile::TempDir,
    }

    async fn fixture() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let (channel, bob, me) = (ChannelId::new(), user("bob"), user("me"));
        let direct: DirectDto = serde_json::from_value(serde_json::json!({
            "id": channel, "members": [me, bob], "latest_seq": 0,
        }))
        .unwrap();
        cache
            .upsert_directory(Vec::new(), vec![direct])
            .await
            .unwrap();
        Fx {
            cache,
            channel,
            bob,
            me,
            dir,
        }
    }

    impl Fx {
        async fn list(&self, items: &[InboxItemDto], done: &[MessageId]) -> Replaced {
            let began = self.cache.inbox_stamp().unwrap();
            self.list_from(items, done, began).await
        }

        async fn list_from(
            &self,
            items: &[InboxItemDto],
            done: &[MessageId],
            began: i64,
        ) -> Replaced {
            let done = done.iter().copied().collect();
            (self.cache.replace_inbox(items.to_vec(), done, began))
                .await
                .unwrap()
        }

        fn mention(&self, n: i64) -> InboxItemDto {
            item(message(self.channel, &self.bob, n))
        }

        fn open(&self) -> HashSet<MessageId> {
            let states = self.cache.inbox_states().unwrap();
            (states.into_iter())
                .filter_map(|(id, s)| s.open.then_some(id))
                .collect()
        }

        /// Queue an answer: its key.
        async fn answer(
            &self,
            reply_to: Option<MessageId>,
            thread_root: Option<MessageId>,
        ) -> ClientMessageId {
            let key = ClientMessageId::new();
            let draft = Draft {
                body: "on it".into(),
                attachments: Vec::new(),
                reply_to,
                thread_root,
                also_in_channel: false,
                silent: false,
                held_until_ms: Some(i64::MAX),
                post_title: None,
            };
            (self
                .cache
                .enqueue_text(self.channel, key, draft, self.me.clone(), 1))
            .await
            .unwrap();
            key
        }

        /// The answer `key`, quoting `reply_to`, arrives.
        async fn arrives(&self, key: ClientMessageId, n: i64) {
            let mut sent = message(self.channel, &self.me, n);
            sent.client_message_id = key;
            self.cache.apply_messages(vec![sent]).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_list_replaces_the_one_before_and_writes_only_what_changed() {
        let f = fixture().await;
        let (a, b, c) = (f.mention(1), f.mention(2), f.mention(3));
        assert!(f.list(&[a.clone(), b.clone()], &[]).await.changed);
        let before = f.cache.inbox_states().unwrap();
        let same = f.list(&[a.clone(), b.clone()], &[]).await;
        assert_eq!(same, Replaced::default());
        // Finished lately: kept, to put back. Gone: gone.
        f.list(&[b.clone(), c.clone()], &[a.message.id]).await;
        let after = f.cache.inbox_states().unwrap();
        assert_eq!(
            after[&b.message.id], before[&b.message.id],
            "not written again"
        );
        assert_eq!(f.open(), HashSet::from([b.message.id, c.message.id]));
        assert_eq!(f.cache.inbox_item(a.message.id).unwrap(), Some(a));
        f.list(&[], &[]).await;
        assert!(f.cache.inbox_states().unwrap().is_empty());
    }

    #[tokio::test]
    async fn where_items_stand_is_told_without_going_through_all_messages() {
        let f = fixture().await;
        for sql in [STATES, NEXT_CHANGES] {
            let plan: Vec<String> = (f.cache.inner.reads)
                .with(|conn| {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let bound = rusqlite::params_from_iter(vec![1; stmt.parameter_count()]);
                    let steps = stmt.query_map(bound, |r| r.get(3))?;
                    Ok(steps.collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            assert!(!plan.iter().any(|step| step == "SCAN m"), "{plan:#?}");
        }
    }

    #[tokio::test]
    async fn your_last_word_holds_until_the_server_took_it() {
        let f = fixture().await;
        let (a, b) = (f.mention(1), f.mention(2));
        let (list, ids) = ([a.clone(), b.clone()], [a.message.id, b.message.id]);
        f.list(&list, &[]).await;
        f.cache.change_inbox(ids.to_vec(), true).await.unwrap();
        assert!(f.open().is_empty());
        // The server's list, from before it heard, doesn't undo it.
        f.list(&list, &[]).await;
        assert!(f.open().is_empty());

        // Changed your mind on one while the first change is on its way.
        let sent = f.cache.next_inbox_changes().unwrap().unwrap();
        assert_eq!((sent.done, &sent.messages[..]), (true, &ids[..]));
        f.cache.change_inbox(vec![ids[1]], false).await.unwrap();
        f.cache.settle_inbox_changes(sent, true).await.unwrap();
        assert_eq!(f.open(), HashSet::from([ids[1]]));
        assert_eq!(f.cache.inbox_changes_waiting().unwrap(), 1);
        let sent = f.cache.next_inbox_changes().unwrap().unwrap();
        assert_eq!((sent.done, &sent.messages[..]), (false, &ids[1..]));

        // After a restart it's still waiting.
        f.cache.close().await;
        let cache = Cache::open(&f.dir.path().join("c.sqlite3")).unwrap();
        assert_eq!(cache.next_inbox_changes().unwrap(), Some(sent.clone()));
        let f = Fx { cache, ..f };
        assert_eq!(f.open(), HashSet::from([ids[1]]));
        // Refused: as the server has it, which finished it with the first change.
        f.cache.settle_inbox_changes(sent, false).await.unwrap();
        assert!(f.open().is_empty());
        assert_eq!(f.cache.next_inbox_changes().unwrap(), None);
    }

    #[tokio::test]
    async fn a_list_on_its_way_meanwhile_undoes_nothing_and_is_read_again() {
        let f = fixture().await;
        let a = f.mention(1);
        f.list(std::slice::from_ref(&a), &[]).await;
        let began = f.cache.inbox_stamp().unwrap();
        // Meanwhile it's finished, and the server says so.
        (f.cache.change_inbox(vec![a.message.id], true))
            .await
            .unwrap();
        let sent = f.cache.next_inbox_changes().unwrap().unwrap();
        f.cache.settle_inbox_changes(sent, true).await.unwrap();
        let old = f.list_from(std::slice::from_ref(&a), &[], began).await;
        assert!(old.stale);
        assert!(f.open().is_empty());
        assert!(!f.list(&[], &[a.message.id]).await.stale);
    }

    #[tokio::test]
    async fn a_queued_answer_finishes_what_it_answers_as_far_as_you_had_read() {
        let f = fixture().await;
        let root = f.mention(1);
        let root_id = root.message.id;
        let under = |n| item(reply(f.channel, &f.bob, root_id, n));
        let (read, late, other) = (under(1), under(2), f.mention(2));
        let held = [root.message.clone(), read.message.clone()];
        f.cache.apply_messages(held.to_vec()).await.unwrap();
        let list = [root, read, late.clone(), other.clone()];
        f.list(&list, &[]).await;

        f.answer(None, Some(root_id)).await;
        let rest = HashSet::from([late.message.id, other.message.id]);
        assert_eq!(f.open(), rest, "the root and what was held under it");
        let queued = f.cache.next_outbox(i64::MAX).unwrap().remove(0);
        assert_eq!(queued.thread_read_seq, Some(seq(1)));
        // The list says otherwise until it's sent.
        f.list(&list, &[]).await;
        assert_eq!(f.open(), rest);
        // Refused: it's open again, and sent again it says the same as at first.
        f.cache
            .apply_messages(vec![late.message.clone()])
            .await
            .unwrap();
        (f.cache.mark_failed(queued.local_id, "no".into()))
            .await
            .unwrap();
        assert_eq!(f.open().len(), 4);
        f.cache.requeue(queued.local_id, 1).await.unwrap();
        let again = f.cache.next_outbox(i64::MAX).unwrap().remove(0);
        assert_eq!(again.thread_read_seq, Some(seq(1)));
        assert_eq!(f.open(), rest);

        // Taken back: the same as never written.
        f.cache
            .mark_failed(queued.local_id, "no".into())
            .await
            .unwrap();
        let key = f.answer(Some(other.message.id), None).await;
        assert!(!f.open().contains(&other.message.id));
        assert!(f.cache.take_back(key).await.unwrap().is_some());
        assert_eq!(f.open().len(), 4);
    }

    #[tokio::test]
    async fn an_answer_that_arrived_leaves_no_gap_in_which_it_is_open_again() {
        let f = fixture().await;
        let a = f.mention(1);
        f.list(std::slice::from_ref(&a), &[]).await;
        let began = f.cache.inbox_stamp().unwrap();
        let key = ClientMessageId::new();
        let draft = Draft {
            body: "on it".into(),
            attachments: Vec::new(),
            reply_to: Some(a.message.id),
            thread_root: None,
            also_in_channel: false,
            silent: false,
            held_until_ms: None,
            post_title: None,
        };
        (f.cache.enqueue_text(f.channel, key, draft, f.me.clone(), 1))
            .await
            .unwrap();
        let mut sent = message(f.channel, &f.me, 2);
        sent.client_message_id = key;
        sent.reply_to = Some(yapp_protocol::http::ReplyRef {
            id: a.message.id,
            seq: a.message.seq,
            thread_seq: None,
        });
        f.cache.apply_messages(vec![sent]).await.unwrap();
        assert!(f.open().is_empty());
        assert!(f.list_from(&[a], &[], began).await.stale, "an older list");
        assert!(f.open().is_empty());
    }

    #[tokio::test]
    async fn putting_back_after_an_answer_waits_for_it_and_answering_after_that_wins() {
        let f = fixture().await;
        let a = f.mention(1);
        let id = a.message.id;
        f.list(std::slice::from_ref(&a), &[]).await;
        let key = f.answer(Some(id), None).await;
        f.cache.change_inbox(vec![id], false).await.unwrap();
        assert_eq!(f.open(), HashSet::from([id]));
        assert_eq!(
            f.cache.next_inbox_changes().unwrap(),
            None,
            "the answer goes first"
        );
        f.arrives(key, 2).await;
        let sent = f.cache.next_inbox_changes().unwrap().unwrap();
        assert_eq!((sent.done, &sent.messages[..]), (false, &[id][..]));
        assert_eq!(f.open(), HashSet::from([id]));

        let key = f.answer(Some(id), None).await;
        assert!(f.open().is_empty());
        assert_eq!(f.cache.next_inbox_changes().unwrap(), None);
        f.arrives(key, 3).await;
        assert!(f.open().is_empty());
        assert_eq!(f.cache.inbox_changes_waiting().unwrap(), 0, "for good");
    }

    #[tokio::test]
    async fn an_answer_that_never_went_leaves_what_you_put_back_before_it() {
        let f = fixture().await;
        let a = f.mention(1);
        let (id, open) = (a.message.id, HashSet::from([a.message.id]));
        f.list(&[a], &[]).await;
        f.list(&[], &[id]).await;
        (f.cache.change_inbox(vec![id], false)).await.unwrap();
        assert_eq!(f.open(), open);

        // Taken back.
        let key = f.answer(Some(id), None).await;
        assert!(f.open().is_empty());
        assert!(f.cache.take_back(key).await.unwrap().is_some());
        assert_eq!(f.open(), open);
        let back = f.cache.next_inbox_changes().unwrap();
        assert_eq!(back.map(|c| (c.done, c.messages)), Some((false, vec![id])));

        // Refused; then sent again, that's the last word.
        f.answer(Some(id), None).await;
        let queued = f.cache.next_outbox(i64::MAX).unwrap().remove(0).local_id;
        f.cache.mark_failed(queued, "no".into()).await.unwrap();
        assert_eq!(f.open(), open);
        assert!(f.cache.next_inbox_changes().unwrap().is_some());
        f.cache.change_inbox(vec![id], false).await.unwrap();
        f.cache.requeue(queued, 1).await.unwrap();
        assert!(f.open().is_empty());
        assert_eq!(f.cache.next_inbox_changes().unwrap(), None);
    }

    #[tokio::test]
    async fn an_item_follows_its_message() {
        let f = fixture().await;
        let (a, b) = (f.mention(1), f.mention(2));
        f.list(&[a.clone(), b.clone()], &[]).await;
        let mut edited = a.message.clone();
        (edited.rev, edited.body) = (1, "@me never mind".into());
        let mut deleted = b.message.clone();
        (deleted.rev, deleted.body, deleted.deleted) = (2, String::new(), true);
        (f.cache.change_inbox(vec![b.message.id], false))
            .await
            .unwrap();
        f.cache.apply_messages(vec![edited, deleted]).await.unwrap();
        assert_eq!(f.open(), HashSet::from([a.message.id]));
        let shown = f.cache.inbox_item(a.message.id).unwrap().unwrap();
        assert_eq!(shown.message.body, "@me never mind");
        // An older copy changes nothing.
        f.cache
            .apply_messages(vec![a.message.clone()])
            .await
            .unwrap();
        assert_eq!(f.cache.inbox_item(a.message.id).unwrap(), Some(shown));
    }

    #[tokio::test]
    async fn a_threads_news_leaves_out_what_has_a_row_of_its_own() {
        let f = fixture().await;
        let root = message(f.channel, &f.me, 1);
        let replies: Vec<_> = (1..=4)
            .map(|n| reply(f.channel, &f.bob, root.id, n))
            .collect();
        let named = item(replies[2].clone());
        f.cache
            .apply_messages([vec![root.clone()], replies].concat())
            .await
            .unwrap();
        let state = yapp_protocol::http::ThreadStateDto {
            channel_id: f.channel,
            root_id: root.id,
            following: true,
            read_seq: seq(1),
        };
        f.cache.apply_thread_state(state).await.unwrap();
        let replies = || f.cache.thread_news(f.me.id).unwrap()[0].replies;
        assert_eq!(replies(), 3);
        f.list(std::slice::from_ref(&named), &[]).await;
        assert_eq!(replies(), 2);
        f.list(&[], &[named.message.id]).await;
        assert_eq!(replies(), 2, "finished, so not told of again");
    }
}
