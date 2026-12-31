//! Bots that play in a call's room on the media server (`bots.voice.v1`, T189): what lets one in,
//! and how it's held to that. It sends one sound and receives nothing: a bot's pass for the call
//! never lets it subscribe, and there is no way to ask for one that does. The media server keeps
//! to what the pass says; that is looked at here again for each one that's there.

use std::ops::ControlFlow;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_voice::PlaceEnded;
use yapp_protocol::share::MediaSource;

use super::{MaySend, MediaBackend, Present, take_out};
use crate::hub::{Hub, SENT_OUT_FOR};

/// All a bot may send: one sound, as when someone shares only a program's.
pub const SPEAKS: MediaSource = MediaSource::ScreenShareAudio;

/// Permission for a bot to connect to one voice room, to play there without hearing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakerPass {
    pub bot: UserId,
    pub room: ChannelId,
    pub not_before: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

/// If `person` is a bot, hold it to its place ([`Hub::take_place`]), and say who plays where if it
/// may stay. One without a place is taken out. So is one whose connection isn't what its pass
/// says, or that sends more than its one sound: at once, as no app of ours can be behind there,
/// and for a while. Goes on for people, and for what isn't in a channel's room.
pub(crate) async fn hold(
    media: &dyn MediaBackend,
    hub: &Hub,
    person: &Present,
) -> ControlFlow<Option<(UserId, ChannelId)>> {
    let Some((bot, room)) = person.who.seat() else {
        return ControlFlow::Continue(());
    };
    match hub.has_place(bot, room) {
        true if only_plays(person) => return ControlFlow::Break(Some((bot, room))),
        true => {
            tracing::warn!(%bot, %room, "a bot in a voice room did more than play one sound");
            hub.send_out(bot, room, PlaceEnded::NotAllowed, SENT_OUT_FOR);
        }
        false if person.only_sends.is_some() && hub.voice_channel_of(bot) != Some(room) => {}
        false => return ControlFlow::Continue(()),
    }
    take_out(media, &person.who).await;
    ControlFlow::Break(None)
}

/// The media server lets `person` receive nothing and send one sound, and that's all they do.
/// Not if it doesn't say.
fn only_plays(person: &Present) -> bool {
    let may = MaySend {
        sources: vec![SPEAKS],
        data: false,
    };
    person.only_sends.as_ref() == Some(&may) && matches!(person.sends[..], [] | [SPEAKS])
}
