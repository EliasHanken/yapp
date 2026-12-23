//! Events as read: with their message ([`event_column`] in `select_messages!`), in the
//! list of what's coming, and what each is to one person ([`attach_mine`]).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{ChannelEventId, ChannelId, MessageId, RemindBefore, Seq, UserId};
use yapp_protocol::channel_events::{
    EventDateDto, EventDay, EventDto, EventReminderDto, EventTimeDto, MAX_EVENTS_LISTED,
    MAX_GOING_LISTED, MyEventDto,
};
use yapp_protocol::http::{MessageDto, UserDto};

use crate::authz::{self, readable_predicate};
use crate::error::AppError;
use crate::profiles::user_dto;

/// The `event` column of `select_messages!`: the event of the message `m` by `u`, as JSON,
/// or NULL. Those going are those who still belong in the channel; someone kept out of it
/// for a while stays on the list. A macro so queries stay `&'static str` literals. The 5 is
/// [`yapp_protocol::channel_events::GOING_NAMED`].
macro_rules! event_column {
    () => {
        concat!(
            "(SELECT json_build_object('id', e.id, 'seq', m.seq, 'name', e.name, 'text', e.text, \
                 'starts', json_build_object('day', e.day, \
                     'clock', to_char(e.clock, 'HH24:MI'), 'zone', e.zone), \
                 'minutes', e.minutes, 'in_voice', e.voice_channel_id IS NOT NULL, \
                 'cancelled', e.cancelled_at IS NOT NULL, 'version', e.version, \
                 'dates', coalesce((SELECT json_agg(json_build_object('day', d.day, \
                     'starts_at_ms', (extract(epoch FROM d.starts_at) * 1000)::bigint, \
                     'going', (SELECT json_build_object('count', count(*), 'first', \
                         coalesce(json_agg(json_build_object('id', p.id, \
                             'username', p.username, 'display_name', p.display_name, \
                             'avatar_id', p.avatar_id, 'bot', p.kind = 'bot') ORDER BY p.place) \
                             FILTER (WHERE p.place <= 5), '[]')) \
                         FROM (SELECT gu.id, gu.username, gu.display_name, gu.avatar_id, gu.kind, \
                             row_number() OVER (ORDER BY g.said_at, g.user_id) AS place \
                             FROM channel_event_going g JOIN users gu ON gu.id = g.user_id \
                             WHERE g.event_id = e.id AND g.day = d.day \
                             AND NOT g.asked_again AND ",
            $crate::channel_events::still_belongs!("g.user_id"),
            ") p)) ORDER BY d.starts_at) \
                     FROM channel_event_dates d WHERE d.event_id = e.id), '[]')) \
             FROM channel_events e WHERE e.message_id = m.id) AS event"
        )
    };
}
pub(crate) use event_column;

/// SQL predicate: `$user` belongs in the channel of the event `e`, kept out for now or not.
macro_rules! still_belongs {
    ($user:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM channels c WHERE c.id = e.channel_id AND ",
            $crate::authz::belongs_predicate!($user),
            ")"
        )
    };
}
pub(crate) use still_belongs;

/// SQL predicate: the person `p` answered the event `e` for its date `d`: they're
/// interested, or said they're going that day, also if it moved since and they were asked
/// again.
macro_rules! answered {
    () => {
        "(p.interested OR EXISTS (SELECT 1 FROM channel_event_going g \
          WHERE g.event_id = e.id AND g.day = d.day AND g.user_id = p.user_id))"
    };
}
pub(super) use answered;

/// SQL predicate: [`answered!`] for the time it's at now, so they're reminded of it.
macro_rules! comes {
    () => {
        "(p.interested OR EXISTS (SELECT 1 FROM channel_event_going g \
          WHERE g.event_id = e.id AND g.day = d.day AND g.user_id = p.user_id \
          AND NOT g.asked_again))"
    };
}
pub(super) use comes;

/// An event as [`event_column`] reads it.
#[derive(Debug, Deserialize)]
pub(crate) struct StoredEvent {
    id: Uuid,
    seq: Seq,
    name: String,
    text: String,
    starts: EventTimeDto,
    minutes: u32,
    in_voice: bool,
    cancelled: bool,
    version: u32,
    dates: Vec<StoredDate>,
}

