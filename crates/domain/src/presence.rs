//! Presence: the status a person chooses, and what others see of it. Presence is
//! ephemeral (AGENT.md: a lossy signal, never history); only the choice is stored.

use serde::{Deserialize, Serialize};

/// What a person chose to show. Stored, so it survives restarts and follows them to
/// every device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    #[default]
    Online,
    Idle,
    /// Notifications are muted (once notifications exist).
    DoNotDisturb,
    /// Connected, but shown to others as offline.
    Invisible,
    /// A choice a newer app made: its status is unknown while connected (never drawn as
    /// online, which would claim availability nobody knows). Never offered, stored,
    /// sent or accepted.
    #[serde(other)]
    Unknown,
}

/// What others see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Online,
    Idle,
    DoNotDisturb,
    #[default]
    Offline,
    /// A status a newer server shows: neither online nor offline. Drawn with no dot,
    /// and said as "Status unknown".
    #[serde(other)]
    Unknown,
}

impl Status {
    /// Whether friends may see what someone who shows like this is doing (`doing.v1`): not
    /// on Do Not Disturb, and not when they show as offline.
    pub fn shows_doing(self) -> bool {
        matches!(self, Status::Online | Status::Idle)
    }
}

impl Presence {
    pub const ALL: [Presence; 4] = [
        Presence::Online,
        Presence::Idle,
        Presence::DoNotDisturb,
        Presence::Invisible,
    ];

    /// The status others see while this person is `connected` (on any device) or not.
    pub fn shown(self, connected: bool) -> Status {
        match (self, connected) {
            (_, false) | (Presence::Invisible, true) => Status::Offline,
            (Presence::Online, true) => Status::Online,
            (Presence::Unknown, true) => Status::Unknown,
            (Presence::Idle, true) => Status::Idle,
            (Presence::DoNotDisturb, true) => Status::DoNotDisturb,
        }
    }

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Presence::Online => "online",
            Presence::Idle => "idle",
            Presence::DoNotDisturb => "do_not_disturb",
            Presence::Invisible => "invisible",
            Presence::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<Presence> {
        Presence::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

crate::known::known_unless_unknown!(Presence, Status);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_see_the_choice_only_while_you_are_connected() {
        assert_eq!(Presence::Online.shown(true), Status::Online);
        assert_eq!(Presence::Idle.shown(true), Status::Idle);
        assert_eq!(Presence::DoNotDisturb.shown(true), Status::DoNotDisturb);
        for p in Presence::ALL {
            assert_eq!(p.shown(false), Status::Offline, "{p:?} while disconnected");
        }
    }

    #[test]
    fn invisible_looks_offline() {
        assert_eq!(Presence::Invisible.shown(true), Status::Offline);
    }

    #[test]
    fn friends_see_what_you_do_only_while_you_are_online_or_idle() {
        assert!(Status::Online.shows_doing());
        assert!(Status::Idle.shows_doing());
        for hidden in [Status::DoNotDisturb, Status::Offline, Status::Unknown] {
            assert!(!hidden.shows_doing(), "{hidden:?}");
        }
    }

    #[test]
    fn stored_spellings_round_trip() {
        for p in Presence::ALL {
            assert_eq!(Presence::parse(p.as_str()), Some(p));
        }
        assert_eq!(Presence::DoNotDisturb.as_str(), "do_not_disturb");
        assert_eq!(Presence::parse("away"), None);
        assert_eq!(Presence::parse("unknown"), None, "never read from storage");
    }
}
