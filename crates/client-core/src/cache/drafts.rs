//! Composer drafts: what you typed in a channel and haven't sent, kept on this device
//! between channel switches and runs. Never synced. A channel that leaves the cache
//! takes its draft with it.

use rusqlite::{OptionalExtension, params};
use yapp_domain::ChannelId;

use super::Cache;
use super::codec::blob;
use crate::error::Result;

impl Cache {
    /// What you had typed in `channel`'s composer and not sent ('' for nothing).
    pub fn draft(&self, channel: ChannelId) -> Result<String> {
        self.inner.reads.with(|conn| {
            let draft: Option<String> = conn
                .query_row(
                    "SELECT draft FROM channels WHERE id = ?1",
                    [blob(channel.as_uuid())],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(draft.unwrap_or_default())
        })
    }

    /// Keep `text` as `channel`'s unsent draft ('' drops it). A channel not cached has
    /// nowhere to keep one.
    pub async fn save_draft(&self, channel: ChannelId, text: &str) -> Result<()> {
        let text = text.to_owned();
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE channels SET draft = ?2 WHERE id = ?1",
                    params![blob(channel.as_uuid()), text],
                )?;
                Ok(())
            })
            .await
    }
}
