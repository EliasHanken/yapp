//! Friends (docs/plans/2026-12-20-friends.md): who may send someone a friend request,
//! and the limits on requests and friends.

use serde::{Deserialize, Serialize};

/// Requests waiting on others that one person may have at once.
pub const MAX_OUTGOING_FRIEND_REQUESTS: u32 = 100;
/// Requests one person is shown at once; past it, new ones are never delivered.
pub const MAX_INCOMING_FRIEND_REQUESTS: u32 = 500;
/// Friends one person may have.
pub const MAX_FRIENDS: u32 = 1_000;
/// Days a request is shown, to both sides, before it expires.
pub const FRIEND_REQUEST_DAYS: i32 = 30;
/// Days after a decline during which the same sender's requests are never delivered.
pub const FRIEND_REQUEST_COOL_DOWN_DAYS: i32 = 90;
/// Days between two notifications of requests from the same sender.
pub const FRIEND_REQUEST_NOTIFY_DAYS: i32 = 7;

/// Who can send me friend requests. Requests already waiting are never affected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FriendRequestsFrom {
    /// Anyone who knows their exact username (the default).
    #[default]
    Everyone,
    /// Only people they share a workspace with.
    Workspaces,
    /// Nobody: they can still send requests themselves.
    Nobody,
    /// A choice a newer server knows: shown as unknown, never sent back.
    #[serde(other)]
    Unknown,
}

impl FriendRequestsFrom {
    pub const ALL: [FriendRequestsFrom; 3] = [
        FriendRequestsFrom::Everyone,
        FriendRequestsFrom::Workspaces,
        FriendRequestsFrom::Nobody,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            FriendRequestsFrom::Everyone => "everyone",
            FriendRequestsFrom::Workspaces => "workspaces",
            FriendRequestsFrom::Nobody => "nobody",
            FriendRequestsFrom::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<FriendRequestsFrom> {
        FriendRequestsFrom::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
    }
}

crate::known::known_unless_unknown!(FriendRequestsFrom);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_reads_back_from_its_spelling() {
        for from in FriendRequestsFrom::ALL {
            assert_eq!(FriendRequestsFrom::parse(from.as_str()), Some(from));
        }
        assert_eq!(
            FriendRequestsFrom::parse("unknown"),
            None,
            "the catch-all is never stored"
        );
    }
}
