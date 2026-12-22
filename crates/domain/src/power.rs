//! What each workspace role may do (beta slice 5a, docs/plans/2026-12-17-beta-slice5.md):
//! one table, [`Role::may`], that every check reads, and who may act on whom,
//! [`Role::outranks`].
//!
//! Who grants a role matters as much as what it may do: only the owner sets roles
//! ([`Power::ManageRoles`]), the owner is whoever made the workspace, and joining makes
//! a member. So a moderator's powers reach only as far as the owner's trust, and only
//! inside that one workspace: nothing here is trusted by the instance.

use crate::Role;

/// Something a role may do in a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Power {
    /// Create channels and manage who is in private ones.
    ManageChannels,
    /// The workspace's own settings.
    ManageSettings,
    /// Make someone an admin, a moderator or a member.
    ManageRoles,
    /// Join links (not sign-up links: those are the owner's, `invites.rs`).
    ManageInvites,
    /// Install, upgrade and remove apps.
    ManageApps,
    /// Custom emoji and stickers.
    ManageEmoji,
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
    /// End someone else's temporary voice room, and make one where only moderators may
    /// ([`crate::RoomMakers`], docs/plans/2026-12-22-temporary-rooms.md).
    EndRooms,
}

impl Power {
    /// Powers used on a person (or their message): only on someone the actor
    /// [outranks](Role::outranks).
    pub fn acts_on_someone(self) -> bool {
        matches!(
            self,
            Power::DeleteOthersMessages | Power::RemoveMember | Power::BanMember | Power::TimeOut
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
                    | EndRooms
            ),
            Role::Member | Role::Unknown => false,
        }
    }

    /// Whether this role may act on someone holding `target` (`None`: not a member,
    /// such as someone who left or was never in): strictly above them. A moderator acts
    /// on members only, never on another moderator.
    pub fn outranks(self, target: Option<Role>) -> bool {
        let rank = |r: Role| match r {
            Role::Owner => 3,
            Role::Admin => 2,
            Role::Moderator => 1,
            Role::Member | Role::Unknown => 0,
        };
        target.is_none_or(|t| rank(self) > rank(t)) && rank(self) > 0
    }

    /// Whether this role may use `power` on someone holding `target`.
    pub fn may_on(self, power: Power, target: Option<Role>) -> bool {
        self.may(power) && (!power.acts_on_someone() || self.outranks(target))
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
            EndRooms,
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
        // An unknown target role counts as a member's.
        assert!(on(Moderator, Some(Unknown)));
        // Powers that aren't used on someone don't look at the target.
        assert!(Moderator.may_on(Power::WorkReports, Some(Owner)));
    }
}
