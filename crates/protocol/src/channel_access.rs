//! Who can see and use a channel (feature `channel.access.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md, slice 7).
//!
//! - `GET /v1/channels/{id}/access` ([`ChannelAccessResponse`]): for those who manage
//!   channels, of one they can read.
//! - `PUT /v1/channels/{id}/access` ([`SetChannelAccessRequest`]): `200` with what holds
//!   then. `conflict` when someone else changed it since the version you say you started
//!   from, when you'd no longer see the channel yourself, when someone above you wouldn't
//!   (the message says who), and when it can't be opened to everyone (any more). It counts
//!   against the limit `roles`.
//!
//! A channel is seen by everyone in its workspace (`public`), or only by the people added to
//! it and the roles listed (`private`). Someone who doesn't see it is answered as for an
//! unknown channel everywhere.
//!
//! Someone who sees it may do all of [`ChannelUse`], but for what's *limited*: that's only
//! for the roles listed for it, the owner and admins. Others are answered `forbidden`. They
//! can still read, react, vote, press an app's buttons and delete their own messages.
//!
//! People are added and removed one at a time, as before
//! (`PUT` and `DELETE /v1/channels/{id}/members/{user}`). Taking out someone who sees it by a
//! role is a `conflict`: take the role. If they were added by name too, that's gone all the
//! same, and the message says so. Also a `conflict`: taking out someone above you, and adding
//! yourself, unless you manage channels.
//!
//! Giving someone a role that lets them into a private channel is for those who can read that
//! channel; others are answered `conflict`.
//!
//! Every app is told in its own list who sees a channel by a role and what's limited there
//! ([`ChannelDto::access`](crate::http::ChannelDto::access)), and hears of changes as of any
//! to its workspaces: `directory.changed`.

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelUse, Known, RoleId, UserId};

use crate::http::UserDto;

/// What roles have to do with a channel, as everyone who sees it is told. Empty for one
/// where nothing is limited and no role lets anyone in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAccessDto {
    /// The roles whose holders see this private channel, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened_by: Vec<NamedRoleDto>,
    /// What only some may do here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<LimitDto>,
}

impl ChannelAccessDto {
    pub fn is_open(&self) -> bool {
        self.opened_by.is_empty() && self.limits.is_empty()
    }

    /// Whether you may do `what` here, as far as roles go: a time-out or a lockdown is said
    /// elsewhere. What your app doesn't know the server decides.
    pub fn may(&self, what: ChannelUse) -> bool {
        let held = |what| self.limits.iter().any(|l| l.what == what && !l.you_may);
        !held(what) && !what.needs().is_some_and(held)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedRoleDto {
    pub id: RoleId,
    pub name: String,
}

/// Something only some may do in a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitDto {
    pub what: ChannelUse,
    /// The roles that may, by name; besides them the owner and admins. None is only those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<NamedRoleDto>,
    /// Whether one of them is yours, or you're an admin or the owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub you_may: bool,
}

/// Answer of `GET` and `PUT /v1/channels/{id}/access`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAccessResponse {
    /// Goes up with every change to it, for [`SetChannelAccessRequest::from`].
    pub version: i32,
    /// Everyone in the workspace sees it.
    pub everyone: bool,
    /// The roles that see it, when not everyone does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleId>,
    /// The people added by name, when not everyone sees it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<UserDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<LimitedTo>,
    /// It was closed and nothing happened in it since, so it may be opened to everyone again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_open: bool,
}

/// Only these roles may do `what`, besides the owner and admins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitedTo {
    pub what: ChannelUse,
    #[serde(default)]
    pub roles: Vec<RoleId>,
}

impl Known for LimitedTo {
    fn is_known(&self) -> bool {
        self.what.is_known()
    }
}

/// Body of `PUT /v1/channels/{id}/access`: all of it, but for the people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetChannelAccessRequest {
    /// The [`ChannelAccessResponse::version`] you're changing.
    pub from: i32,
    /// Whether everyone in the workspace sees it.
    pub everyone: bool,
    /// The roles that see it. None when everyone does. Not Everyone's own role: that would be
    /// a public channel that looks private.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleId>,
    /// People to add by name in the same step, for a channel that's being closed. Whoever
    /// closes it is added too, and so are the bots of its webhooks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add: Vec<UserId>,
    /// What's limited from now on; what isn't here is open to everyone who sees it.
    #[serde(
        default,
        deserialize_with = "crate::strict::known_all",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub limits: Vec<LimitedTo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_needs_something_limited_is_limited_too() {
        let limit = |what, you_may| LimitDto {
            what,
            roles: Vec::new(),
            you_may,
        };
        let access = ChannelAccessDto {
            limits: vec![
                limit(ChannelUse::Post, false),
                limit(ChannelUse::Join, true),
            ],
            ..ChannelAccessDto::default()
        };
        assert!(!access.may(ChannelUse::Post) && !access.may(ChannelUse::Commands));
        assert!(access.may(ChannelUse::Join) && access.may(ChannelUse::Speak));
        assert!(ChannelAccessDto::default().may(ChannelUse::Post));
    }

    #[test]
    fn a_use_the_server_doesnt_know_isnt_asked_of_it() {
        let ask = |what: &str| {
            let body = format!(
                r#"{{"from":1,"everyone":true,"limits":[{{"what":"{what}","roles":[]}}]}}"#
            );
            serde_json::from_str::<SetChannelAccessRequest>(&body).is_ok()
        };
        assert!(ask("post") && !ask("whisper"));
    }
}
