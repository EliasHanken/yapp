//! What someone may do in a workspace, and what the four built-in roles do on a server
//! without custom ones ([`Role::may`], beta slice 5a). Where there are custom roles
//! (`roles.v1`), [`crate::Standing`] says, and the server asks nothing else: a role is then
//! a list of switches ([`crate::Switch`]), each opening some of these.
//!
//! Who gives a role matters as much as what it may do: nobody gives what they don't have,
//! the owner is whoever made the workspace, and joining makes a member. So anyone's powers
//! reach only as far as the owner's trust, and only inside that one workspace: nothing here
//! is trusted by the instance.

use crate::{Level, Role};

/// Something a role may do in a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Power {
    /// Create channels and manage who is in private ones.
    ManageChannels,
    /// The workspace's own settings.
    ManageSettings,
    /// Make roles, and give and take them; an admin's is the owner's to give.
    ManageRoles,
    /// Join links (not sign-up links: those are the owner's, `invites.rs`).
    ManageInvites,
    /// Install, upgrade and remove apps.
    ManageApps,
    /// Custom emoji, stickers and the soundboard's sounds.
    ManageEmoji,
    /// How the workspace looks: its icon, colour and banner. Not its name.
    ChangeLook,
    /// Delete someone else's message.
    DeleteOthersMessages,
    /// Remove someone from the workspace.
    RemoveMember,
    /// Ban someone, and see who is banned.
    BanMember,
    /// Lift a ban.
    LiftBan,
    /// Read and act on reports.
    WorkReports,
    /// Read the audit log.
    ReadAudit,
    /// Time someone out: they may read but not post, react or vote (beta slice 5b).
    TimeOut,
    /// Set a channel's slow mode; those who may are exempt from it (beta slice 5b).
    SetSlowMode,
    /// Start or lift a raid lockdown (beta slice 5b).
    Lockdown,
    /// The workspace's word filter (beta slice 5b).
    ManageWordFilter,
    /// Make, renew and delete incoming webhooks (docs/plans/2026-12-19-webhooks.md).
    ManageWebhooks,
    /// Move people between voice rooms (`voice.host.v1`); a workspace may let everyone.
    MovePeople,
    /// End someone's place in a voice room; they may come back.
    DisconnectFromVoice,
    /// Mute someone for everyone, in every voice room of the workspace.
    MuteInVoice,
    /// End someone else's temporary voice room, and make one where only moderators may
    /// ([`crate::RoomMakers`], docs/plans/2026-12-22-temporary-rooms.md).
    EndRooms,
    /// Change or cancel an event someone else made, and make one where only moderators may
    /// ([`crate::EventMakers`], docs/plans/2026-12-22-events.md).
    ManageEvents,
    /// Keep someone out of one channel, for a while or until it's lifted, and let them
    /// back in ("Keep people out of a channel").
    BanFromChannel,
}

impl Power {
    pub const ALL: [Power; 24] = [
        Power::ManageChannels,
        Power::ManageSettings,
        Power::ManageRoles,
        Power::ManageInvites,
        Power::ManageApps,
        Power::ManageEmoji,
        Power::ChangeLook,
        Power::DeleteOthersMessages,
        Power::RemoveMember,
        Power::BanMember,
        Power::LiftBan,
        Power::WorkReports,
        Power::ReadAudit,
        Power::TimeOut,
        Power::SetSlowMode,
        Power::Lockdown,
        Power::ManageWordFilter,
        Power::ManageWebhooks,
        Power::MovePeople,
        Power::DisconnectFromVoice,
        Power::MuteInVoice,
        Power::EndRooms,
        Power::ManageEvents,
        Power::BanFromChannel,
    ];

    /// Powers used on a person (or their message): only on someone the actor
    /// [outranks](Role::outranks).
    pub fn acts_on_someone(self) -> bool {
        matches!(
            self,
            Power::DeleteOthersMessages
                | Power::RemoveMember
                | Power::BanMember
                | Power::TimeOut
                | Power::BanFromChannel
        )
    }

    /// Powers used on a person in a voice room, or on their event: on anyone not above the
    /// actor ([`Role::reaches_in_voice`]). Those who have one needn't be staff.
    pub fn acts_on_equals(self) -> bool {
        matches!(
            self,
            Power::MovePeople
                | Power::DisconnectFromVoice
                | Power::MuteInVoice
                | Power::ManageEvents
        )
    }
}

impl Role {
    /// Whether this role has `power` (on someone it outranks, for those that
    /// [act on someone](Power::acts_on_someone)).
    pub fn may(self, power: Power) -> bool {
        use Power::*;
        match self {
            Role::Owner => true,
            Role::Admin => power != ManageRoles,
            Role::Moderator => matches!(
                power,
                DeleteOthersMessages
                    | RemoveMember
                    | BanMember
                    | WorkReports
                    | ReadAudit
                    | TimeOut
                    | SetSlowMode
                    | Lockdown
                    | MovePeople
                    | DisconnectFromVoice
                    | MuteInVoice
                    | EndRooms
                    | ManageEvents
                    | BanFromChannel
            ),
            Role::Member | Role::Unknown => false,
        }
    }

