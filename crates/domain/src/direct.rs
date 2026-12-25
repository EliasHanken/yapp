//! Direct connections (docs/plans/2026-12-20-fast-voice.md, "Direct 1:1 calls"): who a
//! person's app may connect to straight, without the relay in between. A direct
//! connection shows the other side your network addresses, so everyone chooses.

use serde::{Deserialize, Serialize};

/// Direct connections: with whom a one-to-one call may leave the relay. Whatever the
/// choice, never with someone blocked, and never before both are in the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectConnections {
    /// Friends and people they talk to: a friend, or someone in a
    /// conversation where both have written.
    Talk,
    /// Friends only.
    Friends,
    /// Never: always through the relay.
    Never,
    /// A choice a newer server knows: shown as unknown, never sent back.
    #[serde(other)]
    Unknown,
}

impl DirectConnections {
    /// For whoever hasn't chosen. The only place that says so: the server stores a choice
    /// only once it's made, and apps ask the server.
    pub const DEFAULT: DirectConnections = DirectConnections::Talk;

    pub const ALL: [DirectConnections; 3] = [
        DirectConnections::Talk,
        DirectConnections::Friends,
        DirectConnections::Never,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            DirectConnections::Talk => "talk",
            DirectConnections::Friends => "friends",
            DirectConnections::Never => "never",
            DirectConnections::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<DirectConnections> {
        DirectConnections::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

crate::known::known_unless_unknown!(DirectConnections);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_reads_back_from_its_spelling() {
        for choice in DirectConnections::ALL {
            assert_eq!(DirectConnections::parse(choice.as_str()), Some(choice));
        }
        assert_eq!(
            DirectConnections::parse("unknown"),
            None,
            "the catch-all is never stored"
        );
        assert!(DirectConnections::ALL.contains(&DirectConnections::DEFAULT));
    }
}
