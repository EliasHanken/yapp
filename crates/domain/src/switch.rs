//! What a role turns on (docs/plans/2026-12-22-roles-and-permissions.md): a short list of
//! switches, each opening one or more [`Power`]s, so nothing that checks a power has to
//! know about roles. A role only ever turns things on.

use serde::{Deserialize, Serialize};

use crate::{Power, Role};

/// One thing a role may turn on, for the whole workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    // Voice rooms.
    /// Start a temporary room even where only hosts may, and end anyone's.
    HostRooms,
    MovePeople,
    DisconnectPeople,
    /// Mute people for everyone.
    MutePeople,
    // Community.
    InvitePeople,
    /// Custom emoji, stickers and the soundboard's sounds.
    AddEmoji,
    /// The workspace's icon, colour and banner.
    ChangeLook,
    /// Change and cancel anyone's events, and make one even where only those who manage
    /// them may.
    ManageEvents,
    // Messages.
    DeleteMessages,
    /// Slow mode and lockdown.
    SlowDown,
    HandleReports,
    ReadAuditLog,
    // People.
    TimeOut,
    /// Keep people out of one channel, and let them back in.
    KeepOut,
    /// Remove people and ban them.
    RemovePeople,
    LiftBans,
    // Running the place.
    /// Channels and who may use them.
    ManageChannels,
    /// Apps and webhooks.
    ManageApps,
    /// The workspace's own settings, and its word filter.
    ManageWorkspace,
    ManageRoles,
    /// One a newer server knows: shown as such, never sent back.
    #[serde(other)]
    Unknown,
}

impl Switch {
    /// Every switch, in the order the app lists them.
    pub const ALL: [Switch; 20] = [
        Switch::HostRooms,
        Switch::MovePeople,
        Switch::DisconnectPeople,
        Switch::MutePeople,
        Switch::InvitePeople,
        Switch::AddEmoji,
        Switch::ChangeLook,
        Switch::ManageEvents,
        Switch::DeleteMessages,
        Switch::SlowDown,
        Switch::HandleReports,
        Switch::ReadAuditLog,
        Switch::TimeOut,
        Switch::KeepOut,
        Switch::RemovePeople,
        Switch::LiftBans,
        Switch::ManageChannels,
        Switch::ManageApps,
        Switch::ManageWorkspace,
        Switch::ManageRoles,
    ];

