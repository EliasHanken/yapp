//! The conversations you pinned among your messages, kept on this device: in a place of their
//! own, so an app that doesn't know them leaves them as they are. Gone when you sign out.

use yapp_domain::ChannelId;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

const KEY: &str = "conversations.pinned";

impl ClientHandle {
    /// The conversations you pinned on this device, the first one pinned first. None if what's
    /// kept can't be read.
    pub fn pinned_conversations(&self) -> Vec<ChannelId> {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Keep `pinned`, without waiting for it to be written.
    pub fn keep_pinned_conversations(&self, pinned: &[ChannelId]) -> Result<()> {
        let json =
            serde_json::to_string(pinned).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.queue_pref(KEY, &json)
    }
}
