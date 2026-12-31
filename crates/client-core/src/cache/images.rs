//! The messages of a timeline that carry an image, for stepping from one to the next.

use rusqlite::params;
use yapp_domain::Seq;

use super::codec::blob;
use super::view::{SELECT_ROWS, map_row};
use super::{Cache, MessageView, Timeline, seq};
use crate::error::Result;
use crate::images::Toward;

/// Whether row `m` has an image that isn't a sticker. Files that can't be read count as
/// none, as in [`super::attachments_from`].
const HAS_IMAGE: &str = "m.attachments <> '[]' AND CASE WHEN json_valid(m.attachments) THEN \
     EXISTS (SELECT 1 FROM json_each(m.attachments) f \
         WHERE json_extract(f.value, '$.image') IS NOT NULL \
         AND NOT coalesce(json_extract(f.value, '$.sticker'), 0)) \
     ELSE 0 END";

/// The columns that say which rows are `timeline`'s and where each is, and its id in the
/// first.
fn columns(timeline: Timeline) -> (&'static str, &'static str, Vec<u8>) {
    match timeline {
        Timeline::Channel(channel) => ("channel_id", "seq", blob(channel.as_uuid())),
        Timeline::Thread { root, .. } => ("thread_root", "thread_seq", blob(root.as_uuid())),
    }
}

impl Cache {
    /// The `limit` messages with an image (stickers aside) nearest to the one at `from`,
    /// `toward` older or newer, in the list's order; with `until`, none beyond it.
    /// Places are the timeline's: a thread's own in a thread.
    pub fn rows_with_images(
        &self,
        timeline: Timeline,
        toward: Toward,
        from: Seq,
        until: Option<Seq>,
        limit: usize,
    ) -> Result<Vec<MessageView>> {
        let (scope, place, id) = columns(timeline);
        let (beyond, within, farthest, nearest_first) = match toward {
            Toward::Older => ("<", ">=", 0, "DESC"),
            Toward::Newer => (">", "<=", i64::MAX, "ASC"),
        };
        let sql = format!(
            "{SELECT_ROWS} WHERE m.{scope} = ?1 AND m.{place} {beyond} ?2 \
             AND m.{place} {within} ?3 AND NOT m.deleted AND {HAS_IMAGE} \
             ORDER BY m.{place} {nearest_first} LIMIT ?4"
        );
        let until = until.map_or(farthest, Seq::get);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let over = self.inner.over.now();
        let mut rows: Vec<MessageView> = self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&sql)?;
            let rows =
                stmt.query_map(params![id, from.get(), until, limit], |r| map_row(r, &over))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        if toward == Toward::Older {
            rows.reverse();
        }
        Ok(rows)
    }

    /// Where the stretch held without a gap around the message at `from`, which is held,
    /// ends `toward` older or newer.
    pub fn stretch_edge(
        &self,
        timeline: Timeline,
        toward: Toward,
        from: Seq,
    ) -> Result<Option<Seq>> {
        let (scope, place, id) = columns(timeline);
        let (nearest, beyond, next) = match toward {
            Toward::Older => ("MAX", "<=", "-"),
            Toward::Newer => ("MIN", ">=", "+"),
        };
        let sql = format!(
            "SELECT {nearest}(m.{place}) FROM messages m \
             WHERE m.{scope} = ?1 AND m.{place} {beyond} ?2 \
             AND NOT EXISTS (SELECT 1 FROM messages n \
                 WHERE n.{scope} = m.{scope} AND n.{place} = m.{place} {next} 1)"
        );
        let edge: Option<i64> = self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&sql)?;
            Ok(stmt.query_row(params![id, from.get()], |r| r.get(0))?)
        })?;
        edge.map(seq).transpose()
    }
}