    /// Whether this role may act on someone holding `target` (`None`: not a member,
    /// such as someone who left or was never in): strictly above them. A moderator acts
    /// on members only, never on another moderator.
    pub fn outranks(self, target: Option<Role>) -> bool {
        self.level().outranks(target.map(Role::level))
    }

    /// Whether this role may move, disconnect or mute someone holding `target` in a
    /// voice room (`None`: not a member any more): anyone not above it, or moderators
    /// couldn't sort out a room of moderators. What's done there is small, seen by all
    /// and easy to take back.
    pub fn reaches_in_voice(self, target: Option<Role>) -> bool {
        self.level().reaches_in_voice(target.map(Role::level))
    }

    /// How high this role alone puts someone. One this build doesn't know is a member's.
    pub fn level(self) -> Level {
        match self {
            Role::Owner => Level::Owner,
            Role::Admin => Level::Admin,
            Role::Moderator => Level::Staff,
            Role::Member | Role::Unknown => Level::Member,
        }
    }

    /// Whether this role may use `power` on someone holding `target`.
    pub fn may_on(self, power: Power, target: Option<Role>) -> bool {
        self.may(power)
            && (!power.acts_on_someone() || self.outranks(target))
            && (!power.acts_on_equals() || self.reaches_in_voice(target))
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
    fn a_moderator_keeps_the_peace_and_manages_nothing() {
        use Power::*;
        for power in [
            DeleteOthersMessages,
            RemoveMember,
            BanMember,
            WorkReports,
            ReadAudit,
            TimeOut,
            SetSlowMode,
            Lockdown,
            MovePeople,
            DisconnectFromVoice,
            MuteInVoice,
            EndRooms,
            ManageEvents,
            BanFromChannel,
        ] {
            assert!(Role::Moderator.may(power), "{power:?}");
        }
        for power in [
            LiftBan,
            ManageChannels,
            ManageSettings,
            ManageRoles,
            ManageInvites,
            ManageApps,
            ManageEmoji,
            ChangeLook,
            ManageWordFilter,
            ManageWebhooks,
        ] {
            assert!(!Role::Moderator.may(power), "{power:?}");
        }
        assert!(!Role::Moderator.manages_channels());
    }

    #[test]
    fn only_the_owner_manages_roles_and_members_and_unknown_roles_have_no_power() {
        for role in ROLES {
            assert_eq!(
                role.may(Power::ManageRoles),
                role == Role::Owner,
                "{role:?}"
            );
        }
        for power in [
            Power::ManageChannels,
            Power::ReadAudit,
            Power::BanMember,
            Power::LiftBan,
            Power::ManageWebhooks,
        ] {
            assert!(!Role::Member.may(power) && !Role::Unknown.may(power));
            assert!(Role::Admin.may(power));
        }
    }

    #[test]
    fn a_moderator_acts_on_members_only() {
        use Role::*;
        let on = |actor: Role, target: Option<Role>| actor.may_on(Power::BanMember, target);
        assert!(on(Moderator, Some(Member)));
        assert!(on(Moderator, None), "someone who already left");
        for target in [Moderator, Admin, Owner] {
            assert!(!on(Moderator, Some(target)), "{target:?}");
        }
        assert!(on(Admin, Some(Moderator)) && !on(Admin, Some(Admin)));
        assert!(on(Owner, Some(Admin)) && !on(Owner, Some(Owner)));
        assert!(!on(Member, Some(Member)) && !on(Member, None));
        assert!(Moderator.may_on(Power::BanFromChannel, Some(Member)));
        assert!(!Moderator.may_on(Power::BanFromChannel, Some(Moderator)));
        // Someone's event is changed by anyone not below them who manages events.
        let events = |target| Moderator.may_on(Power::ManageEvents, Some(target));
        assert!(events(Member) && events(Moderator));
        assert!(!events(Admin) && !events(Owner));
        // An unknown target role counts as a member's.
        assert!(on(Moderator, Some(Unknown)));
        // In voice, someone level with you is fine.
        for power in [
            Power::MovePeople,
            Power::DisconnectFromVoice,
            Power::MuteInVoice,
        ] {
            assert!(Moderator.may_on(power, Some(Moderator)), "{power:?}");
            assert!(Owner.may_on(power, Some(Owner)), "{power:?}");
            assert!(!Moderator.may_on(power, Some(Admin)), "{power:?}");
            assert!(!Member.may_on(power, Some(Member)), "{power:?}: not theirs");
        }
        // Powers that aren't used on someone don't look at the target.
        assert!(Moderator.may_on(Power::WorkReports, Some(Owner)));
    }
}
