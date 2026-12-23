//! A workspace's tone (`tone.v1`): how much of the fun moves by itself and how close at
//! hand it is. The same layout and colours in each; anyone may choose their own instead.

use serde::{Deserialize, Serialize};

/// From calm to lively.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Nothing moves by itself.
    Focus,
    /// GIFs play once (the default).
    #[default]
    Mixed,
    /// GIFs keep playing, and stickers and GIFs are within reach.
    Play,
    /// A choice a newer server knows: shown as [`Mixed`](Self::Mixed), never sent back.
    #[serde(other)]
    Unknown,
}

impl Tone {
    pub const ALL: [Tone; 3] = [Tone::Focus, Tone::Mixed, Tone::Play];

    /// The stored and wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Tone::Focus => "focus",
            Tone::Mixed => "mixed",
            Tone::Play => "play",
            Tone::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<Tone> {
        Tone::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// Whether it's the one a workspace has until someone chooses.
    pub fn is_default(&self) -> bool {
        *self == Tone::default()
    }
}

crate::known::known_unless_unknown!(Tone);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_spelled_the_same_stored_and_sent() {
        for tone in Tone::ALL {
            assert_eq!(Tone::parse(tone.as_str()), Some(tone));
            let sent = serde_json::to_string(&tone).expect("sent");
            assert_eq!(sent, format!("\"{}\"", tone.as_str()));
        }
        assert_eq!(Tone::parse("unknown"), None);
        let newer: Tone = serde_json::from_str("\"carnival\"").expect("read");
        assert_eq!(newer, Tone::Unknown);
    }
}
