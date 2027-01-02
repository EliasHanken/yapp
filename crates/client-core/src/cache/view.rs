//! An ordered index over one timeline's cached rows (a channel, or a thread under one
//! of its messages), for virtualized lists.
//!
//! Holds only row keys in memory (16 bytes per row). Rows are fetched by key range on
//! demand from a read connection, so rendering a window over 100k messages touches
//! only the visible rows.

use std::ops::Range;
use std::sync::Arc;

use rusqlite::{Connection, params};
use yapp_domain::{ChannelId, MessageId, ProfileImageId, ReactionEmoji, Seq, UserId};
use yapp_protocol::http::{AttachmentDto, ReactionDto, UserDto};

use super::Inner;
use super::codec::{blob, opt_uuid_at, uuid_at};
use crate::at_once::Over;
use crate::error::{ClientError, Result};

/// `SELECT ... FROM messages m ...` for [`map_row`], ending with a space.
macro_rules! select_rows {
    () => {
        "SELECT m.local_id, m.id, m.seq, m.author_id, coalesce(u.username, ''), \
         coalesce(u.display_name, ''), m.body, m.created_at_ms, m.state, m.fail_reason, \
         m.edited_at_ms, m.attachments, u.avatar_id, m.reactions, \
         m.reply_to, coalesce(q.seq, m.reply_to_seq), q.local_id, q.author_id, \
         coalesce(qu.username, ''), coalesce(qu.display_name, ''), qu.avatar_id, q.body, q.deleted, \
         q.attachments, m.channel_id, m.gif, q.gif IS NOT NULL, m.call, \
         m.thread_root, m.thread_seq, t.reply_count, t.last_reply_at_ms, t.repliers, \
         m.components, m.poll, m.silent, coalesce(u.bot, 0), coalesce(qu.bot, 0), m.deleted, \
         m.forwarded, m.link_cards, m.event, q.event, m.play, \
         (SELECT held_until_ms FROM outbox WHERE local_id = m.local_id) \
         FROM messages m \
         LEFT JOIN users u ON u.id = m.author_id \
         LEFT JOIN messages q ON q.id = m.reply_to \
         LEFT JOIN users qu ON qu.id = q.author_id \
         LEFT JOIN threads t ON t.root_id = m.id "
    };
}

/// Delivery state of a cached message as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryState {
    Pending,
    Sent,
    Failed {
        reason: String,
    },
    /// The workspace's word filter held it for a moderator (beta slice 5b): no one sees
    /// it until it's released, when it becomes `Sent`.
    Held,
}

/// A failed send's reason that means held for a moderator, not failed (see
/// [`super::Cache::mark_held`]).
pub(crate) const HELD_REASON: &str = "Held for a moderator to review";

