//! Profiles (M1 slice 7b): your own name, bio, picture and banner, and others'. The
//! extras (status sentence, local time, colour) are in [`crate::profile_extras`].

use std::path::{Path, PathBuf};

use yapp_domain::{Bio, DisplayName, ProfileImageId, UserId};
use yapp_protocol::http::{ProfileDto, UpdateProfileRequest};

use crate::client::{ClientEvent, ClientHandle};
use crate::error::ClientError;
use crate::paths::attachments_dir;

type Result<T> = std::result::Result<T, ClientError>;

/// The two images a profile has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileImage {
    Avatar,
    Banner,
}

impl ProfileImage {
    fn path_segment(self) -> &'static str {
        match self {
            ProfileImage::Avatar => "avatar",
            ProfileImage::Banner => "banner",
        }
    }
}

impl ClientHandle {
    /// Someone's profile (yours too). Needs a connection.
    pub async fn profile(&self, user: UserId) -> Result<ProfileDto> {
        Ok(self.shared.api.profile(user).await?)
    }

    /// The person this device knows by `username` (any case), if any: whom a mention
    /// names.
    pub fn known_user_named(&self, username: &str) -> Option<yapp_protocol::http::UserDto> {
        let id = self.shared.cache.user_id_by_username(username).ok()??;
        self.known_user(id)
    }

    /// Change your display name and/or bio (`None` keeps it). Checked here first.
    pub async fn update_profile(
        &self,
        display_name: Option<&str>,
        bio: Option<&str>,
    ) -> Result<ProfileDto> {
        let invalid = |e: String| ClientError::InvalidProfile(e);
        let display_name = display_name
            .map(DisplayName::parse)
            .transpose()
            .map_err(|e| invalid(e.to_string()))?;
        let bio = bio
            .map(Bio::parse)
            .transpose()
            .map_err(|e| invalid(e.to_string()))?;
        let req = UpdateProfileRequest {
            display_name: display_name.map(|n| n.as_str().to_owned()),
            bio: bio.map(|b| b.as_str().to_owned()),
            ..Default::default()
        };
        let profile = self.shared.api.update_profile(&req).await?;
        self.remember(&profile).await?;
        Ok(profile)
    }

    /// Set your picture or banner to the image at `path` (PNG, JPEG, GIF or WebP).
    pub async fn set_profile_image(&self, which: ProfileImage, path: &Path) -> Result<ProfileDto> {
        let bytes = tokio::fs::read(path).await?;
        let profile = self
            .shared
            .api
            .set_profile_image(which.path_segment(), Some(bytes))
            .await?;
        self.remember(&profile).await?;
        Ok(profile)
    }

    /// Remove your picture or banner.
    pub async fn remove_profile_image(&self, which: ProfileImage) -> Result<ProfileDto> {
        let profile = self
            .shared
            .api
            .set_profile_image(which.path_segment(), None)
            .await?;
        self.remember(&profile).await?;
        Ok(profile)
    }

    /// A local copy of a profile image, downloaded the first time and kept (an image
    /// never changes under its id).
    pub async fn profile_image_file(&self, id: ProfileImageId) -> Result<PathBuf> {
        let path = attachments_dir(&self.shared.cache_path).join(format!("profile-{id}"));
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
        let bytes = self.shared.api.download_profile_image(id).await?;
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let partial = path.with_extension(format!("part-{}", fastrand::u64(..)));
        tokio::fs::write(&partial, &bytes).await?;
        tokio::fs::rename(&partial, &path).await?;
        Ok(path)
    }

    /// Your change shows here at once, without waiting for the gateway's echo.
    async fn remember(&self, profile: &ProfileDto) -> Result<()> {
        let user_id = profile.user.id;
        self.shared.cache.store_user(profile.user.clone()).await?;
        let _ = self
            .shared
            .events
            .send(ClientEvent::UserChanged { user_id });
        Ok(())
    }
}
