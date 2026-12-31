//! The YAPP server, as the kit needs it: who gives a bot its place in a room.

use async_trait::async_trait;
use yapp_bot::{Client, Result};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_voice::PlaceResponse;

#[async_trait]
pub(crate) trait Server: Send + Sync {
    async fn enter(
        &self,
        room: ChannelId,
        playing: Option<&str>,
        new_pass: bool,
    ) -> Result<PlaceResponse>;
    async fn leave(&self, room: ChannelId) -> Result<()>;
    /// Whether somebody is in the room.
    async fn anyone_in(&self, room: ChannelId) -> Result<bool>;
    async fn who_is_in(&self, room: ChannelId, people: &[UserId]) -> Result<Vec<UserId>>;
}

#[async_trait]
impl Server for Client {
    async fn enter(
        &self,
        room: ChannelId,
        playing: Option<&str>,
        new_pass: bool,
    ) -> Result<PlaceResponse> {
        self.take_place(room, playing, new_pass).await
    }

    async fn leave(&self, room: ChannelId) -> Result<()> {
        self.leave_place(room).await
    }

    async fn anyone_in(&self, room: ChannelId) -> Result<bool> {
        let rooms = self.voice_rooms().await?;
        Ok(rooms.iter().any(|r| r.channel_id == room && r.anyone))
    }

    async fn who_is_in(&self, room: ChannelId, people: &[UserId]) -> Result<Vec<UserId>> {
        Client::who_is_in(self, room, people).await
    }
}
