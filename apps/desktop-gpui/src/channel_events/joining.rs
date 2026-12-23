//! Joining the voice channel an event is in from the event itself, once people gather:
//! ten minutes before it starts, until it's over. Offered on its card, on the Events page,
//! in Activity and on its notification, always as [`way_in`] says. Nobody is ever put in
//! voice by an event: it takes a press.

use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelUse};
use yapp_protocol::channel_events::EventDto;

use super::card::answerable;
use crate::room_row::join_word;
use crate::shell::Shell;

/// People gather while it's said to be "in 10 min", which it is until 11 are left.
const GATHER: time::Duration = time::Duration::minutes(11);

/// The voice channel you'd join, and what the button says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WayIn {
    pub(crate) room: ChannelId,
    pub(crate) word: &'static str,
}

/// How you'd get into an event's voice channel now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    /// Not at all: it isn't time, or this device is in there.
    Quiet,
    Open(WayIn),
    /// People gather, and only some roles may join them; not yours.
    OnlySome,
}

/// The voice channel an event is in, one you can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VoiceRoom {
    pub(super) room: ChannelId,
    pub(super) name: String,
}

/// The same as it's drawn now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VoicePlace {
    /// Its name; and that you can't join it, if so and the door doesn't say it.
    pub(crate) name: String,
    pub(crate) door: Door,
}

impl VoiceRoom {
    /// It and its door at `now`: that changes by the time, and with where you are.
    pub(super) fn at(
        &self,
        event: &EventDto,
        now: OffsetDateTime,
        client: &ClientHandle,
    ) -> VoicePlace {
        let door = door(event, now, client);
        let unsaid = door != Door::OnlySome && !client.may_use(self.room, ChannelUse::Join);
        let name = match unsaid {
            true => format!("{}, which only some roles may join", self.name),
            false => self.name.clone(),
        };
        VoicePlace { name, door }
    }
}

impl WayIn {
    /// Whether a press on a button that said `said`, maybe a while ago, meant this: one that
    /// said Join doesn't take you out of a call.
    pub(crate) fn is_as_said(self, said: &str) -> bool {
        self.word == said || self.word == join_word(self.room, None)
    }
}

/// Whether people gather for `event`, or it's on.
fn gathers(event: &EventDto, now: OffsetDateTime) -> bool {
    let near = |starts_at| starts_at - now < GATHER;
    answerable(event, now) && event.dates.first().is_some_and(|d| near(d.starts_at))
}

/// The door of the voice channel `event` is in.
fn door(event: &EventDto, now: OffsetDateTime, client: &ClientHandle) -> Door {
    let room = client.event_room(event).filter(|_| gathers(event, now));
    let Some(room) = room.filter(|room| client.voice_here() != Some(*room)) else {
        return Door::Quiet;
    };
    if !client.may_use(room, ChannelUse::Join) {
        return Door::OnlySome;
    }
    Door::Open(WayIn {
        room,
        word: join_word(room, client.my_voice_channel()),
    })
}

/// The way into `event`'s voice channel, if you can see it and there's one now. Asked again
/// at the press.
pub(crate) fn way_in(
    event: &EventDto,
    now: OffsetDateTime,
    client: &ClientHandle,
) -> Option<WayIn> {
    match door(event, now, client) {
        Door::Open(way) => Some(way),
        Door::Quiet | Door::OnlySome => None,
    }
}

impl Shell {
    /// The voice channel `event` is in, if you can see it.
    pub(super) fn event_room_of(&self, event: &EventDto) -> Option<VoiceRoom> {
        let room = event.mine.as_ref()?.voice_channel?;
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let name = channels.find(|c| c.id == room)?.name.clone();
        Some(VoiceRoom { room, name })
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::super::testing::an_event;
    use super::*;

    #[test]
    fn people_gather_from_ten_minutes_before_until_its_over() {
        let starts = OffsetDateTime::now_utc() + Duration::days(1);
        let mut event = an_event("Games", starts);
        let at = |event: &EventDto, minutes| gathers(event, starts + Duration::minutes(minutes));
        assert!(!at(&event, -60) && !at(&event, -11));
        assert!(at(&event, -10) && at(&event, 0) && at(&event, 59));
        assert!(!at(&event, 60), "over");
        event.cancelled = true;
        assert!(!at(&event, 0));
    }
}