/// A message row ready to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageView {
    pub local_id: i64,
    pub id: Option<MessageId>,
    pub seq: Option<Seq>,
    pub author: UserDto,
    pub body: String,
    pub created_at_ms: i64,
    pub state: DeliveryState,
    /// It waits for Undo Send and can be taken back (Unix ms): until then nothing keeps it from
    /// going.
    pub held_until_ms: Option<i64>,
    /// The text was changed after sending.
    pub edited: bool,
    pub attachments: Vec<AttachmentDto>,
    /// Reactions, first added first; `me` marks yours, also one the server hasn't
    /// answered yet.
    pub reactions: Vec<ReactionDto>,
    /// Which of yours, added or taken back, the server hasn't taken, and since when (Unix ms).
    pub reactions_wait: Vec<(ReactionEmoji, i64)>,
    /// The message this one answers.
    pub reply_to: Option<Quote>,
    /// A GIF sent as the message.
    pub gif: Option<yapp_protocol::http::GifDto>,
    /// The record of a call in this conversation (made by the server, authored by
    /// whoever started the call): show it as "Call, 12 min" or "Missed call", not as
    /// `body`, which is a summary for older apps.
    pub call: Option<yapp_protocol::http::CallRecordDto>,
    /// The thread it's a reply in (ADR-0015), and its place there once sent.
    pub thread_root: Option<MessageId>,
    pub thread_seq: Option<Seq>,
    /// The thread under it, if it has replies.
    pub thread: Option<ThreadSummary>,
    /// A bot's buttons and select: clicking one is an interaction.
    pub components: Vec<yapp_protocol::interactions::ComponentDto>,
    /// A poll (#161), as held: its question is `body`. Show it through
    /// `ClientHandle::poll_shown`, which adds a vote of yours on its way.
    pub poll: Option<yapp_protocol::polls::PollDto>,
    /// An event (`events.v1`), as held. Show it through `ClientHandle::event_shown`,
    /// which knows more of what's coming.
    pub event: Option<yapp_protocol::channel_events::EventDto>,
    /// The game it asks people to (`games.card.v1`), as held. Show it through
    /// `ClientHandle::play_card_now`, which knows who sits there.
    pub play: Option<yapp_protocol::play_cards::PlayCardDto>,
    /// The cards of its links, in their order, where the server has them and the
    /// workspace lets them show (`ClientHandle::link_cards_show_in`).
    pub link_cards: Vec<yapp_protocol::link_cards::LinkCardDto>,
    /// Sent without notifying (#165): don't ping or count it as a mention.
    pub silent: bool,
    /// Deleted: shown only as a root with replies (ADR-0015), as "Message deleted".
    pub deleted: bool,
    /// A copy forwarded from elsewhere: shown as "Forwarded", from where if it says.
    pub forwarded: Option<yapp_protocol::forward::ForwardedDto>,
}

impl MessageView {
    /// Whether it mentions `username`. A forwarded copy mentions no one: its `@name`s
    /// were written for the original's readers, and the copy mustn't ping them again
    /// under the forwarder's name.
    pub fn mentions(&self, username: &str) -> bool {
        self.forwarded.is_none() && yapp_domain::mentions(&self.body, username)
    }
}

/// A thread under a message, as its summary line shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadSummary {
    /// Replies not deleted.
    pub reply_count: u32,
    pub last_reply_at_ms: i64,
    /// The last people to reply, newest first.
    pub repliers: Vec<UserDto>,
}

/// Which rows a view lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timeline {
    /// A channel's own messages, without replies that are only in a thread.
    Channel(ChannelId),
    /// The replies in the thread under `root`, a message in `channel`.
    Thread { channel: ChannelId, root: MessageId },
}

impl Timeline {
    pub fn channel(&self) -> ChannelId {
        match *self {
            Timeline::Channel(channel) | Timeline::Thread { channel, .. } => channel,
        }
    }

    /// The message whose thread this is, if it's a thread.
    pub fn thread_root(&self) -> Option<MessageId> {
        match *self {
            Timeline::Channel(_) => None,
            Timeline::Thread { root, .. } => Some(root),
        }
    }

    /// Where the server placed `row` in this timeline; `None` for one still being sent.
    pub fn place_of(&self, row: &MessageView) -> Option<Seq> {
        match self {
            Timeline::Channel(_) => row.seq,
            Timeline::Thread { .. } => row.thread_seq,
        }
    }
}

/// The queries a view runs, for its kind of timeline. `?1` is the channel's id or the
/// thread root's. "Local" rows are those not sent yet (`state <> 'sent'`): a reply only
/// in a thread is sent without a channel seq.
struct Queries {
    /// Sent keys above `?2`, in order.
    sent_after: &'static str,
    /// Local rows, in the order they were written.
    locals: &'static str,
    /// How many sent rows there are.
    sent_count: &'static str,
    /// Rows with keys between `?2` and `?3`.
    rows_between: &'static str,
    /// A row's key, by `local_id` `?2` (NULL for a local row).
    key_of: &'static str,
}

