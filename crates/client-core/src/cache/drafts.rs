//! Composer drafts: what you typed in a channel or a thread and haven't sent, kept on
//! this device between switches and runs. Never synced. A channel that leaves the cache
//! takes its drafts with it, its threads' included ([`super::unsent`] has them then).

use rusqlite::{OptionalExtension, params};

use super::codec::blob;
use super::{Cache, Timeline};
use crate::error::Result;

impl Cache {
    /// What you had typed in `timeline`'s composer and not sent ('' for nothing).
    pub fn draft(&self, timeline: Timeline) -> Result<String> {
        self.inner.reads.with(|conn| {
            let draft: Option<String> = match timeline {
                Timeline::Channel(channel) => conn
                    .query_row(
                        "SELECT draft FROM channels WHERE id = ?1",
                        [blob(channel.as_uuid())],
                        |r| r.get(0),
                    )
                    .optional()?,
                Timeline::Thread { root, .. } => conn
                    .query_row(
                        "SELECT text FROM thread_drafts WHERE root_id = ?1",
                        [blob(root.as_uuid())],
                        |r| r.get(0),
                    )
                    .optional()?,
            };
            Ok(draft.unwrap_or_default())
        })
    }

    /// Keep `text` as `timeline`'s unsent draft ('' drops it). A channel not cached has
    /// nowhere to keep one, for itself or its threads.
    pub async fn save_draft(&self, timeline: Timeline, text: &str) -> Result<()> {
        let text = text.to_owned();
        self.inner
            .writer
            .run(move |conn| {
                match timeline {
                    Timeline::Channel(channel) => {
                        conn.execute(
                            "UPDATE channels SET draft = ?2 WHERE id = ?1",
                            params![blob(channel.as_uuid()), text],
                        )?;
                    }
                    Timeline::Thread { root, .. } if text.is_empty() => {
                        conn.execute(
                            "DELETE FROM thread_drafts WHERE root_id = ?1",
                            [blob(root.as_uuid())],
                        )?;
                    }
                    Timeline::Thread { channel, root } => {
                        conn.execute(
                            "INSERT INTO thread_drafts (root_id, channel_id, text)
                             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM channels WHERE id = ?2)
                             ON CONFLICT (root_id) DO UPDATE SET text = excluded.text",
                            params![blob(root.as_uuid()), blob(channel.as_uuid()), text],
                        )?;
                    }
                }
                Ok(())
            })
            .await
    }
}
