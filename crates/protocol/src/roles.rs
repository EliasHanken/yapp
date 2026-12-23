//! Custom roles (`roles.v1`, docs/plans/2026-12-22-roles-and-permissions.md). A role is a
//! name, a look and what it turns on ([`Switch`]). It only ever adds: what someone may do is all
//! their roles together ([`crate::http::WorkspaceDto::standing`]).
//!
//! - `GET /v1/workspaces/{id}/roles` ([`ListRolesResponse`]): for members. What a role
//!   turns on is said only to staff.
//! - `POST /v1/workspaces/{id}/roles` ([`CreateRoleRequest`]): `201` with the [`RoleDto`];
//!   `name_taken`, or `conflict` when the workspace has as many as it may.
//! - `PATCH /v1/workspaces/{id}/roles/{role}` ([`EditRoleRequest`]): `204`; `conflict` when
//!   someone else changed it since the version you say you started from.
//! - `DELETE /v1/workspaces/{id}/roles/{role}`: `204`; whoever had it loses it.
//! - `PUT /v1/workspaces/{id}/members/{user}/roles/{role}`: `204`; give someone a role.
//! - `DELETE /v1/workspaces/{id}/members/{user}/roles/{role}` ([`RolesWentResponse`]): take
//!   it from them.
//!
//! All but the first need [`Switch::ManageRoles`], and are `forbidden` for a role that
//! turns on something you don't have, and on someone who isn't below you (yourself aside).
//! What you gave stays yours to change and take, also from someone it made level with you.
//! Only an admin or the owner turns more on in a role you have from someone else, or you'd
//! give yourself more than they did.
//! They count against the limit `roles`. The built-in roles are given as before
//! (`PUT …/members/{user}/role`), by admins and the owner. To apps with `roles.v1` that
//! answers `200` with a [`RolesWentResponse`].
//!
//! Losing takes along what would undo it. Someone given a lower built-in role loses every
//! custom role that turns something on. Someone who may no longer manage roles, or only by
//! a role they gave themselves, loses every role they gave themselves.
//!
//! A person whose roles changed hears it as any change to their workspaces:
//! `directory.changed`.

use serde::{Deserialize, Serialize};
use yapp_domain::{
    Known, Level, ProfileColour, Role, RoleIcon, RoleId, Standing, Switch, Switches,
};

use crate::http::{MemberDto, WorkspaceDto};

/// One of the roles every workspace has. The owner's isn't listed: it turns on everything
/// and is nobody's to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltInRole {
    /// What every member has: everyday switches only.
    Everyone,
    Moderator,
    /// Its switches never change.
    Admin,
    /// One a newer server knows.
    #[serde(other)]
    Unknown,
}

impl Known for BuiltInRole {
    fn is_known(&self) -> bool {
        !matches!(self, BuiltInRole::Unknown)
    }
}

/// A workspace's role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleDto {
    pub id: RoleId,
    /// Which built-in role it is; missing for a custom one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_in: Option<BuiltInRole>,
    pub name: String,
    pub icon: RoleIcon,
    /// Missing is none, and `Unknown` one a newer server knows, drawn as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<ProfileColour>,
    /// Whether everyone may mention it; those who manage roles always may. Mentioning a
    /// role comes with a feature of its own (roles slice 9c): until then it's only kept.
    pub mentionable: bool,
    /// Goes up with every change to it, for [`EditRoleRequest::from`].
    pub version: i32,
    /// What it turns on. Only to staff: missing for everyone else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switches: Option<Vec<Switch>>,
    /// It lets its holders into a private channel you can't read, so you can't give it
    /// (`channel.access.v1`). Only to those who manage roles. The channels you do read say so
    /// themselves ([`ChannelDto::access`](crate::http::ChannelDto::access)).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opens_unseen: bool,
}

/// `GET /v1/workspaces/{id}/roles`: the built-in ones first, then the others by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRolesResponse {
    pub roles: Vec<RoleDto>,
}