/// A channel shows what isn't deleted, and a deleted root whose thread still has replies
/// (ADR-0015), kept for its summary line. These are the latter, of channel `?1`. They're asked
/// for on their own: with an OR the index `messages_live` no longer fits, and SQLite reads
/// every message of the channel.
macro_rules! deleted_roots {
    () => {
        "FROM threads t CROSS JOIN messages m ON m.id = t.root_id \
         WHERE t.channel_id = ?1 AND t.reply_count > 0 \
         AND m.channel_id = ?1 AND m.seq IS NOT NULL AND m.deleted"
    };
}

const CHANNEL: Queries = Queries {
    sent_after: concat!(
        "SELECT seq FROM messages \
         WHERE channel_id = ?1 AND seq > ?2 AND seq IS NOT NULL AND NOT deleted \
         UNION ALL SELECT m.seq ",
        deleted_roots!(),
        " AND m.seq > ?2 ORDER BY 1"
    ),
    locals: "SELECT local_id FROM messages WHERE channel_id = ?1 \
             AND (thread_root IS NULL OR also_in_channel) AND state <> 'sent' ORDER BY local_id",
    sent_count: concat!(
        "SELECT (SELECT count(*) FROM messages \
         WHERE channel_id = ?1 AND seq IS NOT NULL AND NOT deleted) + (SELECT count(*) ",
        deleted_roots!(),
        ")"
    ),
    rows_between: concat!(
        select_rows!(),
        "WHERE m.channel_id = ?1 AND m.seq BETWEEN ?2 AND ?3 \
         AND (NOT m.deleted OR t.reply_count > 0) ORDER BY m.seq"
    ),
    key_of: "SELECT seq FROM messages WHERE local_id = ?2 AND channel_id = ?1 \
             AND (thread_root IS NULL OR seq IS NOT NULL OR also_in_channel)",
};

const THREAD: Queries = Queries {
    sent_after: "SELECT thread_seq FROM messages WHERE thread_root = ?1 AND thread_seq > ?2 \
                 AND NOT deleted ORDER BY thread_seq",
    locals: "SELECT local_id FROM messages WHERE thread_root = ?1 AND state <> 'sent' ORDER BY local_id",
    sent_count: "SELECT count(*) FROM messages WHERE thread_root = ?1 AND thread_seq IS NOT NULL \
                 AND NOT deleted",
    rows_between: concat!(
        select_rows!(),
        "WHERE m.thread_root = ?1 AND m.thread_seq BETWEEN ?2 AND ?3 AND NOT m.deleted \
         ORDER BY m.thread_seq"
    ),
    key_of: "SELECT thread_seq FROM messages WHERE local_id = ?2 AND thread_root = ?1",
};

impl Timeline {
    fn queries(&self) -> &'static Queries {
        match self {
            Timeline::Channel(_) => &CHANNEL,
            Timeline::Thread { .. } => &THREAD,
        }
    }

    /// The value of `?1` in its [`Queries`].
    fn scope(&self) -> Vec<u8> {
        match self {
            Timeline::Channel(channel) => blob(channel.as_uuid()),
            Timeline::Thread { root, .. } => blob(root.as_uuid()),
        }
    }
}

/// The message a reply answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    pub id: MessageId,
    /// Where it is in the channel, when known: to jump to it if it isn't held.
    pub seq: Option<Seq>,
    /// What it says, if this device holds it.
    pub held: Option<Quoted>,
}

/// A quoted message as this device holds it, edits and deletion included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quoted {
    pub local_id: i64,
    pub author: UserDto,
    /// Empty once deleted.
    pub body: String,
    pub deleted: bool,
    /// The files it carries.
    pub files: Vec<AttachmentDto>,
    /// Whether it's a GIF.
    pub gif: bool,
    /// Its event, as held: what's said of it is hidden with it
    /// (`ClientHandle::event_is_hidden`).
    pub event: Option<yapp_protocol::channel_events::EventDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKey {
    /// A row the server has placed: its seq in a channel, its thread seq in a thread.
    Sent(i64),
    /// A local (pending or failed) row, ordered after all sent rows.
    Local(i64),
}

