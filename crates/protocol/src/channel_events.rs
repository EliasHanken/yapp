//! Events in a channel (`events.v1`, docs/plans/2026-12-22-events.md): a name, a time and
//! who's coming. Not what bots are told of ([`crate::events`]).
//!
//! An event is shown by the message it was posted with
//! ([`MessageDto::event`](crate::http::MessageDto::event)), whose text says it in one line
//! for apps that don't know events. Whoever can read the channel sees it and may answer.
//!
//! - What's coming in every channel you can read, soonest first: `GET /v1/events`
//!   ([`EventsResponse`], at most [`MAX_EVENTS_LISTED`]).
//! - Make one: `POST /v1/channels/{id}/events` ([`NewEvent`], answered `201` with the
//!   message). It counts as posting there, so whatever stops a post stops it: `forbidden`
//!   where [`WorkspaceDto::may_make_events`](crate::http::WorkspaceDto::may_make_events)
//!   isn't set, `conflict` with too many coming up. Not in conversations, forums or
//!   temporary rooms.
//! - Change it: `PUT /v1/channels/{id}/events/{event}` ([`ChangeEventRequest`], answered
//!   with the message). Its maker, and those who manage events unless its maker is above
//!   them. `conflict` if it changed since the version you say you saw. A new time asks
//!   those going again ([`MyEventDto::asked_again`]), but for whoever moved it, and tells
//!   everyone who had answered.
//! - Cancel it: `POST …/{event}/cancel`, answered with the message. It stays on its card.
//! - Interested: `PUT …/{event}/interest` ([`InterestRequest`]); going, one date at a time:
//!   `PUT …/{event}/going/{day}` ([`GoingRequest`], `conflict` if it moved
//!   since you saw it). Both answer [`EventResponse`].
//! - Everyone going on a date: `GET …/{event}/going/{day}` ([`EventPeopleResponse`]).
//! - Put your reminder away: `DELETE …/{event}/reminder`, `204`.
//! - Who may make one: `GET`/`PUT /v1/workspaces/{id}/event-settings`
//!   ([`EventSettingsDto`]), for those who manage the workspace.
//!
//! **Live.** A new or changed event comes with its message (`message.created`,
//! `message.updated`), and one whose message is deleted is gone with it. Who's going comes
//! as `event.changed` ([`EventChange`]) to those reading the channel. What is yours alone,
//! your answers on another device or a reminder, comes as `events.changed`, which says
//! nothing more: read the list again.
//!
//! **Told of a change.** Those who had answered find it in Activity
//! ([`crate::inbox::InboxKind::EventMoved`] and the two after it).

use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime, Time};
use yapp_domain::{
    ChannelEventId, ChannelId, ClientMessageId, EventMakers, MessageId, RemindBefore, Seq,
};

use crate::http::UserDto;

/// The most events one `GET /v1/events` answers: the soonest.
pub const MAX_EVENTS_LISTED: i64 = 500;
/// How many of those going a card names; [`EventDateDto::going_count`] says how many there
/// are.
pub const GOING_NAMED: i64 = 5;
/// The most people one [`EventPeopleResponse`] names.
pub const MAX_GOING_LISTED: i64 = 500;

time::serde::format_description!(day_text, Date, "[year]-[month]-[day]");
time::serde::format_description!(clock_text, Time, "[hour]:[minute]");

/// When an event starts, as its maker wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventTimeDto {
    /// `2027-01-08`.
    #[serde(with = "day_text")]
    pub day: Date,
    /// `20:00`, on the clocks of `zone`.
    #[serde(with = "clock_text")]
    pub clock: Time,
    /// The zone's name: `Europe/London`.
    pub zone: String,
}

/// An event, as the person receiving it sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDto {
    pub id: ChannelEventId,
    pub channel_id: ChannelId,
    /// The message it's shown by, and where that is in the channel.
    pub message_id: MessageId,
    pub message_seq: Seq,
    pub made_by: UserDto,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// As it was written; [`EventDateDto::starts_at`] is the moment that is.
    pub starts: EventTimeDto,
    pub minutes: u32,
    /// It's in a voice channel: which, only [`MyEventDto::voice_channel`] says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_voice: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    /// Its dates, soonest first: one, for an event that happens once.
    pub dates: Vec<EventDateDto>,
    /// Goes up with every change to the event itself, not with answers. When it's newer
    /// than what you hold, what `mine` says may be old: read the list again.
    pub version: u32,
    /// Yours, in answers sent to you alone. Left out of frames everyone shares, meaning
    /// "this doesn't say": keep what you hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<MyEventDto>,
}

