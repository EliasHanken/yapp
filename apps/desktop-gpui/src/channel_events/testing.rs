//! What the tests of events are made of.

use time::OffsetDateTime;
use yapp_domain::{ChannelEventId, ChannelId, MessageId, UserId};
use yapp_protocol::channel_events::{EventDateDto, EventDto, EventTimeDto, MyEventDto};
use yapp_protocol::http::UserDto;

pub(crate) fn person(name: &str) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: name.to_lowercase(),
        display_name: name.into(),
        avatar: None,
        bot: false,
    }
}

/// `name`, an hour long, made by Ada on UTC's clock; nothing to you yet.
pub(crate) fn an_event(name: &str, starts_at: OffsetDateTime) -> EventDto {
    EventDto {
        id: ChannelEventId::new(),
        channel_id: ChannelId::new(),
        message_id: MessageId::new(),
        message_seq: crate::shell_fixture::seq(1),
        made_by: person("Ada"),
        name: name.into(),
        text: String::new(),
        starts: EventTimeDto {
            day: starts_at.date(),
            clock: starts_at.time(),
            zone: "Etc/UTC".into(),
        },
        minutes: 60,
        in_voice: false,
        cancelled: false,
        dates: vec![EventDateDto {
            day: starts_at.date(),
            starts_at,
            going_count: 0,
            going: Vec::new(),
        }],
        version: 1,
        mine: Some(MyEventDto::default()),
    }
}
