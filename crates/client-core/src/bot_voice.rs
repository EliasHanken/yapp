//! In which voice rooms an app's bot may play sound (`bots.voice.v1`,
//! [`yapp_protocol::bot_voice`]), for those who manage a workspace's apps: a room at a time, and
//! none until someone says yes.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::bot_voice::AppVoiceRoomsResponse;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

impl ClientHandle {
    /// Whether bots can play in the server's voice rooms (`bots.voice.v1`), as of the last
    /// connection: offer the rooms only then; false until connected once.
    pub fn server_has_bot_voice(&self) -> bool {
        self.shared.server_bot_voice.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether they can, for an app's tests with an offline
    /// client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_bot_voice(&self, has: bool) {
        self.shared.server_bot_voice.store(has, Ordering::Relaxed);
    }

    /// Asked of a server without it, nothing is sent.
    fn need_bot_voice(&self) -> Result<()> {
        match self.server_has_bot_voice() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// The voice rooms you see where `installation` is, whether its bot may play in each and
    /// what keeps it from that; and who holds its token, if they aren't there any more.
    pub async fn app_voice_rooms(
        &self,
        installation: InstallationId,
    ) -> Result<AppVoiceRoomsResponse> {
        self.need_bot_voice()?;
        let path = format!("/v1/installations/{installation}/voice-rooms");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Let `installation`'s bot play in `room`, or no longer: then it's out of there at once.
    /// Saying what's so already changes nothing. [`ClientError::NotFound`] for a room you can't
    /// see, [`ClientError::Refused`] for an app that doesn't have the scope for it.
    pub async fn let_app_play(
        &self,
        installation: InstallationId,
        room: ChannelId,
        may: bool,
    ) -> Result<()> {
        self.need_bot_voice()?;
        let method = if may { Method::PUT } else { Method::DELETE };
        let path = format!("/v1/installations/{installation}/voice-rooms/{room}");
        Ok(self.shared.api.send(method, &path).await?)
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

    use super::*;

    #[tokio::test]
    async fn a_server_without_it_is_asked_nothing() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("cache.db");
        let c = ClientHandle::open_offline(&path, UserId::new()).await;
        let c = c.expect("a client");
        assert!(!c.server_has_bot_voice());
        let app = InstallationId::new();
        // Sent, it would fail as a network error: there is nobody at that address.
        let rooms = c.app_voice_rooms(app).await;
        assert!(matches!(rooms, Err(ClientError::ServerOutdated)));
        for may in [true, false] {
            let said = c.let_app_play(app, ChannelId::new(), may).await;
            assert!(matches!(said, Err(ClientError::ServerOutdated)));
        }
    }
}
