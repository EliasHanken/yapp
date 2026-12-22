//! Where you were when you left, on this device: the workspace, each one's channel and
//! whether the details panel was open. Kept with the device's other preferences.
//!
//! Only channels: a conversation is never kept, so the app doesn't open onto someone's
//! direct messages with others around.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, WorkspaceId};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "left_at";

/// Where you left the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftAt {
    /// The workspace you were in last.
    pub workspace: Option<WorkspaceId>,
    /// The channel you had open last in each workspace.
    channels: BTreeMap<WorkspaceId, ChannelId>,
    pub details_open: bool,
}

impl Default for LeftAt {
    fn default() -> LeftAt {
        LeftAt {
            workspace: None,
            channels: BTreeMap::new(),
            details_open: true,
        }
    }
}

impl LeftAt {
    /// The channel you had open last in `workspace`.
    pub fn channel(&self, workspace: WorkspaceId) -> Option<ChannelId> {
        self.channels.get(&workspace).copied()
    }

    /// You opened `channel` of `workspace`; whether that's news.
    pub fn opened(&mut self, workspace: WorkspaceId, channel: ChannelId) -> bool {
        let moved = self.workspace.replace(workspace) != Some(workspace);
        self.channels.insert(workspace, channel) != Some(channel) || moved
    }

    /// As stored; anything unreadable starts afresh.
    fn parse(stored: Option<&str>) -> LeftAt {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// Where you left the app on this device.
    pub fn left_at(&self) -> LeftAt {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        LeftAt::parse(stored.as_deref())
    }

    /// Keep `left_at` for the next start, without waiting for it to be written.
    pub fn keep_left_at(&self, left_at: &LeftAt) -> Result<(), ClientError> {
        let json =
            serde_json::to_string(left_at).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.queue_pref(KEY, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_remembers_a_channel_for_each_workspace_and_the_last_workspace() {
        let (home, work) = (WorkspaceId::new(), WorkspaceId::new());
        let (a, b) = (ChannelId::new(), ChannelId::new());
        let mut left = LeftAt::default();
        assert!(left.opened(home, a));
        assert!(left.opened(work, b));
        assert!(!left.opened(work, b), "nothing new to write");
        assert!(left.opened(home, a), "the workspace changed");
        left.details_open = false;

        let stored = serde_json::to_string(&left).unwrap();
        let back = LeftAt::parse(Some(&stored));
        assert_eq!(back, left);
        assert_eq!(back.workspace, Some(home));
        assert_eq!(back.channel(work), Some(b));
    }

    #[test]
    fn nothing_kept_or_unreadable_starts_afresh_with_the_details_open() {
        for stored in [None, Some("{"), Some("{}")] {
            assert_eq!(LeftAt::parse(stored), LeftAt::default());
        }
        assert!(LeftAt::default().details_open);
    }
}