/// One date of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDateDto {
    /// The day as written, which is what this date goes by.
    #[serde(with = "day_text")]
    pub day: Date,
    #[serde(with = "time::serde::rfc3339")]
    pub starts_at: OffsetDateTime,
    pub going_count: u32,
    /// The first of those going, at most [`GOING_NAMED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub going: Vec<UserDto>,
}

/// What an event is to you.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyEventDto {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interested: bool,
    /// How long before it you're reminded, if you're interested or going.
    #[serde(default)]
    pub remind: RemindBefore,
    /// The dates you're going on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub going: Vec<EventDay>,
    /// The dates you said you're going on that moved since: you don't count there until
    /// you say it again, or take it back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked_again: Vec<EventDay>,
    /// The voice channel it's in, if you can see that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_channel: Option<ChannelId>,
    /// It starts soon, or is on: until it ends, or you put this away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder: Option<EventReminderDto>,
}

/// A date of an event, by the day it was written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EventDay(#[serde(with = "day_text")] pub Date);

impl EventDay {
    /// As in a path: `2027-01-08`.
    pub fn parse(text: &str) -> Option<EventDay> {
        Date::parse(
            text,
            time::macros::format_description!("[year]-[month]-[day]"),
        )
        .ok()
        .map(EventDay)
    }
}

impl std::fmt::Display for EventDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (year, month, day) = (self.0.year(), u8::from(self.0.month()), self.0.day());
        write!(f, "{year:04}-{month:02}-{day:02}")
    }
}

/// A reminder that came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventReminderDto {
    #[serde(with = "time::serde::rfc3339")]
    pub starts_at: OffsetDateTime,
    /// When it came: you're told once, however often you read this.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

impl EventDto {
    /// The same event, without what only you should see.
    pub fn shared(&self) -> EventDto {
        EventDto {
            mine: None,
            ..self.clone()
        }
    }
}

/// Body of `POST /v1/channels/{id}/events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewEvent {
    /// As for any message: sent again with the same one, it's made once.
    pub client_message_id: ClientMessageId,
    pub event: EventInput,
}

/// Body of `PUT /v1/channels/{id}/events/{event}`: all of it, as it should be now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeEventRequest {
    /// The version you changed.
    pub version: u32,
    pub event: EventInput,
}

/// What someone fills in about an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventInput {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub starts: EventTimeDto,
    pub minutes: u32,
    /// A voice channel of the workspace that you can see. Left out in a change, the event
    /// is in none any more, unless it's in one you can't see: that one stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_channel: Option<ChannelId>,
}

/// Body of `PUT …/interest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterestRequest {
    pub interested: bool,
    /// Kept for the dates you're going on too.
    #[serde(default, deserialize_with = "crate::strict::known")]
    pub remind: RemindBefore,
}

/// Body of `PUT …/going/{day}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoingRequest {
    pub going: bool,
    /// When it starts, as you saw it ([`EventDateDto::starts_at`]): a yes to another time
    /// than it has now is refused with `conflict`. Taking one back asks only
    /// that it's still on that day.
    #[serde(with = "time::serde::rfc3339")]
    pub starts_at: OffsetDateTime,
}

/// An event after your answer, with `mine`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventResponse {
    pub event: EventDto,
    /// Its message's revision.
    pub rev: u64,
}

/// `GET /v1/events`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventsResponse {
    pub events: Vec<EventDto>,
}

/// `GET …/going/{day}`: in the order they said so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventPeopleResponse {
    pub people: Vec<UserDto>,
}

/// `event.changed`: someone said they're going, or not any more. Apply it only if `rev` is
/// newer than the message's you hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventChange {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
    pub rev: u64,
    /// Without `mine`.
    pub event: EventDto,
}

/// `GET /v1/workspaces/{id}/event-settings`: who may make events there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventSettingsDto {
    pub who: EventMakers,
}

/// Body of `PUT /v1/workspaces/{id}/event-settings`; answered with [`EventSettingsDto`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateEventSettingsRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub who: EventMakers,
}
