//! Link cards from the client (`link_cards.v1`): where they show, showing only the links
//! on a message, asking for a channel's old ones to be looked at again, and a workspace's
//! switch. The server asks GitHub; this app never does.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, MessageId, WorkspaceId};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::link_cards::{LinkCardsChange, SetLinkCardsRequest};

use crate::api::transport;
use crate::client::ClientHandle;
use crate::error::ClientError;

/// How long a channel opened again isn't asked about again.
const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(15 * 60);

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
    ) -> Result<(), ClientError> {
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

    /// Show only the links on `message`, for everyone and for good: yours, or one you may
    /// delete.
    pub async fn hide_link_cards(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> Result<(), ClientError> {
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
    pub async fn set_link_cards(
        &self,
        workspace: WorkspaceId,
        enabled: bool,
    ) -> Result<(), ClientError> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
