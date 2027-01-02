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
//! All of it in one step (`sections.arrange.v1`), or none of it:
//! - `PUT /v1/workspaces/{id}/arrangement` ([`ArrangeRequest`]): `204`. Where every section
//!   and channel you see goes. `conflict` if what you see changed since the list you began
//!   from, and nothing is done: read the list again. Channels you can't see stay beside those
//!   they're beside, and nothing says that there are any. Temporary rooms aren't part of it,
//!   and nothing is deleted by it.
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

/// Body of `PUT /v1/workspaces/{id}/arrangement`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArrangeRequest {
    /// What you began from.
    pub from: ListedOrder,
    /// The channels in no section from now on, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ArrangedChannel>,
    /// The sections from now on, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<ArrangedSection>,
}

/// A workspace's channels and sections as your list has them, temporary rooms left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListedOrder {
    /// Those in no section, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChannelId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SectionDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArrangedSection {
    pub id: SectionId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ArrangedChannel>,
}

/// A channel in its place: `{"id": "…"}`, which leaves room for ones to make.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrangedChannel {
    Id(ChannelId),
}
