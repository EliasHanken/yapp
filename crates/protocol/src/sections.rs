//! Channels in sections (`sections.v1`, docs/plans/2026-12-22-channel-sections.md): named
//! groups of a workspace's channels, in an order those who manage channels choose.
//!
//! A person is told of sections in their workspace list: [`WorkspaceDto::sections`], each
//! with the channels of it that *they* can see, in order. Channels in no section come
//! before the first one; [`WorkspaceDto::channels`] is in the order shown, sections and
//! all, so an app without `sections.v1` shows the same channels as one flat list.
//!
//! A section with no channel you can see isn't listed, except to those who manage
//! channels: they see every section, also one that is empty, and nothing says whether it
//! holds channels they can't see. No answer to a request here says so either.
//!
//! All of these need the right to manage channels:
//! - `POST /v1/workspaces/{id}/sections` ([`SectionNameRequest`]) makes one, last, and
//!   answers it ([`SectionDto`]). At most [`MAX_SECTIONS`].
//! - `PUT /v1/sections/{id}/name` ([`SectionNameRequest`]): `204`.
//! - `PUT /v1/sections/{id}/place` ([`PlaceSectionRequest`]): `204`. Moves it.
//! - `DELETE /v1/sections/{id}`: `204`. Its channels stay, after those in no section.
//! - `PUT /v1/channels/{id}/place` ([`PlaceChannelRequest`]): `204`. Moves a channel, within
//!   its section or to another. `not_found` for a channel, a section or a `before` that
//!   isn't there or that you can't see; `invalid_request` for a temporary room, which has
//!   no place to choose, and for a conversation.
//!
//! Apps hear of a change as of any to what they list: `directory.changed`, sent only to
//! those who can see what changed: a section to those it's listed to, a channel's move to
//! those who can read it, also when it was there already.
//!
//! What each person does with sections (folding them, "Quiet") is their app's own business:
//! the server isn't told.
//!
//! [`WorkspaceDto::sections`]: crate::http::WorkspaceDto::sections
//! [`WorkspaceDto::channels`]: crate::http::WorkspaceDto::channels

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, SectionId};

/// The most sections a workspace may have.
pub const MAX_SECTIONS: usize = 50;

/// A section as its viewer sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionDto {
    pub id: SectionId,
    pub name: String,
    /// The channels in it that you can see, in order.
    #[serde(default)]
    pub channels: Vec<ChannelId>,
}

/// Body of `POST /v1/workspaces/{id}/sections` and `PUT /v1/sections/{id}/name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionNameRequest {
    /// 1 to [`yapp_domain::MAX_SECTION_NAME_CHARS`] characters, one line.
    pub name: String,
}

/// Body of `PUT /v1/sections/{id}/place`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceSectionRequest {
    /// The section it goes right before; left out, it goes last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<SectionId>,
}

/// Body of `PUT /v1/channels/{id}/place`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceChannelRequest {
    /// The section it goes to; left out, it goes to no section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<SectionId>,
    /// The channel there that it goes right before; left out, it goes last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<ChannelId>,
}
