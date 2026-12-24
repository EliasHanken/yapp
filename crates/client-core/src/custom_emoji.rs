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
use crate::picture_notes::read_picture;

type Result<T> = std::result::Result<T, ClientError>;

/// A workspace's custom emoji, by name.
pub type CustomEmojiList = Arc<Vec<CustomEmojiDto>>;

/// The lists fetched so far.
#[derive(Default)]
pub(crate) struct CustomEmojis {
    inner: Mutex<Lists>,
}

#[derive(Default)]
struct Lists {
    by_workspace: HashMap<WorkspaceId, CustomEmojiList>,
    /// Bumped whenever lists are dropped: a fetch begun before then is out of date.
    generation: u64,
}

impl CustomEmojis {
    fn lock(&self) -> std::sync::MutexGuard<'_, Lists> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, workspace: WorkspaceId) -> Option<CustomEmojiList> {
        self.lock().by_workspace.get(&workspace).cloned()
    }

    /// The generation to hand back to [`CustomEmojis::keep`] with what a fetch returns.
    fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Keep `list`, fetched since `generation`, unless lists were dropped meanwhile.
    fn keep(&self, workspace: WorkspaceId, generation: u64, list: CustomEmojiList) {
        let mut lists = self.lock();
        if lists.generation == generation {
            lists.by_workspace.insert(workspace, list);
        }
    }

    /// Drop every list (they may have changed unseen); returns the workspaces that had one.
    pub(crate) fn forget_all(&self) -> Vec<WorkspaceId> {
        let mut lists = self.lock();
        lists.generation += 1;
        lists.by_workspace.drain().map(|(ws, _)| ws).collect()
    }

    fn forget(&self, workspace: WorkspaceId) {
        let mut lists = self.lock();
        lists.generation += 1;
        lists.by_workspace.remove(&workspace);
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
        let generation = self.shared.custom_emoji.generation();
        let list = Arc::new(self.shared.api.custom_emoji(workspace).await?);
        self.shared
            .custom_emoji
            .keep(workspace, generation, list.clone());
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
        let bytes = read_picture(path).await?;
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

    /// Your change shows here at once, without waiting for the gateway's echo. The echo
    /// may land while this fetch is out and set it aside as out of date, so fetch again
    /// (a few times at most) until a list is held.
    async fn refetch(&self, workspace: WorkspaceId) {
        changed(&self.shared, workspace);
        for _ in 0..3 {
            if self.custom_emoji(workspace).await.is_err()
                || self.shared.custom_emoji.get(workspace).is_some()
            {
                return;
            }
        }
    }

    /// A local copy of a custom emoji's image, downloaded the first time and kept (an
    /// image never changes under its id).
    pub async fn custom_emoji_file(&self, emoji: &CustomEmojiDto) -> Result<PathBuf> {
        let path = attachments_dir(&self.shared.cache_path).join(format!("emoji-{}", emoji.id));
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
        let bytes = self.shared.api.custom_emoji_image(emoji.id).await?;
        self.shared.kept_files.write(&path, bytes).await?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_fetched_before_a_change_is_not_kept() {
        let store = CustomEmojis::default();
        let ws = WorkspaceId::new();
        let started = store.generation();
        store.forget(ws); // emoji.changed while the fetch was out
        store.keep(ws, started, Arc::new(Vec::new()));
        assert!(store.get(ws).is_none(), "out of date");

        let started = store.generation();
        store.keep(ws, started, Arc::new(Vec::new()));
        assert!(store.get(ws).is_some());
        store.forget_all();
        assert!(store.get(ws).is_none());
    }
}
