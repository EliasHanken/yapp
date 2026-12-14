//! Workspace custom emoji (M1.5 slice 3): each workspace's list, fetched when first
//! asked for and kept until the server says it changed (`emoji.changed`) or the
//! connection is lost; images downloaded once and kept on disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use yapp_domain::{CustomEmojiId, CustomEmojiName, WorkspaceId};
use yapp_protocol::http::CustomEmojiDto;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;
use crate::paths::attachments_dir;

type Result<T> = std::result::Result<T, ClientError>;

/// A workspace's custom emoji, by name.
pub type CustomEmojiList = Arc<Vec<CustomEmojiDto>>;

/// The lists fetched so far.
#[derive(Default)]
pub(crate) struct CustomEmojis {
    lists: Mutex<HashMap<WorkspaceId, CustomEmojiList>>,
}

impl CustomEmojis {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<WorkspaceId, CustomEmojiList>> {
        self.lists.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, workspace: WorkspaceId) -> Option<CustomEmojiList> {
        self.lock().get(&workspace).cloned()
    }

    /// Drop every list (they may have changed unseen); returns the workspaces that had one.
    pub(crate) fn forget_all(&self) -> Vec<WorkspaceId> {
        self.lock().drain().map(|(ws, _)| ws).collect()
    }

    fn forget(&self, workspace: WorkspaceId) {
        self.lock().remove(&workspace);
    }
}

/// `workspace`'s list changed: drop it, and say so.
pub(crate) fn changed(sh: &Shared, workspace: WorkspaceId) {
    sh.custom_emoji.forget(workspace);
    let _ = sh.events.send(ClientEvent::CustomEmojiChanged {
        workspace_id: workspace,
    });
}

impl ClientHandle {
    /// `workspace`'s custom emoji: fetched the first time, then kept until they change.
    pub async fn custom_emoji(&self, workspace: WorkspaceId) -> Result<CustomEmojiList> {
        if let Some(list) = self.shared.custom_emoji.get(workspace) {
            return Ok(list);
        }
        let list = Arc::new(self.shared.api.custom_emoji(workspace).await?);
        self.shared
            .custom_emoji
            .lock()
            .insert(workspace, list.clone());
        Ok(list)
    }

    /// `workspace`'s custom emoji if already fetched, without waiting.
    pub fn cached_custom_emoji(&self, workspace: WorkspaceId) -> Option<CustomEmojiList> {
        self.shared.custom_emoji.get(workspace)
    }

    /// Add the image at `path` (PNG, JPEG, GIF or WebP, at most 256 KiB) to `workspace`
    /// as `:name:`. Owners and admins only.
    pub async fn add_custom_emoji(
        &self,
        workspace: WorkspaceId,
        name: &str,
        path: &Path,
    ) -> Result<CustomEmojiDto> {
        let name =
            CustomEmojiName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
        let bytes = tokio::fs::read(path).await?;
        let added = self
            .shared
            .api
            .add_custom_emoji(workspace, &name, bytes)
            .await?;
        self.refetch(workspace).await;
        Ok(added)
    }

    /// Remove a custom emoji from `workspace`. Owners and admins only.
    pub async fn remove_custom_emoji(
        &self,
        workspace: WorkspaceId,
        id: CustomEmojiId,
    ) -> Result<()> {
        self.shared.api.remove_custom_emoji(workspace, id).await?;
        self.refetch(workspace).await;
        Ok(())
    }

    /// Your change shows here at once, without waiting for the gateway's echo.
    async fn refetch(&self, workspace: WorkspaceId) {
        changed(&self.shared, workspace);
        let _ = self.custom_emoji(workspace).await;
    }

    /// A local copy of a custom emoji's image, downloaded the first time and kept (an
    /// image never changes under its id).
    pub async fn custom_emoji_file(&self, emoji: &CustomEmojiDto) -> Result<PathBuf> {
        let path = attachments_dir(&self.shared.cache_path).join(format!("emoji-{}", emoji.id));
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
        let bytes = self.shared.api.custom_emoji_image(emoji.id).await?;
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let partial = path.with_extension(format!("part-{}", fastrand::u64(..)));
        tokio::fs::write(&partial, &bytes).await?;
        tokio::fs::rename(&partial, &path).await?;
        Ok(path)
    }
}
