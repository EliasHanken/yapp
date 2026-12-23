//! What the tests of events are made of.
#![allow(clippy::unwrap_used)]

use time::{Duration, OffsetDateTime};
use yapp_domain::{ChannelEventId, ChannelId, MessageId, Seq};
use yapp_protocol::channel_events::{EventDateDto, EventDto, EventTimeDto, MyEventDto};

/// That many hours into the tests' day.
pub(crate) fn at(hour: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap() + Duration::hours(hour)
}

/// `name`, an hour long, `hour` hours into the tests' day; nothing to you yet.
pub(crate) fn an_event(name: &str, hour: i64) -> EventDto {
    let starts_at = at(hour);
    EventDto {
        id: ChannelEventId::new(),
        channel_id: ChannelId::new(),
        message_id: MessageId::new(),
        message_seq: Seq::try_from(1).unwrap(),
        made_by: crate::inbox::testing::user("ada"),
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
