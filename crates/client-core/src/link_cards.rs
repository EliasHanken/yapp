//! Link cards from the client (`link_cards.v1`): where they show, showing only the links
//! on a message, asking for a channel's old ones to be looked at again, and a workspace's
//! switch. The server asks GitHub and YouTube, and has the pictures; this app never asks
//! them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, LinkPictureId, MessageId, WorkspaceId};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::link_cards::{LinkCardsChange, SetLinkCardsRequest};

use crate::api::transport;
use crate::cache::{Cache, LOOKED_FOR_EVERY};
use crate::client::ClientHandle;
use crate::engine::Shared;
use crate::error::Result;
use crate::paths::attachments_dir;

/// How long a channel opened again isn't asked about again.
const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(15 * 60);

/// What the files of cards' pictures are called, before their id.
const PICTURE: &str = "link-picture-";

/// Where link cards show, as the server last said.
#[derive(Default)]
pub(crate) struct LinkCards(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// Whether the server has them; until it has said, cards held from before still show.
    server: Option<bool>,
    /// The workspaces that turned them off.
    off: HashSet<WorkspaceId>,
    /// When each channel was last asked about.
    asked: HashMap<ChannelId, Instant>,
}

impl LinkCards {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server said whether it has them, on connecting.
    pub(crate) fn connected(&self, server: bool) {
        self.lock().server = Some(server);
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let off = dir.workspaces.iter().filter(|w| w.link_cards_off);
        self.lock().off = off.map(|w| w.id).collect();
    }

    fn show_in(&self, workspace: WorkspaceId) -> bool {
        let known = self.lock();
        known.server != Some(false) && !known.off.contains(&workspace)
    }

    /// Whether to ask about `channel` at `now`, and note that it was.
    fn ask_again(&self, channel: ChannelId, now: Instant) -> bool {
        let mut known = self.lock();
        if known.server != Some(true) {
            return false;
        }
        (known.asked).retain(|_, at| now.duration_since(*at) < LOOK_AGAIN_AFTER);
        if known.asked.contains_key(&channel) {
            return false;
        }
        known.asked.insert(channel, now);
        true
    }
}

impl ClientHandle {
    /// Whether the server has link cards (`link_cards.v1`): offer their switch only then.
    pub fn server_has_link_cards(&self) -> bool {
        self.shared.link_cards.lock().server == Some(true)
    }

    /// Whether messages in `workspace` show their cards: not where it turned them off, or
    /// on a server without them.
    pub fn link_cards_show_in(&self, workspace: WorkspaceId) -> bool {
        self.shared.link_cards.show_in(workspace)
    }

    /// `channel`, in `workspace`, was opened (or is open on connecting): have the server look again at the cards that
    /// are old. What it finds arrives as any change does, so nothing waits for this.
    pub async fn look_again_at_links(
        &self,
        workspace: WorkspaceId,
        channel: ChannelId,
    ) -> Result<()> {
        let links = &self.shared.link_cards;
        if !links.show_in(workspace) || !links.ask_again(channel, Instant::now()) {
            return Ok(());
        }
        let path = format!("/v1/channels/{channel}/link-cards/refresh");
        let asked = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await;
        if asked.is_err() {
            // It wasn't heard: the next time the channel is opened counts.
            links.lock().asked.remove(&channel);
        }
        asked?;
        Ok(())
    }

    /// A local copy of `picture`, on a card of `message`: downloaded from the server the
    /// first time, and kept as long as the card.
    pub async fn link_picture_file(
        &self,
        channel: ChannelId,
        message: MessageId,
        picture: LinkPictureId,
    ) -> Result<PathBuf> {
        let file = attachments_dir(&self.shared.cache_path).join(format!("{PICTURE}{picture}"));
        let path =
            format!("/v1/channels/{channel}/messages/{message}/link-cards/pictures/{picture}");
        let fetch = async { Ok(self.shared.api.get_bytes(&path).await?) };
        let file = self.shared.kept_files.get(file, fetch).await?;
        self.shared.looked.picture_at(file).await
    }

