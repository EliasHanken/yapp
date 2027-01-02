//! Which channels' message fields ask an agent, and which one. Kept on this device beside the
//! channel's draft, so that a draft for an agent is still for that one after a restart.

use yapp_domain::ChannelId;
use yapp_protocol::http::UserDto;

use crate::client::ClientHandle;

fn key(channel: ChannelId) -> String {
    format!("asks_in.{channel}")
}

impl ClientHandle {
    /// The agent that `channel`'s field asks, as it was called then. None while it's for people.
    pub fn asks_in(&self, channel: ChannelId) -> Option<UserDto> {
        let kept = self.shared.cache.pref(&key(channel));
        let kept = kept.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading whom a field asks failed");
            None
        });
        serde_json::from_str(&kept?).ok()
    }

    /// `channel`'s field asks `agent` from now on, or writes to people.
    pub fn set_asks_in(&self, channel: ChannelId, agent: Option<&UserDto>) {
        let cache = &self.shared.cache;
        let kept = match agent.and_then(|agent| serde_json::to_string(agent).ok()) {
            Some(agent) => cache.queue_pref(&key(channel), &agent),
            None => cache.queue_no_pref(&key(channel)),
        };
        if let Err(e) = kept {
            tracing::warn!(error = %e, "keeping whom a field asks failed");
        }
    }
}
