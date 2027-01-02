//! What you chose for each of your agents in the message field: how it does what you ask, and how
//! fast. Kept on this device, as [`crate::asks_in`] is. What the agent offers by then is looked at
//! as it's shown, so nothing here makes it do more.

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;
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
