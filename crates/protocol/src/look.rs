//! How a workspace looks (`look.v1`, docs/plans/2026-12-23-community-look.md): its icon and
//! banner, chosen by those with [`yapp_domain::Switch::ChangeLook`].
//!
//! Everyone in a workspace is told in their workspace list: [`WorkspaceDto::look`], left out
//! while nobody has chosen anything. An app then makes the icon up from the workspace's id
//! and name, as it does for each part of a [`LookDto`] that says nothing. Apps hear of a
//! change as of any to that list: `directory.changed`.
//!
//! For those who may change it, anyone else `forbidden`:
//! - `GET /v1/workspaces/{id}/look` answers [`LookPageDto`].
//! - `PUT /v1/workspaces/{id}/look` ([`SetLookRequest`]) answers [`LookPageDto`]. `conflict`
//!   when someone changed it since the version you saw.
//! - `POST /v1/workspaces/{id}/look/put-back` ([`PutLookBackRequest`]) answers
//!   [`LookPageDto`]: the look before this one is the look again, and this one the one
//!   before. `not_found` when there is none, or it's older than
//!   [`yapp_domain::LAST_LOOK_DAYS`] days.
//! - `POST /v1/workspaces/{id}/look/icon-picture` and `…/banner-picture`, with a PNG, JPEG,
//!   GIF or WebP as the body, answers [`LookPictureDto`], for a look to name within the hour.
//!   One still picture of exactly [`ICON_SIDE`]² pixels and at most [`MAX_ICON_BYTES`], or
//!   [`BANNER_WIDTH`] × [`BANNER_HEIGHT`] and at most [`MAX_BANNER_BYTES`]; hidden notes
//!   are taken out.
//!
//! Changes are limited for each person in a workspace: `rate_limited` past
//! [`MAX_LOOK_CHANGES_PER_HOUR`]. A look the server's admins took away ([`crate::reports`]),
//! or a name they chose, can't be changed until one of them allows it again with
//! `DELETE /v1/admin/workspaces/{id}/look-lock` (`204`): `forbidden`, and
//! [`LookPageDto::locked`] says so.
//!
//! `GET /v1/look-pictures/{id}` answers a picture, for the workspace's members, and for the
//! server's admins while a report about its look is open.
//!
//! `PUT /v1/workspaces/{id}/name` ([`RenameWorkspaceRequest`]): `204`. Needs
//! [`yapp_domain::Switch::ManageWorkspace`]; at most [`MAX_NEW_NAMES_PER_DAY`] a day.
//!
//! [`WorkspaceDto::look`]: crate::http::WorkspaceDto::look
//! [`ICON_SIDE`]: yapp_domain::ICON_SIDE
//! [`MAX_ICON_BYTES`]: yapp_domain::MAX_ICON_BYTES
//! [`BANNER_WIDTH`]: yapp_domain::BANNER_WIDTH
//! [`BANNER_HEIGHT`]: yapp_domain::BANNER_HEIGHT
//! [`MAX_BANNER_BYTES`]: yapp_domain::MAX_BANNER_BYTES
//! [`MAX_LOOK_CHANGES_PER_HOUR`]: yapp_domain::MAX_LOOK_CHANGES_PER_HOUR
//! [`MAX_NEW_NAMES_PER_DAY`]: yapp_domain::MAX_NEW_NAMES_PER_DAY

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{IconShape, Known, LookPictureId, ProfileColour};

use crate::http::UserDto;

/// What's on a workspace's icon.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IconDto {
    /// Letters from its name, over the shape.
    #[default]
    Name,
    /// Letters someone chose ([`yapp_domain::IconLetters`]), over the shape.
    Letters {
        letters: String,
    },
    /// One standard emoji ([`yapp_domain::IconEmoji`]) on the colour.
    Emoji {
        emoji: String,
    },
    Picture {
        picture: LookPictureId,
    },
    /// A kind a newer server knows: drawn as [`IconDto::Name`].
    #[serde(other)]
    Unknown,
}

/// What's under a workspace's name in the channel list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BannerDto {
    #[default]
    None,
    /// Made from the icon's colour and shape, without a file.
    Drawn,
    Picture {
        picture: LookPictureId,
    },
    /// A kind a newer server knows: shown as [`BannerDto::None`].
    #[serde(other)]
    Unknown,
}

/// A workspace's look. What's left out is made up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<ProfileColour>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<IconShape>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub icon: IconDto,
    #[serde(default, skip_serializing_if = "is_default")]
    pub banner: BannerDto,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl LookDto {
    /// Whether nobody chose anything: all of it is made up.
    pub fn is_made_up(&self) -> bool {
        is_default(self)
    }

    /// The pictures it shows.
    pub fn pictures(&self) -> impl Iterator<Item = LookPictureId> + use<> {
        let icon = match self.icon {
            IconDto::Picture { picture } => Some(picture),
            _ => None,
        };
        let banner = match self.banner {
            BannerDto::Picture { picture } => Some(picture),
            _ => None,
        };
        icon.into_iter().chain(banner)
    }
}

impl Known for LookDto {
    fn is_known(&self) -> bool {
        self.colour.is_none_or(|colour| colour.is_known())
            && self.shape.is_none_or(|shape| shape.is_known())
            && self.icon != IconDto::Unknown
            && self.banner != BannerDto::Unknown
    }
}

/// A workspace's look for someone who may change it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookPageDto {
    pub look: LookDto,
    /// Goes up with every change; 0 until the first.
    pub version: u32,
    /// Who changed it last; left out if nobody did, or their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<UserDto>,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub changed_at: Option<OffsetDateTime>,
    /// The look before this one, while it can be put back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastLookDto>,
    /// The server's admins took its look away, and nobody here can change it now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// The same for the name, which the server's admins chose.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub name_locked: bool,
}

/// The look before this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastLookDto {
    pub look: LookDto,
    /// When it's gone for good.
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
}

/// Body of `PUT /v1/workspaces/{id}/look`: all of the new look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetLookRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub look: LookDto,
    /// The version it was changed from ([`LookPageDto::version`]).
    pub version: u32,
}

/// Body of `POST /v1/workspaces/{id}/look/put-back`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutLookBackRequest {
    /// The version you saw.
    pub version: u32,
}

/// A picture that was sent for a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookPictureDto {
    pub id: LookPictureId,
}

/// Body of `PUT /v1/workspaces/{id}/name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameWorkspaceRequest {
    /// By the rules of a new workspace's name ([`yapp_domain::WorkspaceName`]).
    pub name: String,
}