#[derive(Debug, Deserialize)]
struct StoredDate {
    day: EventDay,
    starts_at_ms: i64,
    going: StoredGoing,
}

#[derive(Debug, Deserialize)]
struct StoredGoing {
    count: u32,
    first: Vec<StoredPerson>,
}

#[derive(Debug, Deserialize, sqlx::FromRow)]
struct StoredPerson {
    id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
    bot: bool,
}

impl From<StoredPerson> for UserDto {
    fn from(p: StoredPerson) -> UserDto {
        user_dto(p.id, p.username, p.display_name, p.avatar_id, p.bot)
    }
}

impl StoredEvent {
    /// As everyone sees it, without `mine`: the event of `message` in `channel`, whose
    /// author made it.
    pub(crate) fn into_dto(
        self,
        channel: ChannelId,
        message: MessageId,
        made_by: UserDto,
    ) -> Result<EventDto, AppError> {
        let date = |d: StoredDate| {
            let nanos = i128::from(d.starts_at_ms) * 1_000_000;
            Ok(EventDateDto {
                day: d.day.0,
                starts_at: OffsetDateTime::from_unix_timestamp_nanos(nanos)?,
                going_count: d.going.count,
                going: d.going.first.into_iter().map(UserDto::from).collect(),
            })
        };
        let dates: Result<Vec<_>, time::error::ComponentRange> =
            self.dates.into_iter().map(date).collect();
        Ok(EventDto {
            id: ChannelEventId::from_uuid(self.id),
            channel_id: channel,
            message_id: message,
            message_seq: self.seq,
            made_by,
            name: self.name,
            text: self.text,
            starts: self.starts,
            minutes: self.minutes,
            in_voice: self.in_voice,
            cancelled: self.cancelled,
            dates: dates.map_err(|e| AppError::Internal(e.into()))?,
            version: self.version,
            mine: None,
        })
    }
}

/// A message's event, with what [`StoredEvent::into_dto`] needs of the message.
#[derive(sqlx::FromRow)]
struct Row {
    message_id: Uuid,
    channel_id: Uuid,
    rev: i64,
    #[sqlx(flatten)]
    maker: StoredPerson,
    event: Json<StoredEvent>,
}

impl Row {
    fn into_dto(self) -> Result<EventDto, AppError> {
        let channel = ChannelId::from_uuid(self.channel_id);
        let message = MessageId::from_uuid(self.message_id);
        self.event.0.into_dto(channel, message, self.maker.into())
    }
}

macro_rules! select_events {
    () => {
        concat!(
            "SELECT m.id AS message_id, m.channel_id, m.rev, u.id, u.username, u.display_name, \
             u.avatar_id, u.kind = 'bot' AS bot, ",
            event_column!(),
            " FROM messages m JOIN users u ON u.id = m.author_id "
        )
    };
}

/// The event of `message` as everyone sees it, and the message's revision.
pub(super) async fn of_message(
    conn: &mut PgConnection,
    message: MessageId,
) -> Result<(EventDto, u64), AppError> {
    let row: Row = sqlx::query_as(concat!(select_events!(), "WHERE m.id = $1"))
        .bind(message.as_uuid())
        .fetch_one(conn)
        .await?;
    let rev = u64::try_from(row.rev).unwrap_or(0);
    Ok((row.into_dto()?, rev))
}

