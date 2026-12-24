//! A workspace's welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md,
//! `welcome.v1`): its description, its rules and the channels it suggests.
//!
//! - `GET /v1/workspaces/{id}/welcome` ([`WelcomeDto`]): any member.
//! - `PUT /v1/workspaces/{id}/welcome` ([`SetWelcomeRequest`]): `204`; owners and admins.
//!   A change to the rules is a new version, which everyone else agrees to again; their
//!   apps hear `directory.changed` and read `rules_pending` in the workspace list.
//! - `POST /v1/workspaces/{id}/welcome/accept` ([`AcceptRulesRequest`]): `204`;
//!   `conflict` when the version isn't the current one (the rules changed while you read).
//!
//! - `POST /v1/workspaces/{id}/welcome/seen` (`welcome.v2`, no body): `204`; you saw it, so
//!   it doesn't open by itself again on any of your devices.
//!
//! While rules wait for someone, posting, editing, reacting, voting, app commands and
//! speaking in that workspace answer `rules_not_accepted`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::ChannelId;

/// A workspace's welcome page, as its reader sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WelcomeDto {
    /// Plain text; may be empty.
    #[serde(default)]
    pub description: String,
    /// Plain text, one paragraph per line; empty is no rules.
    #[serde(default)]
    pub rules: String,
    /// Goes up by one each time the rules change; 0 is never had any.
    #[serde(default)]
    pub rules_version: u32,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub rules_changed_at: Option<OffsetDateTime>,
    /// The version you agreed to; 0 is none.
    #[serde(default)]
    pub accepted_version: u32,
    /// You need to agree before you post: there are rules, you haven't agreed to these,
    /// and your role doesn't write them.
    #[serde(default)]
    pub must_accept: bool,
    /// Where to start, in order: public channels you can read.
    #[serde(default)]
    pub suggested: Vec<SuggestedChannelDto>,
}

/// A channel the welcome page suggests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedChannelDto {
    pub channel_id: ChannelId,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic: String,
    /// What to do there first ([`yapp_domain::ToDo`]); empty is nothing in particular
    /// (`welcome.v2`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to_do: String,
    /// You've written there. Nobody else is told (`welcome.v2`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// Body of `PUT /v1/workspaces/{id}/welcome`: replaces all of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetWelcomeRequest {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub rules: String,
    /// At most [`yapp_domain::MAX_SUGGESTED_CHANNELS`] public channels of the workspace.
    #[serde(default)]
    pub suggested: Vec<ChannelId>,
    /// What to do in those, each a [`yapp_domain::ToDo`]. Left out, as by an app from before
    /// `welcome.v2`, what's written about them stays. Send it only to a server with that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_do: Option<BTreeMap<ChannelId, String>>,
}

/// Body of `POST /v1/workspaces/{id}/welcome/accept`: the version you read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptRulesRequest {
    pub rules_version: u32,
}
