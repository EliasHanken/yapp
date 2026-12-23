//! The messages of a timeline that carry an image, for stepping from one to the next.

use rusqlite::params;
use yapp_domain::Seq;

use super::codec::blob;
use super::view::{SELECT_ROWS, map_row};
use super::{Cache, MessageView, Timeline};
use crate::error::Result;
use crate::images::Toward;

/// Whether row `m` has an image that isn't a sticker. Files that can't be read count as
/// none, as in [`super::attachments_from`].
const HAS_IMAGE: &str = "m.attachments <> '[]' AND CASE WHEN json_valid(m.attachments) THEN \
     EXISTS (SELECT 1 FROM json_each(m.attachments) f \
         WHERE json_extract(f.value, '$.image') IS NOT NULL \
         AND NOT coalesce(json_extract(f.value, '$.sticker'), 0)) \
     ELSE 0 END";

impl Cache {
    /// The `limit` messages with an image (stickers aside) nearest to the one at `from`,
    /// `toward` older or newer, in the list's order; with `down_to`, none before it.
    /// Places are the timeline's: a thread's own in a thread.
    pub fn rows_with_images(
        &self,
        timeline: Timeline,
        toward: Toward,
        from: Seq,
        down_to: Option<Seq>,
        limit: usize,
    ) -> Result<Vec<MessageView>> {
        let (scope, place, id) = match timeline {
            Timeline::Channel(channel) => ("m.channel_id", "m.seq", blob(channel.as_uuid())),
            Timeline::Thread { root, .. } => {
                ("m.thread_root", "m.thread_seq", blob(root.as_uuid()))
            }
        };
        let (beyond, nearest_first) = match toward {
            Toward::Older => ("<", "DESC"),
            Toward::Newer => (">", "ASC"),
        };
        let sql = format!(
            "{SELECT_ROWS} WHERE {scope} = ?1 AND {place} {beyond} ?2 AND {place} >= ?3 \
             AND NOT m.deleted AND {HAS_IMAGE} ORDER BY {place} {nearest_first} LIMIT ?4"
        );
        let down_to = down_to.unwrap_or(Seq::ZERO).get();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut rows: Vec<MessageView> = self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(params![id, from.get(), down_to, limit], map_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        if toward == Toward::Older {
            rows.reverse();
        }
        Ok(rows)
    }
}