/// Body of `POST /v1/workspaces/{id}/roles`. One that turns nothing on is fine: a group,
/// for channels to list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRoleRequest {
    /// 1 to 32 characters on one line. `name_taken` also for one that would be mentioned as
    /// another is: "Raid team" and "raid-team".
    pub name: String,
    #[serde(default, deserialize_with = "crate::strict::known")]
    pub icon: RoleIcon,
    #[serde(
        default,
        deserialize_with = "crate::strict::some_known",
        skip_serializing_if = "Option::is_none"
    )]
    pub colour: Option<ProfileColour>,
    /// Missing: it may be.
    #[serde(default = "yes")]
    pub mentionable: bool,
    #[serde(default, deserialize_with = "crate::strict::known_all")]
    pub switches: Vec<Switch>,
}

fn yes() -> bool {
    true
}

/// Body of `PATCH /v1/workspaces/{id}/roles/{role}`: what's missing stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditRoleRequest {
    /// The [`RoleDto::version`] you're changing. If it's another by now the answer is
    /// `conflict` and nothing changes: [`Self::switches`] is all of them, so an older list
    /// would undo what someone else did meanwhile. Missing: changed whatever it is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<i32>,
    /// Not a built-in role's: those keep their names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::strict::some_known"
    )]
    pub icon: Option<RoleIcon>,
    /// `null` goes back to none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::profile::nullable::known"
    )]
    pub colour: Option<Option<ProfileColour>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mentionable: Option<bool>,
    /// All it turns on from now on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::strict::some_known_all"
    )]
    pub switches: Option<Vec<Switch>>,
}

/// The custom roles that went from someone along with what was changed, the one asked for not
/// among them. Whoever may can give one back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolesWentResponse {
    #[serde(default)]
    pub went: Vec<WentRoleDto>,
    /// Those they gave themselves that still let them do some of what the one you took from
    /// them did: take these too if they shouldn't.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub still: Vec<StillRoleDto>,
}

/// A role that still turns on what another one did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StillRoleDto {
    pub id: RoleId,
    pub name: String,
    /// What of the other's it turns on.
    pub switches: Vec<Switch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WentRoleDto {
    pub id: RoleId,
    pub name: String,
}

/// Where you stand in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingDto {
    /// How high: you act on those below you.
    pub level: Level,
    /// All your roles turn on, and what everyone has.
    #[serde(default)]
    pub switches: Vec<Switch>,
    /// The custom roles you hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleId>,
}

/// Your standing in a workspace where your built-in role is `role`, going by what the
/// server `said`; one without `roles.v1` says nothing, and your role is all there is.
pub fn standing(role: Role, said: Option<&StandingDto>) -> Standing {
    match said {
        Some(s) => Standing::said(role, s.level, Switches::of(&s.switches)),
        None => Standing::before_roles(role),
    }
}

impl WorkspaceDto {
    /// Where you stand in it: what every button that needs a role asks.
    pub fn my_standing(&self) -> Standing {
        standing(self.role, self.standing.as_ref())
    }
}

impl MemberDto {
    /// How high they stand, as far as you may know: `level` is only told to staff, and an
    /// older server has only the built-in roles.
    pub fn stands_at(&self) -> Level {
        self.level.unwrap_or_else(|| self.role.level())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::Power;

    #[test]
    fn a_standing_from_the_server_wins_and_without_one_the_role_says() {
        let said = StandingDto {
            level: Level::Staff,
            switches: vec![Switch::TimeOut, Switch::MovePeople],
            roles: Vec::new(),
        };
        let helper = standing(Role::Member, Some(&said));
        assert!(helper.may(Power::TimeOut) && helper.may(Power::MovePeople));
        assert!(!helper.may(Power::BanMember));
        assert_eq!(helper.level(), Level::Staff);
        assert_eq!(
            standing(Role::Admin, None),
            Standing::before_roles(Role::Admin)
        );
    }
}
