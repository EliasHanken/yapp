//! Who is with whom in a call: who watches a shared screen (`voice.company.v1`), and who
//! shares only sound and who listens to it (`voice.listen.v1`,
//! docs/plans/2026-12-26-listen-together.md). Everyone in the call sees all of it, by name,
//! and nobody outside it any of it: it comes in a frame of its own ([`VoiceCompanyDto`]) to
//! the devices in the call, and isn't in the voice states that whoever can read the channel
//! gets. The server keeps it in memory only, and writes it nowhere. Whose share or sound it is
//! stands in a request's body and never in its address, which a proxy may log. So does the
//! call a request is meant for: its device may be moved while it's on its way, and then it
//! begins nothing (`not_found`) and ends nothing in the next one.
//!
//! Watching a screen share (`voice.company.v1`):
//! - `PUT /v1/voice/watching` ([`WatchRequest`]): you watch theirs from the device in the
//!   call, beside any other you watch. Sent before the picture is received, so nobody watches unseen. `not_found` without a
//!   seat on this device, or if they share nothing in that room.
//! - `DELETE /v1/voice/watching` ([`WatchRequest`]): you stopped watching theirs, and your
//!   name goes at once.
//!
//! Sharing only sound (`voice.listen.v1`, which goes with `voice.company.v1`):
//! - `PUT /v1/voice/only-sound` ([`OnlySoundRequest`]): you share the sound of one program,
//!   without a picture. Send nothing before the answer. Needs the right to share and to speak.
//!   Sent again it changes the program's name, and `since` stays. `DELETE` ([`StopRequest`]) stops
//!   it. (Not `/v1/voice/sound`, which plays one of the soundboard's.)
//! - `PUT /v1/voice/listening` ([`ListenRequest`]): you listen to theirs, and no longer to
//!   anyone else's. `not_found` if they share none in your room, `forbidden` with a block
//!   between you. `DELETE` ([`StopRequest`]) stops it.
//!
//! All of it ends with the seat: by leaving, moving, joining again, on another device, or when
//! the connection is lost for good. Watching ends with that share, listening with that sound. A
//! short break ends nothing here but a screen share, which its app says again. Whoever is
//! away as a share they watch ends is listed for that person's next one too, which their app
//! goes on to receive, until they're back. After a
//! restart of the server a sound goes on ([`crate::http::ReclaimVoiceRequest::only_sound`]),
//! and whoever still watches or listens says so again: for as long as they may take to come
//! back, that someone isn't listed says nothing. A mute for everyone silences a sound at
//! the media server, and doesn't end it.
//!
//! An app without these can watch a share and not say so. Those in the call that have one are
//! listed too ([`VoiceCompanyDto::silent`]).

use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};

use crate::share::ShareSlot;

/// All there is to say about one call (`voice.company`). It replaces what you held for that
/// call. To the devices in the call only, as they come in or connect again and at each change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceCompanyDto {
    pub channel_id: ChannelId,
    /// The screen shares somebody watches, by whose they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<WatchedShareDto>,
    /// The same of second screens (`share.second.v1`): an older app would take them for the first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub second_shares: Vec<WatchedShareDto>,
    /// Those who share only sound.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<OnlySoundDto>,
    /// Those whose app doesn't say what it watches: they may, unlisted. Also while its
    /// connection is lost, for as long as their seat is held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub silent: Vec<UserId>,
}

impl VoiceCompanyDto {
    /// The shares in `slot` that somebody watches.
    pub fn shares_in(&self, slot: ShareSlot) -> &[WatchedShareDto] {
        match slot {
            ShareSlot::First => &self.shares,
            ShareSlot::Second => &self.second_shares,
        }
    }

    /// Nothing to say about `channel_id`.
    pub fn none(channel_id: ChannelId) -> Self {
        VoiceCompanyDto {
            channel_id,
            shares: Vec::new(),
            second_shares: Vec::new(),
            sounds: Vec::new(),
            silent: Vec::new(),
        }
    }
}

/// Who watches the screen `user_id` shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedShareDto {
    pub user_id: UserId,
    pub watchers: Vec<UserId>,
    /// The most lines somebody among them can use ([`WatchRequest::up_to`]), never whose that
    /// is: the app that shares sends no more. Left out while nobody can use more than 1080, and
    /// for everybody but `user_id`, as it says something of who watches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to: Option<u32>,
}

/// `user_id` shares the sound of a program, without a picture.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlySoundDto {
    pub user_id: UserId,
    /// The program's name, as the sharer's app says it: untrusted, 1 to 60 characters on one
    /// line, none of them hidden ([`yapp_domain::ProgramName`]). Never a window's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listeners: Vec<UserId>,
    /// A bot plays it ([`crate::bot_voice`]): it has no seat in the call, and `from` says what
    /// it plays. An older app shows it as a person's.
    #[serde(default, skip_serializing_if = "crate::http::is_false")]
    pub bot: bool,
}

/// `PUT /v1/voice/only-sound`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlySoundRequest {
    /// The call it's shared into, and no other.
    pub channel_id: ChannelId,
    /// As [`OnlySoundDto::from`]; one that isn't such a name is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// The sound you share, which went on while the server restarted
/// ([`crate::http::ReclaimVoiceRequest::only_sound`]).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlySoundGoingOn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// When it began, as the server said it before.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

/// `PUT` and `DELETE /v1/voice/watching`: whose screen you watch, or no longer do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchRequest {
    /// The call you both are in.
    pub channel_id: ChannelId,
    pub user_id: UserId,
    /// Their second screen (`share.second.v1`), not their first.
    #[serde(default, skip_serializing_if = "crate::http::is_false")]
    pub second: bool,
    /// How many lines of it you can use where you show it: 1440 or 2160. Left out for 1080,
    /// which an app from before this always means. Changed, it's the same request again. An
    /// older server passes none of it on, and everybody gets 1080.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to: Option<u32>,
}

/// `PUT /v1/voice/listening`: whose sound you listen to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenRequest {
    /// The call you both are in.
    pub channel_id: ChannelId,
    pub user_id: UserId,
}

/// `DELETE /v1/voice/only-sound` and `/v1/voice/listening`: you no longer do, in that call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopRequest {
    pub channel_id: ChannelId,
}

/// What someone listens to is theirs, so a program's name isn't written out for a log: only
/// whether there is one.
pub(crate) struct LeftOut<'a>(pub(crate) &'a Option<String>);

impl fmt::Debug for LeftOut<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            Some(_) => "<left out>",
            None => "None",
        })
    }
}

impl fmt::Debug for OnlySoundDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnlySoundDto")
            .field("user_id", &self.user_id)
            .field("from", &LeftOut(&self.from))
            .field("since", &self.since)
            .field("listeners", &self.listeners)
            .field("bot", &self.bot)
            .finish()
    }
}

impl fmt::Debug for OnlySoundRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnlySoundRequest")
            .field("channel_id", &self.channel_id)
            .field("from", &LeftOut(&self.from))
            .finish()
    }
}

impl fmt::Debug for OnlySoundGoingOn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnlySoundGoingOn")
            .field("from", &LeftOut(&self.from))
            .field("since", &self.since)
            .finish()
    }
}
