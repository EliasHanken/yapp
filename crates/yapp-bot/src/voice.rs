//! Voice rooms, for bots that play sound in them (`voice:speak`): what the server says of the
//! rooms, and the requests. A bot that plays uses `yapp-bot-voice`, which does all of this and
//! sends the sound: it's a crate of its own, so that other bots don't carry a media engine.

use reqwest::Method;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_voice::{
    BotVoiceRoomDto, BotVoiceRooms, HereRequest, HereResponse, MAX_HERE, PlaceEnded, PlaceRequest,
    PlaceResponse,
};

use crate::api::{Client, decode};
use crate::error::Result;

/// What the bot gateway says of voice rooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceNews {
    /// The gateway is ready, for the first time or again: each room the bot may play in is told
    /// anew.
    Connected,
    /// How it is in a room now.
    Room {
        channel: ChannelId,
        /// The bot may play there.
        allowed: bool,
        /// Somebody is in the room.
        anyone: bool,
        /// Somebody listens to the bot there.
        listened: bool,
        /// Everybody in the workspace sees the room. If not, its name and what plays there are
        /// for its own chat only.
        everyone: bool,
    },
    /// The bot's place in a room ended, and not because it left.
    Ended { channel: ChannelId, why: PlaceEnded },
}

/// Something that wants to hear [`VoiceNews`]: `yapp-bot-voice`'s `Voice`, given to
/// [`Bot::voice`](crate::Bot::voice).
pub trait HearsVoice: Send + Sync {
    /// Called on the gateway's own task, in the order things happened: return at once.
    fn heard(&self, news: VoiceNews);
}

impl Client {
    /// The voice rooms an admin let the bot play in, as far as it can see them. Name one
    /// elsewhere than in its own chat only if [`everyone`](BotVoiceRoomDto::everyone) sees it.
    pub async fn voice_rooms(&self) -> Result<Vec<BotVoiceRoomDto>> {
        let rooms: BotVoiceRooms = self.get(&["voice"]).await?;
        Ok(rooms.rooms)
    }

    /// Take a place in a voice room, or say what's playing if the bot has one: `playing` is 1 to
    /// 60 characters on one line. A pass comes when it takes the place, and with `new_pass`,
    /// for a bot that lost its connection to the media server. If it can't play there now, the
    /// error's code says why: [`RoomEmpty`], [`BotsFull`] or [`TooManyRooms`].
    ///
    /// [`RoomEmpty`]: yapp_protocol::http::ErrorCode::RoomEmpty
    /// [`BotsFull`]: yapp_protocol::http::ErrorCode::BotsFull
    /// [`TooManyRooms`]: yapp_protocol::http::ErrorCode::TooManyRooms
    pub async fn take_place(
        &self,
        room: ChannelId,
        playing: Option<&str>,
        new_pass: bool,
    ) -> Result<PlaceResponse> {
        let mut url = self.url(&["voice", &room.to_string()]);
        if new_pass {
            url.set_query(Some("pass=true"));
        }
        let place = PlaceRequest {
            playing: playing.map(str::to_owned),
        };
        decode(self.send(Method::PUT, url, Some(&place)).await?).await
    }

    /// Leave a voice room (fine if the bot isn't in it).
    pub async fn leave_place(&self, room: ChannelId) -> Result<()> {
        let url = self.url(&["voice", &room.to_string()]);
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// Which of `people` are in this voice room now: whether someone who used a command may
    /// choose what plays there, say.
    pub async fn who_is_in(&self, room: ChannelId, people: &[UserId]) -> Result<Vec<UserId>> {
        let mut there = Vec::new();
        for some in people.chunks(MAX_HERE) {
            let url = self.url(&["voice", &room.to_string(), "here"]);
            let asked = HereRequest { ids: some.to_vec() };
            let answer = self.send(Method::POST, url, Some(&asked)).await?;
            let here: HereResponse = decode(answer).await?;
            there.extend(here.ids);
        }
        Ok(there)
    }
}