    /// The stored and wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Switch::InvitePeople => "invite_people",
            Switch::AddEmoji => "add_emoji",
            Switch::ChangeLook => "change_look",
            Switch::HostRooms => "host_rooms",
            Switch::ManageEvents => "manage_events",
            Switch::MovePeople => "move_people",
            Switch::DisconnectPeople => "disconnect_people",
            Switch::MutePeople => "mute_people",
            Switch::DeleteMessages => "delete_messages",
            Switch::TimeOut => "time_out",
            Switch::KeepOut => "keep_out",
            Switch::RemovePeople => "remove_people",
            Switch::LiftBans => "lift_bans",
            Switch::SlowDown => "slow_down",
            Switch::HandleReports => "handle_reports",
            Switch::ReadAuditLog => "read_audit_log",
            Switch::ManageChannels => "manage_channels",
            Switch::ManageApps => "manage_apps",
            Switch::ManageWorkspace => "manage_workspace",
            Switch::ManageRoles => "manage_roles",
            Switch::Unknown => "unknown",
        }
    }

    /// What it lets someone do, in a few words.
    pub const fn words(self) -> &'static str {
        match self {
            Switch::InvitePeople => "invite people",
            Switch::AddEmoji => "add emoji, stickers and sounds",
            Switch::ChangeLook => "change the look",
            Switch::HostRooms => "host temporary rooms",
            Switch::ManageEvents => "manage events",
            Switch::MovePeople => "move people",
            Switch::DisconnectPeople => "disconnect people",
            Switch::MutePeople => "mute people for everyone",
            Switch::DeleteMessages => "delete others' messages",
            Switch::TimeOut => "time people out",
            Switch::KeepOut => "keep people out of a channel",
            Switch::RemovePeople => "remove and ban people",
            Switch::LiftBans => "lift bans",
            Switch::SlowDown => "slow mode and lockdown",
            Switch::HandleReports => "handle reports",
            Switch::ReadAuditLog => "read the audit log",
            Switch::ManageChannels => "manage channels",
            Switch::ManageApps => "manage apps and webhooks",
            Switch::ManageWorkspace => "manage the workspace",
            Switch::ManageRoles => "manage roles",
            Switch::Unknown => "something newer",
        }
    }

    pub fn parse(s: &str) -> Option<Switch> {
        Switch::ALL.into_iter().find(|w| w.as_str() == s)
    }

    /// The switch that opens `power`.
    pub const fn of(power: Power) -> Switch {
        match power {
            Power::ManageInvites => Switch::InvitePeople,
            Power::ManageEmoji => Switch::AddEmoji,
            Power::ChangeLook => Switch::ChangeLook,
            Power::EndRooms => Switch::HostRooms,
            Power::ManageEvents => Switch::ManageEvents,
            Power::MovePeople => Switch::MovePeople,
            Power::DisconnectFromVoice => Switch::DisconnectPeople,
            Power::MuteInVoice => Switch::MutePeople,
            Power::DeleteOthersMessages => Switch::DeleteMessages,
            Power::TimeOut => Switch::TimeOut,
            Power::BanFromChannel => Switch::KeepOut,
            Power::RemoveMember | Power::BanMember => Switch::RemovePeople,
            Power::LiftBan => Switch::LiftBans,
            Power::SetSlowMode | Power::Lockdown => Switch::SlowDown,
            Power::WorkReports => Switch::HandleReports,
            Power::ReadAudit => Switch::ReadAuditLog,
            Power::ManageChannels => Switch::ManageChannels,
            Power::ManageApps | Power::ManageWebhooks => Switch::ManageApps,
            Power::ManageSettings | Power::ManageWordFilter => Switch::ManageWorkspace,
            Power::ManageRoles => Switch::ManageRoles,
        }
    }

    /// Whether having it makes someone staff ([`crate::Level::Staff`]): it reaches people or
    /// what they wrote, or runs the place. It follows the switch, not where the app lists
    /// it. One this build doesn't know isn't something everybody should have.
    pub const fn makes_staff(self) -> bool {
        !matches!(
            self,
            Switch::HostRooms
                | Switch::MovePeople
                | Switch::DisconnectPeople
                | Switch::MutePeople
                | Switch::InvitePeople
                | Switch::AddEmoji
                | Switch::ChangeLook
                | Switch::ManageEvents
        )
    }
}

crate::known::known_unless_unknown!(Switch);

/// A set of switches.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Switches(u32);

impl Switches {
    pub const NONE: Switches = Switches(0);

    /// What the owner and admins have: every switch, and those a newer server knows, for
    /// the owner. See [`Self::covers`].
    pub const EVERY: Switches = Switches(u32::MAX);

    /// What a moderator has until the workspace changes it.
    pub const MODERATOR: Switches = Switches::of(&[
        Switch::HostRooms,
        Switch::MovePeople,
        Switch::DisconnectPeople,
        Switch::MutePeople,
        Switch::ManageEvents,
        Switch::DeleteMessages,
        Switch::TimeOut,
        Switch::KeepOut,
        Switch::RemovePeople,
        Switch::SlowDown,
        Switch::HandleReports,
        Switch::ReadAuditLog,
    ]);

    /// The switches `switches`.
    pub const fn of(switches: &[Switch]) -> Switches {
        let mut bits = 0;
        let mut i = 0;
        while i < switches.len() {
            bits |= 1 << switches[i] as u32;
            i += 1;
        }
        Switches(bits)
    }

    /// The switches stored as `names`. One this build doesn't know turns nothing on here,
    /// but is kept as [`Switch::Unknown`], so nobody gives away what they can't judge.
    pub fn from_names<S: AsRef<str>>(names: &[S]) -> Switches {
        let known = |n: &S| Switch::parse(n.as_ref()).unwrap_or(Switch::Unknown);
        Switches::of(&names.iter().map(known).collect::<Vec<_>>())
    }