    /// Show only the links on `message`, for everyone and for good: yours, or one you may
    /// delete.
    pub async fn hide_link_cards(&self, channel: ChannelId, message: MessageId) -> Result<()> {
        let path = format!("/v1/channels/{channel}/messages/{message}/link-cards/hidden");
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::PUT, &path, &serde_json::json!({}))
            .await?;
        let change: LinkCardsChange = resp.json().await.map_err(transport)?;
        let delta = self.shared.cache.apply_link_cards(change).await?;
        self.shared.applied(&delta);
        Ok(())
    }

    /// Turn link cards on or off for everyone in `workspace` (its owner and admins).
    pub async fn set_link_cards(&self, workspace: WorkspaceId, enabled: bool) -> Result<()> {
        let path = format!("/v1/workspaces/{workspace}/link-cards");
        self.shared
            .api
            .send_json(
                reqwest::Method::PUT,
                &path,
                &SetLinkCardsRequest { enabled },
            )
            .await?;
        self.refresh_workspaces().await
    }
}

/// At the start and once a day, forget the cards that would be too old by the next time, and
/// the pictures of cards that are gone.
pub(crate) async fn tidy_loop(sh: Arc<Shared>) {
    let mut tick = tokio::time::interval(LOOKED_FOR_EVERY.unsigned_abs());
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = sh.cancel.cancelled() => return,
        }
        if let Err(e) = tidy(&sh.cache, &attachments_dir(&sh.cache_path)).await {
            tracing::warn!(error = %e, "forgetting old link cards failed");
        }
    }
}

async fn tidy(cache: &Cache, dir: &Path) -> Result<()> {
    // The files first: a picture that comes meanwhile isn't among them.
    let files = pictures_in(dir).await?;
    let held = cache
        .forget_old_link_cards(OffsetDateTime::now_utc())
        .await?;
    for (picture, file) in files {
        if !held.contains(&picture) {
            // The others go all the same, and this one is tried again a day later.
            if let Err(e) = tokio::fs::remove_file(file).await {
                tracing::warn!(error = %e, %picture, "a card's picture can't be deleted");
            }
        }
    }
    Ok(())
}

/// The cards' pictures among the files in `dir`.
async fn pictures_in(dir: &Path) -> Result<Vec<(LinkPictureId, PathBuf)>> {
    let mut found = Vec::new();
    let mut files = match tokio::fs::read_dir(dir).await {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e.into()),
    };
    while let Some(file) = files.next_entry().await? {
        let name = file.file_name();
        let id = name.to_str().and_then(|n| n.strip_prefix(PICTURE));
        if let Some(id) = id.and_then(|id| id.parse().ok()) {
            found.push((id, file.path()));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_picture_no_card_shows_any_more_is_deleted_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let files = dir.path().join("files");
        tidy(&cache, &files).await.unwrap();
        std::fs::create_dir(&files).unwrap();
        let picture = format!("{PICTURE}{}", LinkPictureId::new());
        for name in [picture.as_str(), "link-picture-notes", "sticker-1"] {
            std::fs::write(files.join(name), "x").unwrap();
        }
        tidy(&cache, &files).await.unwrap();
        assert!(!files.join(picture).exists());
        assert!(files.join("link-picture-notes").exists());
        assert!(files.join("sticker-1").exists());
    }

    #[tokio::test]
    async fn a_picture_that_cant_be_deleted_doesnt_keep_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let files = dir.path().join("files");
        std::fs::create_dir(&files).unwrap();
        let named = || files.join(format!("{PICTURE}{}", LinkPictureId::new()));
        // A folder isn't deleted as a file is. They come in any order, so several of each.
        let (stuck, loose): (Vec<_>, Vec<_>) = (0..6).map(|_| (named(), named())).unzip();
        for (folder, file) in stuck.iter().zip(&loose) {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(file, "x").unwrap();
        }
        tidy(&cache, &files).await.unwrap();
        assert!(loose.iter().all(|file| !file.exists()));
        assert!(stuck.iter().all(|folder| folder.exists()));
    }

    #[test]
    fn a_channel_is_asked_about_once_in_a_while_and_only_on_a_server_with_cards() {
        let links = LinkCards::default();
        let (here, there, now) = (ChannelId::new(), ChannelId::new(), Instant::now());
        assert!(!links.ask_again(here, now), "it hasn't said");
        links.connected(false);
        assert!(!links.ask_again(here, now));
        links.connected(true);
        assert!(links.ask_again(here, now));
        assert!(!links.ask_again(here, now + LOOK_AGAIN_AFTER / 2));
        assert!(links.ask_again(there, now));
        assert!(links.ask_again(here, now + LOOK_AGAIN_AFTER));
    }

    #[test]
    fn cards_held_show_until_the_server_says_it_has_none() {
        let links = LinkCards::default();
        let workspace = WorkspaceId::new();
        assert!(links.show_in(workspace));
        links.connected(true);
        assert!(links.show_in(workspace));
        links.connected(false);
        assert!(!links.show_in(workspace));
    }
}
