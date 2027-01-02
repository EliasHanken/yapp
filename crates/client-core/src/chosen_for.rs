//! What you chose for each of your agents in the message field: how it does what you ask, and how
//! fast. Kept on this device, as [`crate::asks_in`] is. What the agent offers by then is looked at
//! as it's shown, so nothing here makes it do more.

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::agent_offer::AgentWay;

use crate::client::ClientHandle;

/// What's left out was never chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenFor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<AgentWay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<Speed>,
}

/// Which model it takes, and how hard that one thinks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    /// The one for what's small, whichever that is then.
    Fast,
    /// The one for what's hard.
    Deep,
    /// The one with this id. Without an effort it thinks as hard as it usually does.
    Model { id: String, effort: Option<String> },
}

fn key(agent: UserId) -> String {
    format!("chosen_for.{agent}")
}

fn begun_key(channel: ChannelId) -> String {
    format!("begun_in.{channel}")
}

impl ClientHandle {
    /// What you chose for `agent` last. One that can't be read is one that only answers, which is the
    /// least there is.
    pub fn chosen_for(&self, agent: UserId) -> ChosenFor {
        let kept = self.shared.cache.pref(&key(agent)).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading what was chosen for an agent failed");
            Some(String::new())
        });
        kept.map_or_else(ChosenFor::default, |kept| read(&kept))
    }

    /// The agents that the draft in `channel` is held to an order without changes for, each with the
    /// way: see [`Self::set_begun_in`]. What can't be read is an Ask, for whom the field asks.
    pub fn begun_in(&self, channel: ChannelId) -> Vec<(UserId, AgentWay)> {
        let kept = match self.shared.cache.pref(&begun_key(channel)) {
            Ok(None) => return Vec::new(),
            Ok(Some(kept)) => serde_json::from_str(&kept).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        kept.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading how a draft was begun failed");
            let asked = self.asks_in(channel);
            asked
                .map(|agent| (agent.id, AgentWay::Ask))
                .into_iter()
                .collect()
        })
    }

    /// `channel`'s draft was begun as an order that changes nothing, for each of these agents. Kept
    /// beside the draft, so that it's no more than that after a restart either.
    pub fn set_begun_in(&self, channel: ChannelId, begun: &[(UserId, AgentWay)]) {
        let (cache, key) = (&self.shared.cache, begun_key(channel));
        let kept = match begun {
            [] => cache.queue_no_pref(&key),
            _ => cache.queue_pref(&key, &serde_json::to_string(begun).unwrap_or_default()),
        };
        if let Err(e) = kept {
            tracing::warn!(error = %e, "keeping how a draft was begun failed");
        }
    }

    /// What's kept of how `channel`'s draft was begun can't be read.
    #[cfg(feature = "testing")]
    pub fn pretend_begun_unreadable(&self, channel: ChannelId) {
        let kept = self.shared.cache.queue_pref(&begun_key(channel), "{");
        kept.expect("kept");
    }

    /// Kept for `agent` from now on.
    pub fn set_chosen_for(&self, agent: UserId, chosen: &ChosenFor) {
        let kept = serde_json::to_string(chosen).unwrap_or_default();
        if let Err(e) = self.shared.cache.queue_pref(&key(agent), &kept) {
            tracing::warn!(error = %e, "keeping what was chosen for an agent failed");
        }
    }
}

fn read(kept: &str) -> ChosenFor {
    serde_json::from_str(kept).unwrap_or(ChosenFor {
        way: Some(AgentWay::Ask),
        speed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cant_be_read_only_answers() {
        for speed in [
            None,
            Some(Speed::Fast),
            Some(Speed::Model {
                id: "opus".into(),
                effort: Some("high".into()),
            }),
        ] {
            let chosen = ChosenFor {
                way: Some(AgentWay::Plan),
                speed,
            };
            assert_eq!(read(&serde_json::to_string(&chosen).unwrap()), chosen);
        }
        for broken in ["", "{", r#"{"way":"build","speed":"warp"}"#] {
            assert_eq!(read(broken).way, Some(AgentWay::Ask), "{broken}");
        }
    }
}