/// What's coming, or on now, in every channel `viewer` can read, the soonest first; with
/// what each is to them. A cancelled one stays until it would have ended.
pub async fn coming(pool: &PgPool, viewer: UserId) -> Result<Vec<EventDto>, AppError> {
    const SQL: &str = concat!(
        select_events!(),
        "JOIN channels c ON c.id = m.channel_id \
         JOIN (SELECT ev.message_id, min(d.starts_at) AS next FROM channel_event_dates d \
             JOIN channel_events ev ON ev.id = d.event_id WHERE d.ends_at > now() \
             GROUP BY ev.message_id) soon ON soon.message_id = m.id WHERE ",
        readable_predicate!("$1"),
        " ORDER BY soon.next, m.id LIMIT $2"
    );
    let mut conn = pool.acquire().await?;
    let rows: Vec<Row> = sqlx::query_as(SQL)
        .bind(viewer.as_uuid())
        .bind(MAX_EVENTS_LISTED)
        .fetch_all(&mut *conn)
        .await?;
    let mut events = rows
        .into_iter()
        .map(Row::into_dto)
        .collect::<Result<Vec<_>, _>>()?;
    let messages: Vec<Uuid> = events.iter().map(|e| e.message_id.as_uuid()).collect();
    let mut mine = mine_of(&mut conn, viewer, &messages).await?;
    for event in &mut events {
        event.mine = Some(mine.remove(&event.message_id).unwrap_or_default());
    }
    Ok(events)
}

/// Fill in what the events among `messages` are to `viewer`, for an answer to them alone.
pub async fn attach_mine(
    conn: &mut PgConnection,
    viewer: UserId,
    messages: &mut [MessageDto],
) -> Result<(), AppError> {
    let with_event = messages.iter().filter(|m| m.event.is_some());
    let ids: Vec<Uuid> = with_event.map(|m| m.id.as_uuid()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let mut mine = mine_of(conn, viewer, &ids).await?;
    for m in messages {
        if let Some(event) = m.event.as_mut() {
            event.mine = Some(mine.remove(&m.id).unwrap_or_default());
        }
    }
    Ok(())
}

/// [`mine_of`] one row.
#[derive(sqlx::FromRow)]
struct MineRow {
    message_id: Uuid,
    interested: bool,
    remind: String,
    going: Vec<Date>,
    asked_again: Vec<Date>,
    voice_channel: Option<Uuid>,
    starts_at: Option<OffsetDateTime>,
    told_at: Option<OffsetDateTime>,
}

/// What the events of the messages `ids` are to `viewer`. The voice channel only if they
/// can read that one too; a reminder only while its date is on or coming.
pub(super) async fn mine_of(
    conn: &mut PgConnection,
    viewer: UserId,
    ids: &[Uuid],
) -> Result<HashMap<MessageId, MyEventDto>, AppError> {
    const SQL: &str = concat!(
        "SELECT e.message_id, coalesce(p.interested, false) AS interested, \
             coalesce(p.remind, 'ten_minutes') AS remind, \
             ARRAY(SELECT g.day FROM channel_event_going g \
                 WHERE g.event_id = e.id AND g.user_id = $1 AND NOT g.asked_again \
                 ORDER BY g.day) AS going, \
             ARRAY(SELECT g.day FROM channel_event_going g \
                 WHERE g.event_id = e.id AND g.user_id = $1 AND g.asked_again \
                 ORDER BY g.day) AS asked_again, \
             (SELECT c.id FROM channels c WHERE c.id = e.voice_channel_id AND ",
        readable_predicate!("$1"),
        ") AS voice_channel, told.starts_at, told.told_at \
         FROM channel_events e \
         LEFT JOIN channel_event_people p ON p.event_id = e.id AND p.user_id = $1 \
         LEFT JOIN LATERAL (SELECT r.starts_at, r.told_at FROM channel_event_reminders r \
             JOIN channel_event_dates d ON d.event_id = r.event_id AND d.starts_at = r.starts_at \
             WHERE r.event_id = e.id AND r.user_id = $1 AND r.told_at IS NOT NULL \
             AND r.put_away_at IS NULL AND e.cancelled_at IS NULL AND d.ends_at > now() AND ",
        comes!(),
        " ORDER BY r.starts_at LIMIT 1) told ON true WHERE e.message_id = ANY($2)"
    );
    let rows: Vec<MineRow> = sqlx::query_as(SQL)
        .bind(viewer.as_uuid())
        .bind(ids)
        .fetch_all(conn)
        .await?;
    let mine = |r: MineRow| MyEventDto {
        interested: r.interested,
        // An unknown spelling can't be stored (a CHECK).
        remind: RemindBefore::parse(&r.remind).unwrap_or_default(),
        going: r.going.into_iter().map(EventDay).collect(),
        asked_again: r.asked_again.into_iter().map(EventDay).collect(),
        voice_channel: r.voice_channel.map(ChannelId::from_uuid),
        reminder: (r.starts_at.zip(r.told_at))
            .map(|(starts_at, since)| EventReminderDto { starts_at, since }),
    };
    Ok(rows
        .into_iter()
        .map(|r| (MessageId::from_uuid(r.message_id), mine(r)))
        .collect())
}

/// Everyone going to `event` in `channel` on `day`, in the order they said so, for
/// `viewer`, who must be able to read the channel.
pub async fn going(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    event: ChannelEventId,
    day: Date,
) -> Result<Vec<UserDto>, AppError> {
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let there: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM channel_events e JOIN channel_event_dates d \
         ON d.event_id = e.id WHERE e.id = $1 AND e.channel_id = $2 AND d.day = $3)",
    )
    .bind(event.as_uuid())
    .bind(channel.as_uuid())
    .bind(day)
    .fetch_one(&mut *conn)
    .await?;
    if !there {
        return Err(AppError::NotFound);
    }
    const SQL: &str = concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot \
         FROM channel_event_going g JOIN users u ON u.id = g.user_id \
         JOIN channel_events e ON e.id = g.event_id \
         WHERE g.event_id = $1 AND g.day = $2 AND NOT g.asked_again AND ",
        still_belongs!("g.user_id"),
        " ORDER BY g.said_at, g.user_id LIMIT $3"
    );
    let people: Vec<StoredPerson> = sqlx::query_as(SQL)
        .bind(event.as_uuid())
        .bind(day)
        .bind(MAX_GOING_LISTED)
        .fetch_all(&mut *conn)
        .await?;
    Ok(people.into_iter().map(UserDto::from).collect())
}

