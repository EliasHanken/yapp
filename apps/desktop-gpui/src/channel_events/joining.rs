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

/// The voice channel an event is in, if you can see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VoicePlace {
    /// Its name; and that you can't join it, if so and the door doesn't say it.
    pub(crate) name: String,
    pub(crate) door: Door,
}

/// Whether people gather for `event`, or it's on.
fn gathers(event: &EventDto, now: OffsetDateTime) -> bool {
    let near = |starts_at| starts_at - now < GATHER;
    answerable(event, now) && event.dates.first().is_some_and(|d| near(d.starts_at))
}

/// The door of `room`, which `event` is in.
fn door(room: ChannelId, event: &EventDto, now: OffsetDateTime, client: &ClientHandle) -> Door {
    if !gathers(event, now) || client.voice_here() == Some(room) {
        return Door::Quiet;
    }
    if !client.may_use(room, ChannelUse::Join) {
        return Door::OnlySome;
    }
    Door::Open(WayIn {
        room,
        word: join_word(room, client.my_voice_channel()),
    })
}

/// The way into `event`'s voice channel, if you can see it and there's one now.
pub(crate) fn way_in(
    event: &EventDto,
    now: OffsetDateTime,
    client: &ClientHandle,
) -> Option<WayIn> {
    let room = event.mine.as_ref()?.voice_channel?;
    match door(room, event, now, client) {
        Door::Open(way) => Some(way),
        Door::Quiet | Door::OnlySome => None,
    }
}

impl Shell {
    /// The voice channel `event` is in, if you can see it.
    pub(super) fn voice_place_of(&self, event: &EventDto) -> Option<VoicePlace> {
        let room = event.mine.as_ref()?.voice_channel?;
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let name = channels.find(|c| c.id == room)?.name.clone();
        let door = door(room, event, OffsetDateTime::now_utc(), &self.client);
        let unsaid = door != Door::OnlySome && !self.client.may_use(room, ChannelUse::Join);
        let name = match unsaid {
            true => format!("{name}, which only some roles may join"),
            false => name,
        };
        Some(VoicePlace { name, door })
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