/// Index over one timeline. `Send + Sync`; borrows a pooled read connection per call.
pub struct TimelineView {
    inner: Arc<Inner>,
    timeline: Timeline,
    keys: Vec<RowKey>,
    sent_count: usize,
    max_seq: i64,
}

pub(super) const SELECT_ROWS: &str = select_rows!();

/// Row `r` of [`SELECT_ROWS`], with what you changed that the server hasn't answered `over`
/// it.
pub(super) fn map_row(r: &rusqlite::Row<'_>, over: &Over) -> rusqlite::Result<MessageView> {
    let id = opt_uuid_at(r, 1)?.map(MessageId::from_uuid);
    let reactions = super::reactions_from(&r.get::<_, String>(13)?);
    let state: String = r.get(8)?;
    let seq: Option<i64> = r.get(2)?;
    Ok(MessageView {
        local_id: r.get(0)?,
        id,
        seq: seq.and_then(|s| Seq::try_from(s).ok()),
        author: UserDto {
            id: UserId::from_uuid(uuid_at(r, 3)?),
            username: r.get(4)?,
            display_name: r.get(5)?,
            avatar: opt_uuid_at(r, 12)?.map(ProfileImageId::from_uuid),
            bot: r.get(36)?,
        },
        body: r.get(6)?,
        created_at_ms: r.get(7)?,
        state: match state.as_str() {
            "pending" => DeliveryState::Pending,
            "failed" => match r.get::<_, Option<String>>(9)?.unwrap_or_default() {
                reason if reason == HELD_REASON => DeliveryState::Held,
                reason => DeliveryState::Failed { reason },
            },
            _ => DeliveryState::Sent,
        },
        held_until_ms: r.get(44)?,
        edited: r.get::<_, Option<i64>>(10)?.is_some(),
        attachments: super::attachments_from(&r.get::<_, String>(11)?),
        reactions: match id {
            Some(id) => over.reactions_on(id, reactions),
            None => reactions,
        },
        reactions_wait: id.map_or_else(Vec::new, |id| over.wait_on(id)),
        reply_to: map_quote(r)?,
        gif: super::gif_from(r.get(25)?),
        call: super::call_from(r.get(27)?),
        thread_root: opt_uuid_at(r, 28)?.map(MessageId::from_uuid),
        thread_seq: r
            .get::<_, Option<i64>>(29)?
            .and_then(|s| Seq::try_from(s).ok()),
        thread: map_thread(r)?,
        components: super::components_from(r.get(33)?),
        poll: super::polls::poll_from(r.get(34)?),
        event: super::channel_events::event_from(r.get(41)?),
        play: super::play_cards::card_from(r.get(43)?),
        silent: r.get(35)?,
        deleted: r.get(38)?,
        forwarded: super::forwarded_from(r.get(39)?),
        link_cards: super::link_cards::cards_from(r.get(40)?),
    })
}

/// Columns 30 to 32 of [`SELECT_ROWS`].
fn map_thread(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<ThreadSummary>> {
    let Some(count) = r.get::<_, Option<i64>>(30)? else {
        return Ok(None);
    };
    Ok(Some(ThreadSummary {
        reply_count: u32::try_from(count).unwrap_or(0),
        last_reply_at_ms: r.get(31)?,
        repliers: serde_json::from_str(&r.get::<_, String>(32)?).unwrap_or_default(),
    }))
}

/// Columns 14 to 23, 26, 37 and 42 of [`SELECT_ROWS`].
fn map_quote(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Quote>> {
    let Some(id) = opt_uuid_at(r, 14)? else {
        return Ok(None);
    };
    let seq: Option<i64> = r.get(15)?;
    let held = match r.get::<_, Option<i64>>(16)? {
        None => None,
        Some(local_id) => Some(Quoted {
            local_id,
            author: UserDto {
                id: UserId::from_uuid(uuid_at(r, 17)?),
                username: r.get(18)?,
                display_name: r.get(19)?,
                avatar: opt_uuid_at(r, 20)?.map(ProfileImageId::from_uuid),
                bot: r.get(37)?,
            },
            body: r.get(21)?,
            deleted: r.get(22)?,
            files: super::attachments_from(&r.get::<_, String>(23)?),
            gif: r.get(26)?,
            event: super::channel_events::event_from(r.get(42)?),
        }),
    };
    Ok(Some(Quote {
        id: MessageId::from_uuid(id),
        seq: seq.and_then(|s| Seq::try_from(s).ok()),
        held,
    }))
}

fn load_sent(
    conn: &Connection,
    q: &Queries,
    scope: &[u8],
    after: i64,
) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(q.sent_after)?;
    stmt.query_map(params![scope, after], |r| r.get(0))?
        .collect()
}

fn load_locals(conn: &Connection, q: &Queries, scope: &[u8]) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(q.locals)?;
    stmt.query_map([scope], |r| r.get(0))?.collect()
}