/// Someone's answer to an event, as an export lists it: which event, not its words, which
/// another person may have written.
#[derive(Debug, Serialize)]
pub struct Exported {
    channel_id: Uuid,
    message_id: Uuid,
    interested: bool,
    remind: String,
    /// Every date they said yes to, also one that moved since.
    going: Vec<EventDay>,
}

/// Every answer of `owner`'s to an event in a channel they can read now, for their export.
pub async fn for_export(pool: &PgPool, owner: UserId) -> Result<Vec<Exported>, AppError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        channel_id: Uuid,
        message_id: Uuid,
        interested: bool,
        remind: String,
        going: Vec<Date>,
    }
    const SQL: &str = concat!(
        "SELECT e.channel_id, e.message_id, p.interested, p.remind, \
             ARRAY(SELECT g.day FROM channel_event_going g \
                 WHERE g.event_id = e.id AND g.user_id = $1 ORDER BY g.day) AS going \
         FROM channel_event_people p JOIN channel_events e ON e.id = p.event_id \
         JOIN channels c ON c.id = e.channel_id WHERE p.user_id = $1 AND ",
        readable_predicate!("$1"),
        " ORDER BY e.created_at, e.id"
    );
    let rows: Vec<Row> = sqlx::query_as(SQL)
        .bind(owner.as_uuid())
        .fetch_all(pool)
        .await?;
    let exported = |r: Row| Exported {
        channel_id: r.channel_id,
        message_id: r.message_id,
        interested: r.interested,
        remind: r.remind,
        going: r.going.into_iter().map(EventDay).collect(),
    };
    Ok(rows.into_iter().map(exported).collect())
}

/// Hold `who`'s membership of `workspace` until `tx` ends, so what's written for them there
/// doesn't outlive it: `NotFound` if they left meanwhile.
pub(super) async fn hold_membership(
    tx: &mut PgConnection,
    who: UserId,
    workspace: Uuid,
) -> Result<(), AppError> {
    let held: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR KEY SHARE",
    )
    .bind(workspace)
    .bind(who.as_uuid())
    .fetch_optional(tx)
    .await?;
    held.map(|_| ()).ok_or(AppError::NotFound)
}
