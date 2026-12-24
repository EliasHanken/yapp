//! Stickers (M1.5 slice 5): a workspace's or your own. Lists are fetched when asked for
//! (the picker opens rarely, and nothing is pushed when they change); images are kept
//! once downloaded, as an image never changes under its id.

use std::path::{Path, PathBuf};

use yapp_domain::{
    ChannelId, ClientMessageId, MAX_STICKER_BYTES, StickerId, StickerName, WorkspaceId,
};
use yapp_protocol::http::StickerDto;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result, UploadKind};
use crate::paths::attachments_dir;
use crate::picture_notes::read_picture;

/// Whose stickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stickers {
    Workspace(WorkspaceId),
    /// Your own: only you see them, and you can send them anywhere you can post.
    Mine,
}

impl Stickers {
    /// The collection's path on the server.
    fn path(self) -> String {
        match self {
            Stickers::Workspace(ws) => format!("/v1/workspaces/{ws}/stickers"),
            Stickers::Mine => "/v1/account/stickers".to_owned(),
        }
    }
}

impl ClientHandle {
    /// The stickers in `collection`, oldest first.
    pub async fn stickers(&self, collection: Stickers) -> Result<Vec<StickerDto>> {
        Ok(self.shared.api.stickers(&collection.path()).await?)
    }

    /// Add the image at `path` (PNG, JPEG, GIF or WebP, at most 512 KiB) to `collection`
    /// as `name`. A workspace's are added by its owner and admins.
    pub async fn add_sticker(
        &self,
        collection: Stickers,
        name: &str,
        path: &Path,
    ) -> Result<StickerDto> {
        let name = StickerName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
        let too_large = || ClientError::FileTooLarge {
            what: UploadKind::Sticker,
            max_bytes: Some(MAX_STICKER_BYTES),
        };
        // Refused here, so a picked image that's too big says so at once and costs no
        // upload.
        if tokio::fs::metadata(path).await?.len() > MAX_STICKER_BYTES {
            return Err(too_large());
        }
        let bytes = read_picture(path).await?;
        match self
            .shared
            .api
            .add_sticker(&collection.path(), &name, bytes)
            .await
            .map_err(ClientError::from)
        {
            Err(ClientError::FileTooLarge { .. }) => Err(too_large()),
            other => other,
        }
    }

    /// Remove a sticker from `collection`; ones already sent stay.
    pub async fn remove_sticker(&self, collection: Stickers, id: StickerId) -> Result<()> {
        Ok(self
            .shared
            .api
            .remove_sticker(&collection.path(), id)
            .await?)
    }

    /// A local copy of a sticker's image, downloaded the first time and kept.
    pub async fn sticker_file(&self, sticker: &StickerDto) -> Result<PathBuf> {
        let path = attachments_dir(&self.shared.cache_path).join(format!("sticker-{}", sticker.id));
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
        let bytes = self.shared.api.sticker_image(sticker.id).await?;
        self.shared.kept_files.write(&path, bytes).await?;
        Ok(path)
    }

    /// Send `sticker` in `channel`. Needs a connection, to make it an attachment there;
    /// then it is queued and delivered like any message.
    pub async fn send_sticker(
        &self,
        channel: ChannelId,
        sticker: &StickerDto,
    ) -> Result<ClientMessageId> {
        let file = self.shared.api.attach_sticker(channel, sticker.id).await?;
        self.send_message_with(channel, "", vec![file]).await
    }
}
