//! Profiles (M1 slice 7b): your own name, bio, picture and banner, and others'. The
//! extras (status sentence, local time, colour) are in [`crate::profile_extras`].

use std::path::{Path, PathBuf};
use std::time::Instant;

use yapp_domain::{Bio, DisplayName, ProfileImageId, UserId};
use yapp_protocol::http::{ProfileDto, UpdateProfileRequest, UserDto};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;
use crate::hidden_notes::read_picture;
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

impl Shared {
    /// Keep `people` as the server just listed them (asked at `asked`): some may have changed
    /// their name or picture while this device was away. Everyone is shown from the cache,
    /// so they change everywhere at once.
    pub(crate) async fn learn_people<'a>(
        &self,
        people: impl IntoIterator<Item = &'a UserDto>,
        asked: Instant,
    ) {
        let people = people.into_iter().cloned().collect();
        match self.cache.learn_users(people, asked).await {
            Ok(changed) => {
                for user_id in changed {
                    let _ = self.events.send(ClientEvent::UserChanged { user_id });
                }
            }
            Err(e) => tracing::warn!(error = %e, "storing people failed"),
        }
    }
}

impl ClientHandle {
    /// Someone's profile (yours too), as the server has it now. Needs a connection;
    /// [`Self::remembered_profile`] doesn't.
    pub async fn profile(&self, user: UserId) -> Result<ProfileDto> {
        let asked = Instant::now();
        match self
            .shared
            .api
            .profile(user)
            .await
            .map_err(ClientError::from)
        {
            Ok(profile) => {
                self.shared.keep_profile(&profile, asked).await;
                self.shared.learn_people([&profile.user], asked).await;
                Ok(profile)
            }
            Err(e) => {
                if matches!(e, ClientError::NotFound) {
                    self.shared.forget_people([user]);
                }
                Err(e)
            }
        }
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

    /// Set your picture or banner to the image at `path` (PNG, JPEG, GIF or WebP),
    /// without its hidden notes.
    pub async fn set_profile_image(&self, which: ProfileImage, path: &Path) -> Result<ProfileDto> {
        let bytes = read_picture(path).await?;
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
        let fetch = async { Ok(self.shared.api.download_profile_image(id).await?) };
        let path = self.shared.kept_files.get(path, fetch).await?;
        self.shared.looked.picture_at(path).await
    }

    /// Your change shows here at once, without waiting for the gateway's echo.
    async fn remember(&self, profile: &ProfileDto) -> Result<()> {
        let user_id = profile.user.id;
        self.shared.cache.store_user(profile.user.clone()).await?;
        self.shared.keep_profile(profile, Instant::now()).await;
        self.shared.extras.changed();
        let _ = self
            .shared
            .events
            .send(ClientEvent::UserChanged { user_id });
        Ok(())
    }
}
