//! Custom roles (`roles.v1`, docs/plans/2026-12-22-roles-and-permissions.md). A role is a
//! name, a look and what it turns on ([`Switch`]). It only ever adds: what someone may do is all
//! their roles together ([`crate::http::WorkspaceDto::standing`]).
//!
//! - `GET /v1/workspaces/{id}/roles` ([`ListRolesResponse`]): for members. What a role
//!   turns on is said only to staff.
//! - `POST /v1/workspaces/{id}/roles` ([`CreateRoleRequest`]): `201` with the [`RoleDto`];
//!   `name_taken`, or `conflict` when the workspace has as many as it may.
//! - `PATCH /v1/workspaces/{id}/roles/{role}` ([`EditRoleRequest`]): `204`.
//! - `DELETE /v1/workspaces/{id}/roles/{role}`: `204`; whoever had it loses it.
//! - `PUT /v1/workspaces/{id}/members/{user}/roles/{role}`: `204`; give someone a role.
//! - `DELETE /v1/workspaces/{id}/members/{user}/roles/{role}` ([`RolesWentResponse`]): take
//!   it from them.
//!
//! All but the first need [`Switch::ManageRoles`], and are `forbidden` for a role that
//! turns on something you don't have, and on someone who isn't below you (yourself aside).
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
use yapp_domain::{Known, Level, ProfileColour, RoleIcon, RoleId, Switch};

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
    /// What it turns on. Only to staff: missing for everyone else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switches: Option<Vec<Switch>>,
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
