//! An ordered index over one channel's cached rows, for virtualized lists.
//!
//! Holds only row keys in memory (16 bytes per row). Rows are fetched by key range on
//! demand from a read connection, so rendering a window over 100k messages touches
//! only the visible rows.

use std::ops::Range;
use std::sync::Arc;

use rusqlite::{Connection, params};
use yapp_domain::{ChannelId, MessageId, ProfileImageId, Seq, UserId};
use yapp_protocol::http::{AttachmentDto, ReactionDto, UserDto};

use super::Inner;
use super::codec::{blob, opt_uuid_at, uuid_at};
use crate::error::{ClientError, Result};

/// Delivery state of a cached message as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryState {
    Pending,
    Sent,
    Failed { reason: String },
}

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
    /// The text was changed after sending.
    pub edited: bool,
    pub attachments: Vec<AttachmentDto>,
    /// Reactions, first added first; `me` marks yours.
    pub reactions: Vec<ReactionDto>,
    /// The message this one answers.
    pub reply_to: Option<Quote>,
    /// A GIF sent as the message.
    pub gif: Option<yapp_protocol::http::GifDto>,
    /// The record of a call in this conversation (made by the server, authored by
    /// whoever started the call): show it as "Call, 12 min" or "Missed call", not as
    /// `body`, which is a summary for older apps.
    pub call: Option<yapp_protocol::http::CallRecordDto>,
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
    /// How many files it carries.
    pub files: usize,
    /// Whether it's a GIF.
    pub gif: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKey {
    /// A server-sequenced row.
    Sent(i64),
    /// A local (pending or failed) row, ordered after all sent rows.
    Local(i64),
}

/// Index over one channel. `Send + Sync`; borrows a pooled read connection per call.
pub struct ChannelView {
    inner: Arc<Inner>,
    channel: ChannelId,
    keys: Vec<RowKey>,
    sent_count: usize,
    max_seq: i64,
}

pub(super) const SELECT_ROWS: &str = "SELECT m.local_id, m.id, m.seq, m.author_id, coalesce(u.username, ''), \
     coalesce(u.display_name, ''), m.body, m.created_at_ms, m.state, m.fail_reason, \
     m.edited_at_ms, m.attachments, u.avatar_id, m.reactions, \
     m.reply_to, coalesce(q.seq, m.reply_to_seq), q.local_id, q.author_id, \
     coalesce(qu.username, ''), coalesce(qu.display_name, ''), qu.avatar_id, q.body, q.deleted, \
     q.attachments, m.channel_id, m.gif, q.gif IS NOT NULL, m.call \
     FROM messages m \
     LEFT JOIN users u ON u.id = m.author_id \
     LEFT JOIN messages q ON q.id = m.reply_to \
     LEFT JOIN users qu ON qu.id = q.author_id ";

pub(super) fn map_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessageView> {
    let state: String = r.get(8)?;
    let seq: Option<i64> = r.get(2)?;
    Ok(MessageView {
        local_id: r.get(0)?,
        id: opt_uuid_at(r, 1)?.map(MessageId::from_uuid),
        seq: seq.and_then(|s| Seq::try_from(s).ok()),
        author: UserDto {
            id: UserId::from_uuid(uuid_at(r, 3)?),
            username: r.get(4)?,
            display_name: r.get(5)?,
            avatar: opt_uuid_at(r, 12)?.map(ProfileImageId::from_uuid),
        },
        body: r.get(6)?,
        created_at_ms: r.get(7)?,
        state: match state.as_str() {
            "pending" => DeliveryState::Pending,
            "failed" => DeliveryState::Failed {
                reason: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
            },
            _ => DeliveryState::Sent,
        },
        edited: r.get::<_, Option<i64>>(10)?.is_some(),
        attachments: super::attachments_from(&r.get::<_, String>(11)?),
        reactions: super::reactions_from(&r.get::<_, String>(13)?),
        reply_to: map_quote(r)?,
        gif: super::gif_from(r.get(25)?),
        call: super::call_from(r.get(27)?),
    })
}

