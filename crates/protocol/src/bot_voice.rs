//! Bots that play sound in a voice room (`bots.voice.v1`,
//! docs/plans/2026-12-30-bots-that-speak.md). A bot has a place in a room, not a seat: it sends
//! one stereo sound and hears nobody. People see it among the only-sound shares
//! ([`OnlySoundDto::bot`](crate::company::OnlySoundDto::bot)), and each chooses to listen.
//!
//! For bots with the scope `voice:speak`, in the rooms an admin allowed:
//! - `GET /v1/bot/voice` ([`BotVoiceRooms`]): those rooms.
//! - `PUT /v1/bot/voice/{channel}` ([`PlaceRequest`], [`PlaceResponse`]): come in and play, or
//!   change what's said to play. `201` with a pass as it comes in, and with `?pass=true`, for a
//!   bot that lost its connection to the media server; `200` without one when only the words
//!   change. `not_found` if it can't see the room or it's no voice room; `forbidden` if nobody
//!   allowed it there, it may not speak, or it was sent out. And `409`: `room_empty` if nobody is
//!   there, `bots_full` if [`MAX_BOTS_IN_ROOM`] bots are, `too_many_rooms` if it plays in
//!   [`MAX_ROOMS_OF_BOT`] rooms.
//! - `DELETE /v1/bot/voice/{channel}`: leave. `204`, also when it wasn't there, and never refused
//!   for asking too often.
//! - `POST /v1/bot/voice/{channel}/here` ([`HereRequest`], [`HereResponse`]): which of these
//!   people are in the room now, so that it can take a command only from those. It learns that
//!   only of people who have to do with it: who used it in the last minute or waits for its
//!   answer, or listens to it there, and hasn't blocked it. [`MAX_ASKS_A_MINUTE`] times a minute.
//!
//! On its gateway it hears [`VoiceRoom`](crate::bot_gateway::BotServerFrame::VoiceRoom) and
//! [`VoiceEnded`](crate::bot_gateway::BotServerFrame::VoiceEnded). The sound goes to the media
//! server: subscribe to nothing, and publish one track named [`TRACK_NAME`] with the source
//! `screen_share_audio`.
//!
//! For those who manage apps:
//! - `GET /v1/installations/{id}/voice-rooms` ([`AppVoiceRoomsResponse`]).
//! - `PUT` and `DELETE /v1/installations/{id}/voice-rooms/{channel}`: allow it to play there, or
//!   no longer. `204`. `not_found` for a room you can't see; `conflict` if the app doesn't have
//!   the scope.
//!
//! `DELETE /v1/channels/{id}/voice/{user}` sends a bot out, as it does a person.

use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};

use crate::company::LeftOut;
use crate::http::UserDto;

/// So many bots may play in one room.
pub const MAX_BOTS_IN_ROOM: usize = 2;
/// One bot may play in so many rooms at once.
pub const MAX_ROOMS_OF_BOT: usize = 4;
/// The most people one [`HereRequest`] may ask about.
pub const MAX_HERE: usize = 100;
/// How often a bot may ask who is there.
pub const MAX_ASKS_A_MINUTE: u32 = 30;
/// What a bot names its track: apps look for no other.
pub const TRACK_NAME: &str = "only-sound";

/// `PUT /v1/bot/voice/{channel}`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceRequest {
    /// What it plays, for people to read: 1 to 60 characters on one line, none of them hidden
    /// ([`yapp_domain::ProgramName`]); anything else is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playing: Option<String>,
}

/// The bot has its place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceResponse {
    /// When it came in.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<SpeakPass>,
}

/// What lets the bot connect to the media server, for a minute: to send its sound into that
/// room, and nothing else.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakPass {
    pub url: String,
    /// Never logged or shown.
    pub token: String,
}

/// `POST /v1/bot/voice/{channel}/here`: at most [`MAX_HERE`] people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HereRequest {
    pub ids: Vec<UserId>,
}

/// Those of them who are in the room, and used the bot just now or listen to it there. Who did
/// neither, or blocked it, is left out, as if they weren't in the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HereResponse {
    pub ids: Vec<UserId>,
}

/// `GET /v1/bot/voice`: the rooms it was allowed in and can see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotVoiceRooms {
    pub rooms: Vec<BotVoiceRoomDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotVoiceRoomDto {
    pub channel_id: ChannelId,
    pub name: String,
    /// Somebody is in the room.
    pub anyone: bool,
    /// Everybody in the workspace sees the room: it isn't private, and nobody is kept out of it.
    /// Only then may its name, or what plays there, be told elsewhere. Who doesn't, or how many,
    /// is never said.
    #[serde(default)]
    pub everyone: bool,
}

/// Why a bot's place ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceEnded {
    /// Nobody was in the room any more.
    Empty,
    /// Someone sent it out: it can't come back for a while.
    SentOut,
    /// It may not play there any more.
    NotAllowed,
    /// The media server lost it: it may come back at once.
    Gone,
    /// A reason a newer server knows.
    #[serde(other)]
    Unknown,
}

/// `GET /v1/installations/{id}/voice-rooms`: the workspace's voice rooms that you see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppVoiceRoomsResponse {
    pub rooms: Vec<AppVoiceRoomDto>,
    /// Whoever holds the bot's token, if they aren't in the workspace any more. They can still use
    /// the bot with it, until it gets a new one. Only for those who may see both who is kept out of
    /// rooms and who is banned: beside the rooms, it would tell the others of a ban.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_holder_gone: Option<UserDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppVoiceRoomDto {
    pub channel_id: ChannelId,
    /// The app may play sound there.
    pub allowed: bool,
    /// Its bot may enter the room and speak there. Allowed or not, it plays nothing in one where
    /// it may not.
    pub bot_can_enter: bool,
    /// What keeps it from that. `None` while it may, and where the server doesn't say: to somebody
    /// who may not see both who is kept out of rooms and who is banned, it names only
    /// [`CantPlay::Private`] and [`CantPlay::Lockdown`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<CantPlay>,
}

/// What keeps a bot from entering a room and speaking there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CantPlay {
    /// The room is private, and the bot isn't in it.
    Private,
    /// Only some roles may join or speak there, and it has none of them.
    Role,
    /// Someone keeps it out of the room, or one of those who hold its token or made its app; or
    /// one of those is banned from the workspace.
    KeptOut,
    /// The workspace is locked down, and the app came in the hour before that, or since.
    Lockdown,
    /// A reason a newer server knows.
    #[serde(other)]
    Unknown,
}

impl fmt::Debug for PlaceRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaceRequest")
            .field("playing", &LeftOut(&self.playing))
            .finish()
    }
}

impl fmt::Debug for SpeakPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpeakPass")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .finish()
    }
}
