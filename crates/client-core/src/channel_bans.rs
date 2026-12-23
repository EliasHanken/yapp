//! Keeping people out of one channel (`channel.bans.v1`): doing it and taking it back for
//! those who may, and for you, which channels someone keeps you out of. The server
//! decides who may do what: this only shows it.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use reqwest::Method;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::channel_bans::{ChannelBanDto, ChannelBansResponse, KeepOutRequest, KeptOutDto};
use yapp_protocol::http::ListWorkspacesResponse;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// The channels someone keeps you out of, as the server last said.
#[derive(Default)]
pub(crate) struct KeptOut(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// Whether the server has channel bans.
    server: bool,
    channels: HashMap<ChannelId, KeptOutDto>,
}

impl KeptOut {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server said whether it has them, on connecting.
    pub(crate) fn connected(&self, server: bool) {
        self.lock().server = server;
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let kept = dir.workspaces.iter().flat_map(|w| &w.kept_out);
        self.lock().channels = kept.map(|k| (k.channel_id, *k)).collect();
    }
}

impl ClientHandle {
    /// Whether the server lets people be kept out of a channel (`channel.bans.v1`), as of
    /// the last connection: offer it only then; false until connected once.
    pub fn server_has_channel_bans(&self) -> bool {
        self.shared.kept_out.lock().server
    }

    /// Whether someone keeps you out of `channel`, and until when, as the server last
    /// said. It isn't in [`workspaces`](Self::workspaces) meanwhile.
    pub fn kept_out(&self, channel: ChannelId) -> Option<KeptOutDto> {
        self.shared.kept_out.lock().channels.get(&channel).copied()
    }

    /// Asked of a server without them, nothing is sent.
    fn need_channel_bans(&self) -> Result<()> {
        match self.server_has_channel_bans() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Keep `user` out of `channel` for `minutes` (5 minutes to 30 days), or until they're
    /// let back in. Done again, it replaces how long and why.
    pub async fn keep_out(
        &self,
        channel: ChannelId,
        user: UserId,
        minutes: Option<u32>,
        reason: &str,
    ) -> Result<()> {
        self.need_channel_bans()?;
        let path = format!("/v1/channels/{channel}/bans/{user}");
        let body = KeepOutRequest {
            minutes,
            reason: reason.into(),
        };
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        Ok(())
    }

    /// Let `user` back into `channel`. Fine if nothing keeps them out.
    pub async fn let_back_in(&self, channel: ChannelId, user: UserId) -> Result<()> {
        self.need_channel_bans()?;
        let path = format!("/v1/channels/{channel}/bans/{user}");
        self.shared.api.send(Method::DELETE, &path).await?;
        Ok(())
    }

    /// Who is kept out of `channel`, by whom and why, the latest first (moderators and up).
    pub async fn channel_bans(&self, channel: ChannelId) -> Result<Vec<ChannelBanDto>> {
        self.need_channel_bans()?;
        let path = format!("/v1/channels/{channel}/bans");
        let answer: ChannelBansResponse = self.shared.api.get_json(&path).await?;
        Ok(answer.bans)
    }

    /// As if the server had said whether it has them, for tests of apps built on this.
    #[cfg(feature = "testing")]
    pub fn channel_bans_for_tests(&self, server: bool) {
        self.shared.kept_out.connected(server);
    }
}
