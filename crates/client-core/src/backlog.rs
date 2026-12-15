//! What a connection catches up on. Coming online, the server first replays what this
//! device missed; marking, per channel, the newest message the server had at that
//! moment tells that backlog (up to the mark) from what arrived live (past it) by the
//! server's own sequence numbers, with no clocks compared.

use std::collections::BTreeMap;
use std::sync::Mutex;

use yapp_domain::{ChannelId, Seq};

use crate::client::ClientHandle;

/// The mark of the latest connection.
#[derive(Default)]
pub(crate) struct Backlog {
    mark: Mutex<BTreeMap<ChannelId, Seq>>,
}

impl Backlog {
    pub(crate) fn set(&self, mark: BTreeMap<ChannelId, Seq>) {
        *self.mark.lock().unwrap_or_else(|p| p.into_inner()) = mark;
    }

    fn get(&self) -> BTreeMap<ChannelId, Seq> {
        self.mark.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl ClientHandle {
    /// Per channel, the newest message the server had when this connection came online
    /// (set before [`crate::ClientEvent::Connection`] says so): what the connection
    /// catches up on is up to there, and anything later arrived live. A channel that
    /// isn't in it appeared after connecting. Empty before the first connection.
    pub fn caught_up_to(&self) -> BTreeMap<ChannelId, Seq> {
        self.shared.backlog.get()
    }
}
