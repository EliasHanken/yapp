//! Where you were when you left, on this device: the workspace, each one's channel,
//! whether the details panel was open, whether you hid the sidebar, and who has a face in the
//! rail. Kept with the device's other preferences.
//!
//! The app opens only onto channels, never a conversation, so it doesn't show someone's
//! direct messages with others around. The last few places you were, conversations too,
//! are kept only for the list ⌘K shows once you ask for it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, WorkspaceId};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "left_at";

/// How many places are remembered.
const PLACES: usize = 8;

/// A conversation with a spot among the faces in the rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Face {
    pub channel: ChannelId,
    /// You chose Keep here: nobody new takes the spot.
    #[serde(default)]
    pub kept: bool,
}

impl Face {
    /// `channel`'s, for as long as nobody new needs the spot.
    pub fn of(channel: ChannelId) -> Self {
        Face {
            channel,
            kept: false,
        }
    }
}

/// Where you left the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftAt {
    /// The workspace you were in last.
    pub workspace: Option<WorkspaceId>,
    /// The channel you had open last in each workspace.
    channels: BTreeMap<WorkspaceId, ChannelId>,
    pub details_open: bool,
    /// You hid the sidebar. A window too small for it changes nothing here.
    pub sidebar_hidden: bool,
    /// Who has a face in the rail, from the bottom up.
    pub faces: Vec<Face>,
    /// The channels and conversations you had open last, newest first.
    been: Vec<ChannelId>,
}

impl Default for LeftAt {
    fn default() -> LeftAt {
        LeftAt {
            workspace: None,
            channels: BTreeMap::new(),
            details_open: true,
            sidebar_hidden: false,
            faces: Vec::new(),
            been: Vec::new(),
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

    /// The channels and conversations you had open last, newest first.
    pub fn been(&self) -> &[ChannelId] {
        &self.been
    }

    /// You're in `channel` now; whether that's news.
    pub fn went_to(&mut self, channel: ChannelId) -> bool {
        if self.been.first() == Some(&channel) {
            return false;
        }
        self.been.retain(|c| *c != channel);
        self.been.insert(0, channel);
        self.been.truncate(PLACES);
        true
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
        left.sidebar_hidden = true;

        let stored = serde_json::to_string(&left).unwrap();
        let back = LeftAt::parse(Some(&stored));
        assert_eq!(back, left);
        assert_eq!(back.workspace, Some(home));
        assert_eq!(back.channel(work), Some(b));
    }

    #[test]
    fn the_last_places_are_newest_first_each_once_and_only_a_few() {
        let places: Vec<ChannelId> = (0..PLACES + 2).map(|_| ChannelId::new()).collect();
        let mut left = LeftAt::default();
        for place in &places {
            assert!(left.went_to(*place));
        }
        assert!(!left.went_to(places[PLACES + 1]), "you're there");
        assert!(left.went_to(places[PLACES]));
        assert_eq!(left.been().len(), PLACES);
        assert_eq!(left.been()[..2], [places[PLACES], places[PLACES + 1]]);
        let stored = serde_json::to_string(&left).unwrap();
        assert_eq!(LeftAt::parse(Some(&stored)).been(), left.been());
    }

    #[test]
    fn nothing_kept_or_unreadable_starts_afresh_with_the_details_open() {
        for stored in [None, Some("{"), Some("{}")] {
            assert_eq!(LeftAt::parse(stored), LeftAt::default());
        }
        assert!(LeftAt::default().details_open);
        assert!(!LeftAt::default().sidebar_hidden);
        // As a version without a sidebar to hide kept it.
        let older = LeftAt::parse(Some(r#"{"details_open":false}"#));
        assert!(!older.details_open && !older.sidebar_hidden);
    }
}