/// Columns 14 to 23 of [`SELECT_ROWS`].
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
            },
            body: r.get(21)?,
            deleted: r.get(22)?,
            files: super::attachments_from(&r.get::<_, String>(23)?).len(),
            gif: r.get(26)?,
        }),
    };
    Ok(Some(Quote {
        id: MessageId::from_uuid(id),
        seq: seq.and_then(|s| Seq::try_from(s).ok()),
        held,
    }))
}

fn load_sent(conn: &Connection, channel: &[u8], after: i64) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT seq FROM messages WHERE channel_id = ?1 AND seq > ?2 AND NOT deleted ORDER BY seq",
    )?;
    stmt.query_map(params![channel, after], |r| r.get(0))?
        .collect()
}

fn load_locals(conn: &Connection, channel: &[u8]) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT local_id FROM messages WHERE channel_id = ?1 AND seq IS NULL ORDER BY local_id",
    )?;
    stmt.query_map([channel], |r| r.get(0))?.collect()
}

impl ChannelView {
    pub(crate) fn open(inner: Arc<Inner>, channel: ChannelId) -> Result<ChannelView> {
        let mut view = ChannelView {
            inner,
            channel,
            keys: Vec::new(),
            sent_count: 0,
            max_seq: 0,
        };
        view.reload()?;
        Ok(view)
    }

    pub fn channel(&self) -> ChannelId {
        self.channel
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
        let channel = blob(self.channel.as_uuid());
        self.inner.reads().with(|conn| {
            let mut out = Vec::with_capacity(keys.len());
            if let (Some(lo), Some(hi)) = (sent.first(), sent.last()) {
                let mut stmt = conn.prepare_cached(&format!(
                    "{SELECT_ROWS} WHERE m.channel_id = ?1 AND m.seq BETWEEN ?2 AND ?3 AND NOT m.deleted \
                     ORDER BY m.seq"
                ))?;
                let rows = stmt.query_map(params![&channel, lo, hi], map_row)?;
                for r in rows {
                    out.push(r?);
                }
            }
            for local in &locals {
                let mut stmt = conn.prepare_cached(&format!("{SELECT_ROWS} WHERE m.local_id = ?1"))?;
                let mut rows = stmt.query_map([local], map_row)?;
                if let Some(r) = rows.next() {
                    out.push(r?);
                }
            }
            if out.len() != keys.len() {
                // Rows changed under us (e.g. a pending row was reconciled); the caller
                // should refresh. Return what exists rather than misaligned data.
                tracing::debug!(expected = keys.len(), got = out.len(), "channel view is stale");
            }
            Ok(out)
        })
    }

    /// Index of the row with `local_id` in this view, if it belongs to this channel and
    /// is in the index (e.g. to jump to a search hit). `None` for unknown rows.
    pub fn position_of(&self, local_id: i64) -> Result<Option<usize>> {
        let channel = blob(self.channel.as_uuid());
        let found: Option<Option<i64>> = self.inner.reads().with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT seq FROM messages WHERE local_id = ?1 AND channel_id = ?2",
            )?;
            let mut rows = stmt.query_map(params![local_id, &channel], |r| r.get(0))?;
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

    /// Pick up rows added or changed since the index was built.
    pub fn refresh(&mut self) -> Result<()> {
        let channel = blob(self.channel.as_uuid());
        let (appended, total, locals) = self.inner.reads().with(|conn| {
            let appended = load_sent(conn, &channel, self.max_seq)?;
            let total: i64 = conn.query_row(
                "SELECT count(*) FROM messages WHERE channel_id = ?1 AND seq IS NOT NULL AND NOT deleted",
                [&channel],
                |r| r.get(0),
            )?;
            Ok((appended, total, load_locals(conn, &channel)?))
        })?;
        let total = usize::try_from(total).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        if total != self.sent_count + appended.len() {
            // Rows arrived below the newest seq (backfill): rebuild.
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
        let channel = blob(self.channel.as_uuid());
        let (sent, locals) = self
            .inner
            .reads()
            .with(|conn| Ok((load_sent(conn, &channel, 0)?, load_locals(conn, &channel)?)))?;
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