    pub const fn has(self, switch: Switch) -> bool {
        self.0 & (1 << switch as u32) != 0
    }

    /// Whether `self` has all that `other` does.
    pub const fn covers(self, other: Switches) -> bool {
        other.0 & !self.0 == 0
    }

    pub const fn and(self, other: Switches) -> Switches {
        Switches(self.0 | other.0)
    }

    pub const fn less(self, other: Switches) -> Switches {
        Switches(self.0 & !other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Those this build knows, in the order the app lists them.
    pub fn iter(self) -> impl Iterator<Item = Switch> {
        Switch::ALL.into_iter().filter(move |s| self.has(*s))
    }

    /// Whether any of them makes its holder staff.
    pub fn make_staff(self) -> bool {
        self.has(Switch::Unknown) || self.iter().any(Switch::makes_staff)
    }
}

impl std::fmt::Debug for Switches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

impl FromIterator<Switch> for Switches {
    fn from_iter<I: IntoIterator<Item = Switch>>(switches: I) -> Switches {
        Switches::of(&switches.into_iter().collect::<Vec<_>>())
    }
}

impl Role {
    /// What this role turns on in a workspace that changed nothing: an admin's and the
    /// owner's never change.
    pub fn switches(self) -> Switches {
        match self {
            Role::Owner => Switches::EVERY,
            Role::Admin => Switch::ALL.into_iter().collect(),
            Role::Moderator => Switches::MODERATOR,
            Role::Member | Role::Unknown => Switches::NONE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROLES: [Role; 5] = [
        Role::Owner,
        Role::Admin,
        Role::Moderator,
        Role::Member,
        Role::Unknown,
    ];

    #[test]
    fn a_switch_is_spelled_as_it_is_sent() {
        for switch in Switch::ALL.into_iter().chain([Switch::Unknown]) {
            let sent = serde_json::to_value(switch).unwrap();
            assert_eq!(sent, switch.as_str());
            assert_eq!(
                serde_json::from_value::<Switch>(sent).unwrap(),
                switch,
                "{switch:?}"
            );
        }
        assert_eq!(Switch::parse("unknown"), None, "never stored");
        assert_eq!(
            serde_json::from_str::<Switch>("\"fly\"").unwrap(),
            Switch::Unknown
        );
    }

    /// The switches give the built-in roles what the power table did, but one: an admin
    /// manages roles where there are custom ones.
    #[test]
    fn the_built_in_roles_keep_their_powers() {
        for role in ROLES {
            for power in Power::ALL {
                let has = role.switches().has(Switch::of(power));
                let new = role == Role::Admin && power == Power::ManageRoles;
                assert_eq!(has, role.may(power) || new, "{role:?} {power:?}");
            }
        }
    }

    #[test]
    fn every_switch_opens_something() {
        for switch in Switch::ALL {
            assert!(
                Power::ALL.into_iter().any(|p| Switch::of(p) == switch),
                "{switch:?}"
            );
        }
    }

    #[test]
    fn one_from_a_newer_server_turns_nothing_on_and_only_the_owner_covers_it() {
        let newer = Switches::from_names(&["time_out", "fly"]);
        assert_eq!(newer.iter().collect::<Vec<_>>(), [Switch::TimeOut]);
        assert!(newer.make_staff());
        assert!(!Role::Admin.switches().covers(newer));
        assert!(Role::Owner.switches().covers(newer));
        assert!(Role::Admin.switches().covers(Switches::MODERATOR));
    }

    #[test]
    fn sets_add_and_take_away() {
        let a = Switches::of(&[Switch::MovePeople, Switch::TimeOut]);
        let b = Switches::of(&[Switch::MovePeople]);
        assert!(a.covers(b) && !b.covers(a) && !a.is_empty());
        assert_eq!(a.less(b), Switches::of(&[Switch::TimeOut]));
        assert_eq!(b.and(a), a);
        assert!(a.make_staff() && !b.make_staff());
        assert!(Switches::NONE.is_empty() && a.covers(Switches::NONE));
    }
}
