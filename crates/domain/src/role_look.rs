//! How a role shows (docs/plans/2026-12-22-roles-and-permissions.md): an icon and a colour,
//! both from short lists the app draws well in light and dark. Neither says what the role
//! may do. Its colour is one of the [`crate::ProfileColour`]s, or none.

use serde::{Deserialize, Serialize};

/// A role's icon, named for what it shows rather than for the drawing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleIcon {
    #[default]
    People,
    PersonCheck,
    Shield,
    Key,
    Voice,
    Message,
    Bell,
    Smile,
    Sparkles,
    Ticket,
    Timer,
    Eye,
    Video,
    Code,
    Blocks,
    Chart,
    /// One a newer server knows: drawn as [`RoleIcon::People`].
    #[serde(other)]
    Unknown,
}

impl RoleIcon {
    /// Every icon, in the order the app offers them.
    pub const ALL: [RoleIcon; 16] = [
        RoleIcon::People,
        RoleIcon::PersonCheck,
        RoleIcon::Shield,
        RoleIcon::Key,
        RoleIcon::Voice,
        RoleIcon::Message,
        RoleIcon::Bell,
        RoleIcon::Smile,
        RoleIcon::Sparkles,
        RoleIcon::Ticket,
        RoleIcon::Timer,
        RoleIcon::Eye,
        RoleIcon::Video,
        RoleIcon::Code,
        RoleIcon::Blocks,
        RoleIcon::Chart,
    ];

    /// The stored and wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            RoleIcon::People => "people",
            RoleIcon::PersonCheck => "person_check",
            RoleIcon::Shield => "shield",
            RoleIcon::Key => "key",
            RoleIcon::Voice => "voice",
            RoleIcon::Message => "message",
            RoleIcon::Bell => "bell",
            RoleIcon::Smile => "smile",
            RoleIcon::Sparkles => "sparkles",
            RoleIcon::Ticket => "ticket",
            RoleIcon::Timer => "timer",
            RoleIcon::Eye => "eye",
            RoleIcon::Video => "video",
            RoleIcon::Code => "code",
            RoleIcon::Blocks => "blocks",
            RoleIcon::Chart => "chart",
            RoleIcon::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<RoleIcon> {
        RoleIcon::ALL.into_iter().find(|i| i.as_str() == s)
    }
}

crate::known::known_unless_unknown!(RoleIcon);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_spelled_as_it_is_sent() {
        for icon in RoleIcon::ALL {
            assert_eq!(serde_json::to_value(icon).unwrap(), icon.as_str());
            assert_eq!(RoleIcon::parse(icon.as_str()), Some(icon));
        }
        let newer: RoleIcon = serde_json::from_str("\"volcano\"").unwrap();
        assert_eq!(newer, RoleIcon::Unknown);
        assert_eq!(RoleIcon::parse("unknown"), None, "never stored");
    }
}
