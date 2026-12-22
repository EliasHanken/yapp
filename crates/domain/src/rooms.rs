//! Temporary voice rooms (docs/plans/2026-12-22-temporary-rooms.md): who may make one in
//! a workspace, and what one is called until it's renamed.

use serde::{Deserialize, Serialize};

use crate::{ChannelName, MAX_CHANNEL_NAME_CHARS, Power, Standing};

/// Who may make a temporary room in a workspace: its owner's and admins' choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomMakers {
    /// Every member (the default).
    #[default]
    Everyone,
    /// Those who host rooms ([`crate::Switch::HostRooms`]): moderators, admins and the
    /// owner, and whom a workspace gives it to.
    Moderators,
    /// No one: rooms are off.
    Nobody,
    /// A choice a newer server knows: shown as unknown, never sent back.
    #[serde(other)]
    Unknown,
}

impl RoomMakers {
    pub const ALL: [RoomMakers; 3] = [
        RoomMakers::Everyone,
        RoomMakers::Moderators,
        RoomMakers::Nobody,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            RoomMakers::Everyone => "everyone",
            RoomMakers::Moderators => "moderators",
            RoomMakers::Nobody => "nobody",
            RoomMakers::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Option<RoomMakers> {
        RoomMakers::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// Whether `who` may make one.
    pub fn include(self, who: &Standing) -> bool {
        match self {
            RoomMakers::Everyone => true,
            RoomMakers::Moderators => who.may(Power::EndRooms),
            RoomMakers::Nobody | RoomMakers::Unknown => false,
        }
    }
}

crate::known::known_unless_unknown!(RoomMakers);

/// Leaves space for `s-room` after someone's name.
const MAX_OWNER_CHARS: usize = MAX_CHANNEL_NAME_CHARS - 6;

/// What `display_name`'s room is called: "Ada Lovelace" makes `ada-lovelaces-room`. What a
/// channel's name can't hold is left out; a name of nothing else makes `room`.
pub fn room_name(display_name: &str) -> Option<ChannelName> {
    let kept: String = display_name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '-' | '_' => ' ',
            c => c,
        })
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .take(MAX_OWNER_CHARS)
        .collect();
    let name = match kept.split_whitespace().collect::<Vec<_>>().join("-") {
        none if none.is_empty() => "room".to_owned(),
        owner => format!("{owner}s-room"),
    };
    ChannelName::parse(&name).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Role;

    fn named(display_name: &str) -> String {
        room_name(display_name).unwrap().as_str().to_owned()
    }

    #[test]
    fn a_room_goes_by_its_makers_name() {
        assert_eq!(named("Ada"), "adas-room");
        assert_eq!(named("Ada Lovelace"), "ada-lovelaces-room");
        assert_eq!(named("Åse"), "åses-room");
        assert_eq!(
            named(" ✨ Ada_B! ✨ "),
            "ada-bs-room",
            "what a name can't hold"
        );
    }

    #[test]
    fn any_display_name_makes_a_name() {
        assert_eq!(named("✨✨"), "room");
        assert_eq!(named(""), "room");
        // One character may become several in lower case: still within the limit.
        for long in ["a".repeat(200), "İ".repeat(200)] {
            let name = room_name(&long);
            assert!(name.is_some(), "{long}");
        }
    }

    #[test]
    fn who_may_make_one_follows_the_choice() {
        let may = |who: RoomMakers| {
            [Role::Member, Role::Moderator, Role::Admin, Role::Owner]
                .map(|r| who.include(&Standing::built_in(r)))
        };
        assert_eq!(may(RoomMakers::Everyone), [true; 4]);
        assert_eq!(may(RoomMakers::Moderators), [false, true, true, true]);
        assert_eq!(
            may(RoomMakers::Nobody),
            [false; 4],
            "off is off for the owner too"
        );
        assert_eq!(may(RoomMakers::Unknown), [false; 4]);
    }

    #[test]
    fn every_choice_reads_back_from_its_spelling() {
        for who in RoomMakers::ALL {
            assert_eq!(RoomMakers::parse(who.as_str()), Some(who));
        }
        assert_eq!(RoomMakers::parse("unknown"), None, "never stored");
    }
}