impl TimelineView {
    pub(crate) fn open(inner: Arc<Inner>, timeline: Timeline) -> Result<TimelineView> {
        let mut view = TimelineView {
            inner,
            timeline,
            keys: Vec::new(),
            sent_count: 0,
            max_seq: 0,
        };
        view.reload()?;
        Ok(view)
    }

    pub fn timeline(&self) -> Timeline {
        self.timeline
    }

    /// The channel it's in (a thread's too).
    pub fn channel(&self) -> ChannelId {
        self.timeline.channel()
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Rows in display order for `range` (clamped to the index).
    pub fn rows(&self, range: Range<usize>) -> Result<Vec<MessageView>> {
        let end = range.end.min(self.keys.len());
        let start = range.start.min(end);
        let keys = &self.keys[start..end];
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let sent: Vec<i64> = keys
            .iter()
            .filter_map(|k| match k {
                RowKey::Sent(s) => Some(*s),
                RowKey::Local(_) => None,
            })
            .collect();
        let locals: Vec<i64> = keys
            .iter()
            .filter_map(|k| match k {
                RowKey::Local(l) => Some(*l),
                RowKey::Sent(_) => None,
            })
            .collect();
        let q = self.timeline.queries();
        let scope = self.timeline.scope();
        let over = self.inner.over.now();
        self.inner.reads().with(|conn| {
            let over = over.and_waiting(super::waiting::over(conn)?);
            let mut out = Vec::with_capacity(keys.len());
            if let (Some(lo), Some(hi)) = (sent.first(), sent.last()) {
                let mut stmt = conn.prepare_cached(q.rows_between)?;
                let rows = stmt.query_map(params![&scope, lo, hi], |r| map_row(r, &over))?;
                for r in rows {
                    out.push(r?);
                }
            }
            for local in &locals {
                let mut stmt =
                    conn.prepare_cached(&format!("{SELECT_ROWS} WHERE m.local_id = ?1"))?;
                let mut rows = stmt.query_map([local], |r| map_row(r, &over))?;
                if let Some(r) = rows.next() {
                    out.push(r?);
                }
            }
            if out.len() != keys.len() {
                // Rows changed under us (e.g. a pending row was reconciled); the caller
                // should refresh. Return what exists rather than misaligned data.
                tracing::debug!(
                    expected = keys.len(),
                    got = out.len(),
                    "timeline view is stale"
                );
            }
            Ok(out)
        })
    }

    /// Index of the row with `local_id` in this view, if it belongs to this timeline and
    /// is in the index (e.g. to jump to a search hit). `None` for unknown rows.
    pub fn position_of(&self, local_id: i64) -> Result<Option<usize>> {
        let q = self.timeline.queries();
        let scope = self.timeline.scope();
        let found: Option<Option<i64>> = self.inner.reads().with(|conn| {
            let mut stmt = conn.prepare_cached(q.key_of)?;
            let mut rows = stmt.query_map(params![&scope, local_id], |r| r.get(0))?;
            Ok(rows.next().transpose()?)
        })?;
        Ok(match found {
            None => None,
            Some(Some(seq)) => self.keys[..self.sent_count]
                .binary_search_by_key(&seq, |k| match k {
                    RowKey::Sent(s) => *s,
                    RowKey::Local(_) => i64::MAX,
                })
                .ok(),
            Some(None) => self.keys[self.sent_count..]
                .iter()
                .position(|k| *k == RowKey::Local(local_id))
                .map(|i| i + self.sent_count),
        })
    }

    /// Index of the first row the server placed after `after` (a channel's rows only);
    /// `None` when nothing here is newer.
    pub fn first_after(&self, after: Seq) -> Option<usize> {
        let sent = &self.keys[..self.sent_count];
        let ix = sent.partition_point(|k| matches!(k, RowKey::Sent(s) if *s <= after.get()));
        (ix < sent.len()).then_some(ix)
    }

    /// Where the server placed the row at `ix`; `None` for one still being sent.
    pub fn seq_at(&self, ix: usize) -> Option<Seq> {
        match self.keys.get(ix)? {
            RowKey::Sent(seq) => Seq::try_from(*seq).ok(),
            RowKey::Local(_) => None,
        }
    }

    /// Pick up rows added or changed since the index was built.
    pub fn refresh(&mut self) -> Result<()> {
        let q = self.timeline.queries();
        let scope = self.timeline.scope();
        let (appended, total, locals) = self.inner.reads().at_one_moment(|conn| {
            let appended = load_sent(conn, q, &scope, self.max_seq)?;
            let total: i64 = conn
                .prepare_cached(q.sent_count)?
                .query_row([&scope], |r| r.get(0))?;
            Ok((appended, total, load_locals(conn, q, &scope)?))
        })?;
        let total = usize::try_from(total).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        if total != self.sent_count + appended.len() {
            // Rows arrived below the newest key (backfill): rebuild.
            return self.reload();
        }
        self.keys.truncate(self.sent_count);
        if let Some(last) = appended.last() {
            self.max_seq = *last;
        }
        self.sent_count += appended.len();
        self.keys.extend(appended.into_iter().map(RowKey::Sent));
        self.keys.extend(locals.into_iter().map(RowKey::Local));
        Ok(())
    }

    fn reload(&mut self) -> Result<()> {
        let q = self.timeline.queries();
        let scope = self.timeline.scope();
        // A message that is sent between the two reads would be in neither.
        let (sent, locals) = self.inner.reads().at_one_moment(|conn| {
            Ok((
                load_sent(conn, q, &scope, 0)?,
                load_locals(conn, q, &scope)?,
            ))
        })?;
        self.sent_count = sent.len();
        self.max_seq = sent.last().copied().unwrap_or(0);
        self.keys = sent
            .into_iter()
            .map(RowKey::Sent)
            .chain(locals.into_iter().map(RowKey::Local))
            .collect();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::cache::Cache;

    /// Reading every message to count or list them made each switch into a long channel slow,
    /// twice (docs/benchmarks/notes/switch-general.md).
    #[test]
    fn a_channel_is_counted_and_listed_without_reading_its_messages() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        for sql in [CHANNEL.sent_count, CHANNEL.sent_after] {
            let plan = cache
                .inner
                .reads
                .with(|conn| {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let mut rows = stmt.raw_query();
                    let mut plan = Vec::new();
                    while let Some(row) = rows.next()? {
                        plan.push(row.get::<_, String>(3)?);
                    }
                    Ok(plan)
                })
                .unwrap();
            let of_messages: Vec<_> = plan
                .iter()
                .filter(|step| step.contains(" messages ") || step.contains(" m "))
                .collect();
            assert!(
                of_messages
                    .iter()
                    .any(|step| step.contains("USING INDEX messages_live")),
                "{plan:#?}"
            );
            // The rest looks up single messages by id: the roots of threads.
            assert!(
                of_messages
                    .iter()
                    .all(|step| step.contains("USING INDEX messages_live")
                        || step.contains("(id=?)")),
                "{plan:#?}"
            );
        }
    }
}
