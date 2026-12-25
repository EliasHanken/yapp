//! What you picked lately in the composer's lists (⌘J, `/`, `@`, `:`), kept on this device
//! so it still comes first after a restart. Never synced, and gone when you sign out.

use crate::client::ClientHandle;
use crate::composer::{ActionKey, Recents};
use crate::error::{ClientError, Result};

const KEY: &str = "composer.recent_picks";

impl ClientHandle {
    /// What you picked lately in the composer's lists on this device, as last kept.
    /// None if what's kept can't be read.
    pub fn recent_picks(&self) -> Recents {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        let newest_first: Vec<ActionKey> = stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        let mut recents = Recents::default();
        for key in newest_first.into_iter().rev() {
            recents.note(key);
        }
        recents
    }

    /// Keep `recents`, without waiting for it to be written.
    pub fn keep_recent_picks(&self, recents: &Recents) -> Result<()> {
        let newest_first: Vec<&ActionKey> = recents.iter().collect();
        let json = serde_json::to_string(&newest_first)
            .map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.queue_pref(KEY, &json)
    }
}
