//! DM safety (docs/plans/2026-12-20-dm-safety.md): who may start a conversation with
//! someone, and the request state of a conversation that waits on them.

use serde::{Deserialize, Serialize};

/// Who can message me: who may start a new conversation with a person. Opening a
/// conversation that exists already is never affected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DmFrom {
    /// Anyone they share a workspace with (the default, and how it always was).
    #[default]
    Workspaces,
    /// Anyone they share a workspace with, but someone they don't already talk to waits
    /// in their requests until they accept.
    Requests,
    /// Only people they already talk to: anyone else is refused, and told why.
    Existing,
    /// Only friends and people they already talk to (Friends): anyone else is refused,
    /// and told why. Friends come in under every choice; this one lets nobody else.
    Friends,
    /// A choice a newer server knows: shown as unknown, never sent back.
    #[serde(other)]
    Unknown,
}

impl DmFrom {
    pub const ALL: [DmFrom; 4] = [
        DmFrom::Workspaces,
        DmFrom::Requests,
        DmFrom::Existing,
        DmFrom::Friends,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            DmFrom::Workspaces => "workspaces",
            DmFrom::Requests => "requests",
            DmFrom::Existing => "existing",
            DmFrom::Friends => "friends",
            DmFrom::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<DmFrom> {
        DmFrom::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

crate::known::known_unless_unknown!(DmFrom);

/// Where a conversation that waits on its member stands. A membership with none is
/// accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DmRequest {
    /// Waiting: listed in their requests until they accept or ignore it.
    Pending,
    /// Ignored: listed nowhere, and the people who wrote are never told.
    Ignored,
}

impl DmRequest {
    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            DmRequest::Pending => "pending",
            DmRequest::Ignored => "ignored",
        }
    }

    pub fn parse(s: &str) -> Option<DmRequest> {
        [DmRequest::Pending, DmRequest::Ignored]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_reads_back_from_its_spelling() {
        for from in DmFrom::ALL {
            assert_eq!(DmFrom::parse(from.as_str()), Some(from));
        }
        assert_eq!(
            DmFrom::parse("unknown"),
            None,
            "the catch-all is never stored"
        );
        for r in [DmRequest::Pending, DmRequest::Ignored] {
            assert_eq!(DmRequest::parse(r.as_str()), Some(r));
        }
    }
}
