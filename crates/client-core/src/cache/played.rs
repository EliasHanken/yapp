//! Which voice messages you've played on this device.

use std::collections::HashSet;

use yapp_domain::AttachmentId;

use super::{Cache, blob, uuid_at};
use crate::error::Result;

impl Cache {
    /// The voice messages played here.
    pub fn voice_played(&self) -> Result<HashSet<AttachmentId>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached("SELECT attachment_id FROM voice_played")?;
            let played = stmt.query_map([], |r| Ok(AttachmentId::from_uuid(uuid_at(r, 0)?)))?;
            Ok(played.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Note that `file` was played, without waiting for it to be written.
    pub(crate) fn queue_voice_played(&self, file: AttachmentId) -> Result<()> {
        self.inner.writer.queue(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO voice_played (attachment_id) VALUES (?1)",
                [blob(file.as_uuid())],
            )?;
            Ok(())
        })
    }
}
