//! Making, changing and cancelling an event. Each is one transaction under the channel's
//! row, and so is telling those who had answered.

use sqlx::{PgConnection, PgPool};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{
    ChannelEventId, ChannelId, EventMinutes, EventName, EventText, EventTime,
    MAX_EVENTS_PER_PERSON, MAX_EVENTS_PER_WORKSPACE, MAX_SCHEDULE_AHEAD, MessageId, Power, UserId,
    WorkspaceId, ZoneName,
};
use yapp_protocol::channel_events::EventInput;
use yapp_protocol::http::{AuditAction, MessageDto};

use super::store::answered;
use super::{reminders, settings, store, times};
use crate::authz;
use crate::error::AppError;
use crate::inbox::{self, EventNews};
use crate::messaging;
use crate::moderation;
use crate::peace;
use crate::standing::Standing;
use crate::word_filter;

/// What someone filled in about an event, checked, with the moment it says.
#[derive(Debug, Clone)]
pub struct CheckedEvent {
    pub name: EventName,
    pub text: EventText,
    pub written: EventTime,
    pub starts_at: OffsetDateTime,
    pub minutes: EventMinutes,
    pub voice_channel: Option<ChannelId>,
}

impl CheckedEvent {
    pub fn parse(input: &EventInput) -> Result<CheckedEvent, AppError> {
        let zone = ZoneName::parse(&input.starts.zone).and_then(|z| times::known_zone(&z))?;
        let written = EventTime {
            day: input.starts.day,
            clock: input.starts.clock,
            zone,
        };
        Ok(CheckedEvent {
            name: EventName::parse(&input.name)?,
            text: EventText::parse(&input.text)?,
            starts_at: times::moment(&written)?,
            written,
            minutes: EventMinutes::new(input.minutes)?,
            voice_channel: input.voice_channel,
        })
    }

    /// The message it's shown by, as text: what apps that don't show events read.
    pub fn line(&self) -> String {
        self.written.line(&self.name)
    }

    fn ends_at(&self) -> OffsetDateTime {
        self.starts_at + Duration::minutes(i64::from(self.minutes.get()))
    }

    fn minutes_stored(&self) -> i32 {
        i32::try_from(self.minutes.get()).unwrap_or(i32::MAX)
    }

    /// It starts ahead of now, and within a year.
    fn ensure_ahead(&self) -> Result<(), AppError> {
        let now = OffsetDateTime::now_utc();
        let refuse = |why: &str| Err(AppError::InvalidRequest(why.to_owned()));
        if self.starts_at <= now {
            refuse("that time has passed")
        } else if self.starts_at > now + MAX_SCHEDULE_AHEAD {
            refuse("an event can be at most a year ahead")
        } else {
            Ok(())
        }
    }

    /// Its voice channel, if it has one, is one of `workspace`'s that `who` can see, and
    /// stays: a temporary room would be gone by then.
    async fn ensure_voice(
        &self,
        conn: &mut PgConnection,
        who: UserId,
        workspace: WorkspaceId,
    ) -> Result<(), AppError> {
        let Some(channel) = self.voice_channel else {
            return Ok(());
        };
        let there: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM channels WHERE id = $1 AND workspace_id = $2 \
             AND medium = 'voice' AND NOT is_room)",
        )
        .bind(channel.as_uuid())
        .bind(workspace.as_uuid())
        .fetch_one(&mut *conn)
        .await?;
        match there && authz::can_read(conn, who, channel).await? {
            true => Ok(()),
            false => Err(AppError::InvalidRequest(
                "that isn't a voice channel you can use here".into(),
            )),
        }
    }
}

/// Hold the workspace of `channel` until `tx` ends, so its events are counted one maker at
/// a time. Before the channel, as everywhere ([`crate::db::lock_channel`]).
pub(crate) async fn lock_workspace(
    tx: &mut PgConnection,
    channel: ChannelId,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT 1 FROM workspaces WHERE id = (SELECT workspace_id FROM channels WHERE id = $1) \
         FOR NO KEY UPDATE",
    )
    .bind(channel.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

/// Make `event` with the new `message` by `author` in `channel`, in the post's
/// transaction, which has checked that they may post there and holds the workspace
/// ([`lock_workspace`]). Its maker starts out interested, so they're reminded too.
pub(crate) async fn create(
    tx: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
    message: MessageId,
    event: &CheckedEvent,
) -> Result<(), AppError> {
    let (workspace, takes_events): (Option<Uuid>, bool) = sqlx::query_as(
        "SELECT workspace_id, medium <> 'forum' AND NOT is_room FROM channels WHERE id = $1",
    )
    .bind(channel.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let Some(workspace) = workspace
        .filter(|_| takes_events)
        .map(WorkspaceId::from_uuid)
    else {
        return Err(AppError::InvalidRequest(
            "events are for a workspace's channels, not for conversations, forums or \
             temporary rooms"
                .into(),
        ));
    };
    let standing = Standing::of(&mut *tx, author, workspace).await?;
    if !settings::who_makes(&mut *tx, workspace)
        .await?
        .include(standing.who())
    {
        return Err(AppError::Forbidden);
    }
    event.ensure_ahead()?;
    event.ensure_voice(&mut *tx, author, workspace).await?;
    ensure_room_for_more(&mut *tx, author, workspace).await?;
    store::hold_membership(&mut *tx, author, workspace.as_uuid()).await?;
    let id = ChannelEventId::new();
    sqlx::query(
        "INSERT INTO channel_events (id, workspace_id, channel_id, message_id, name, text, \
         day, clock, zone, minutes, voice_channel_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(channel.as_uuid())
    .bind(message.as_uuid())
    .bind(event.name.as_str())
    .bind(event.text.as_str())
    .bind(event.written.day)
    .bind(event.written.clock)
    .bind(event.written.zone.as_str())
    .bind(event.minutes_stored())
    .bind(event.voice_channel.map(|c| c.as_uuid()))
    .execute(&mut *tx)
    .await?;
    insert_date(&mut *tx, id, event).await?;
    sqlx::query(
        "INSERT INTO channel_event_people (event_id, user_id, workspace_id, interested) \
         VALUES ($1, $2, $3, true)",
    )
    .bind(id.as_uuid())
    .bind(author.as_uuid())
    .bind(workspace.as_uuid())
    .execute(&mut *tx)
    .await?;
    reminders::plan(tx, id, Some(author), reminders::Again::No).await
}

/// `Conflict` if `author` or `workspace` has as many events coming up as they may. Those
/// cancelled don't count.
async fn ensure_room_for_more(
    tx: &mut PgConnection,
    author: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    let (theirs, all): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE m.author_id = $2), count(*) \
         FROM channel_events e JOIN messages m ON m.id = e.message_id \
         WHERE e.workspace_id = $1 AND e.cancelled_at IS NULL AND EXISTS \
             (SELECT 1 FROM channel_event_dates d WHERE d.event_id = e.id AND d.ends_at > now())",
    )
    .bind(workspace.as_uuid())
    .bind(author.as_uuid())
    .fetch_one(tx)
    .await?;
    if theirs >= MAX_EVENTS_PER_PERSON {
        return Err(AppError::Conflict(
            "you have 10 events coming up here, the most one person may",
        ));
    }
    if all >= MAX_EVENTS_PER_WORKSPACE {
        return Err(AppError::Conflict(
            "this workspace has 100 events coming up, the most it may",
        ));
    }
    Ok(())
}

async fn insert_date(
    tx: &mut PgConnection,
    id: ChannelEventId,
    event: &CheckedEvent,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO channel_event_dates (event_id, day, starts_at, ends_at) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(id.as_uuid())
    .bind(event.written.day)
    .bind(event.starts_at)
    .bind(event.ends_at())
    .execute(tx)
    .await?;
    Ok(())
}

/// An event about to change, its channel's row held.
struct Changing {
    message: MessageId,
    maker: UserId,
    workspace: WorkspaceId,
    /// The revision its message takes.
    rev: i64,
    version: u32,
    cancelled: bool,
    voice_channel: Option<ChannelId>,
    starts_at: OffsetDateTime,
    over: bool,
}

/// Hold `channel` and find `event` there, for `actor` to change: its maker, or someone who
/// manages events and outranks its maker, if they may write there now: it's a message saying
/// something new. `NotFound` to whoever can't read the channel.
async fn lock(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    event: ChannelEventId,
) -> Result<Changing, AppError> {
    let message = message_of(&mut *tx, channel, event).await?;
    let found = messaging::lock_for_change(&mut *tx, actor, channel, message).await?;
    #[derive(sqlx::FromRow)]
    struct Row {
        workspace_id: Uuid,
        version: i32,
        cancelled: bool,
        voice_channel_id: Option<Uuid>,
        starts_at: OffsetDateTime,
        over: bool,
    }
    // It may have gone with its message while the channel was waited for.
    let row: Option<Row> = sqlx::query_as(
        "SELECT e.workspace_id, e.version, e.cancelled_at IS NOT NULL AS cancelled, \
         e.voice_channel_id, d.starts_at, d.ends_at <= now() AS over \
         FROM channel_events e JOIN channel_event_dates d ON d.event_id = e.id WHERE e.id = $1",
    )
    .bind(event.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or(AppError::NotFound)?;
    let workspace = WorkspaceId::from_uuid(row.workspace_id);
    if found.author != actor {
        messaging::may_on_author(&mut *tx, actor, &found, Power::ManageEvents).await?;
    }
    authz::ensure_can_post(&mut *tx, actor, channel).await?;
    peace::ensure_may_act(&mut *tx, actor, channel).await?;
    Ok(Changing {
        message,
        maker: found.author,
        workspace,
        rev: found.rev,
        version: u32::try_from(row.version).unwrap_or(0),
        cancelled: row.cancelled,
        voice_channel: row.voice_channel_id.map(ChannelId::from_uuid),
        starts_at: row.starts_at,
        over: row.over,
    })
}

/// The message `event` in `channel` is shown by. Says nothing of who may see it.
pub(super) async fn message_of(
    conn: &mut PgConnection,
    channel: ChannelId,
    event: ChannelEventId,
) -> Result<MessageId, AppError> {
    let message: Option<Uuid> = sqlx::query_scalar(
        "SELECT message_id FROM channel_events WHERE id = $1 AND channel_id = $2",
    )
    .bind(event.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    message.map(MessageId::from_uuid).ok_or(AppError::NotFound)
}

/// An event's message after a change, and whose Activity says so.
pub(super) struct Changed {
    pub message: MessageDto,
    pub inboxes: Vec<UserId>,
}

/// Make `event` what `new` says, as `actor`, who saw it at `version`. A new moment asks
/// those going again, but for `actor`, and is told to those who had answered; anything else
/// is told to nobody.
pub(super) async fn change(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    event: ChannelEventId,
    version: u32,
    new: &CheckedEvent,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let found = lock(&mut tx, actor, channel, event).await?;
    if found.cancelled {
        return Err(AppError::Conflict("this event was cancelled"));
    }
    if found.over {
        return Err(AppError::Conflict("this event is over"));
    }
    if found.version != version {
        return Err(AppError::Conflict(
            "someone changed this event meanwhile: look at it again first",
        ));
    }
    let texts = [new.name.as_str(), new.text.as_str()];
    word_filter::screen(&mut tx, actor, channel, &texts, false).await?;
    new.ensure_voice(&mut tx, actor, found.workspace).await?;
    let voice_channel = match new.voice_channel {
        // Not told which one it is, `actor` can't have meant to take it off.
        None => unseen_voice(&mut tx, actor, found.voice_channel).await?,
        named => named,
    };
    let moved = new.starts_at != found.starts_at;
    let answered = match moved {
        true => {
            new.ensure_ahead()?;
            who_answered(&mut tx, event).await?
        }
        false => Vec::new(),
    };
    sqlx::query(
        "UPDATE channel_events SET name = $2, text = $3, day = $4, clock = $5, zone = $6, \
         minutes = $7, voice_channel_id = $8, version = version + 1 WHERE id = $1",
    )
    .bind(event.as_uuid())
    .bind(new.name.as_str())
    .bind(new.text.as_str())
    .bind(new.written.day)
    .bind(new.written.clock)
    .bind(new.written.zone.as_str())
    .bind(new.minutes_stored())
    .bind(voice_channel.map(|c| c.as_uuid()))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE channel_event_dates SET day = $2, starts_at = $3, ends_at = $4 \
         WHERE event_id = $1",
    )
    .bind(event.as_uuid())
    .bind(new.written.day)
    .bind(new.starts_at)
    .bind(new.ends_at())
    .execute(&mut *tx)
    .await?;
    if moved {
        // They said yes to another time: they don't count until they say it again, and
        // what becomes of it stays news to them. Whoever moved it chose this one.
        sqlx::query(
            "UPDATE channel_event_going SET asked_again = true \
             WHERE event_id = $1 AND user_id <> $2",
        )
        .bind(event.as_uuid())
        .bind(actor.as_uuid())
        .execute(&mut *tx)
        .await?;
        reminders::plan(&mut tx, event, None, reminders::Again::No).await?;
    }
    let news = moved.then_some((EventNews::Moved, new.starts_at));
    let action = AuditAction::EventChanged;
    finish(
        tx,
        actor,
        channel,
        found,
        new.line(),
        action,
        news,
        answered,
    )
    .await
}

/// `channel`, an event's voice channel, if `who` can't see it.
async fn unseen_voice(
    tx: &mut PgConnection,
    who: UserId,
    channel: Option<ChannelId>,
) -> Result<Option<ChannelId>, AppError> {
    Ok(match channel {
        Some(channel) if !authz::can_read(tx, who, channel).await? => Some(channel),
        _ => None,
    })
}

/// Cancel `event` as `actor`; those who had answered are told. Cancelling one again
/// changes nothing.
pub(super) async fn cancel(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    event: ChannelEventId,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let found = lock(&mut tx, actor, channel, event).await?;
    if found.cancelled {
        let mut message = messaging::by_ids(&mut tx, &[found.message.as_uuid()]).await?;
        return Ok(Changed {
            message: message.remove(&found.message).ok_or(AppError::NotFound)?,
            inboxes: Vec::new(),
        });
    }
    if found.over {
        return Err(AppError::Conflict("this event is over"));
    }
    let answered = who_answered(&mut tx, event).await?;
    sqlx::query(
        "UPDATE channel_events SET cancelled_at = now(), version = version + 1 WHERE id = $1",
    )
    .bind(event.as_uuid())
    .execute(&mut *tx)
    .await?;
    reminders::plan(&mut tx, event, None, reminders::Again::No).await?;
    let body: String = sqlx::query_scalar("SELECT body FROM messages WHERE id = $1")
        .bind(found.message.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    let line = format!("Cancelled: {body}");
    let news = Some((EventNews::Cancelled, found.starts_at));
    let action = AuditAction::EventCancelled;
    finish(tx, actor, channel, found, line, action, news, answered).await
}

/// What a change and a cancelling end with: the message says it in `line`, the audit log
/// has it if the event was someone else's, those who had `answered` are told the `news`,
/// but for `actor`, and it's committed.
#[allow(clippy::too_many_arguments)]
async fn finish(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    actor: UserId,
    channel: ChannelId,
    found: Changing,
    line: String,
    action: AuditAction,
    news: Option<(EventNews, OffsetDateTime)>,
    mut answered: Vec<UserId>,
) -> Result<Changed, AppError> {
    let message = messaging::rewrite(&mut tx, channel, found.message, found.rev, &line).await?;
    if found.maker != actor {
        // Where, never what: its name may be the reason.
        let place = moderation::name_in_log(&mut tx, channel).await?;
        let (ws, maker) = (found.workspace, Some(found.maker));
        moderation::record_in_channel(&mut tx, ws, actor, action, maker, &place, channel).await?;
    }
    answered.retain(|who| *who != actor);
    let inboxes = match news {
        Some((news, at)) => {
            inbox::event_news(&mut tx, channel, found.message, &answered, news, at).await?
        }
        None => Vec::new(),
    };
    tx.commit().await?;
    Ok(Changed { message, inboxes })
}

/// Those who answered `event` for a date that isn't over, asked again since or not: what
/// happens to it is news to them.
async fn who_answered(
    tx: &mut PgConnection,
    event: ChannelEventId,
) -> Result<Vec<UserId>, AppError> {
    const SQL: &str = concat!(
        "SELECT DISTINCT p.user_id FROM channel_events e \
         JOIN channel_event_people p ON p.event_id = e.id \
         JOIN channel_event_dates d ON d.event_id = e.id \
         WHERE e.id = $1 AND d.ends_at > now() AND ",
        answered!()
    );
    let people: Vec<Uuid> = sqlx::query_scalar(SQL)
        .bind(event.as_uuid())
        .fetch_all(tx)
        .await?;
    Ok(people.into_iter().map(UserId::from_uuid).collect())
}

/// An event going with its message: whom to tell, and when it would have been.
pub(crate) struct Going {
    who: Vec<UserId>,
    at: OffsetDateTime,
}

/// `message` is about to be deleted by `actor`, its channel's row held: its event goes
/// with it, if it has one. Whoever had answered would turn up to nothing, so they're to be
/// told ([`Going::tell`]) once the message is empty; of a cancelled one, those who haven't
/// finished the line that said so, as that goes with the message. One that's over is no
/// news.
pub(crate) async fn before_message_goes(
    tx: &mut PgConnection,
    actor: UserId,
    message: MessageId,
) -> Result<Option<Going>, AppError> {
    let found: Option<(Uuid, OffsetDateTime, bool, bool)> = sqlx::query_as(
        "SELECT e.id, d.starts_at, d.ends_at <= now(), e.cancelled_at IS NOT NULL \
         FROM channel_events e \
         JOIN channel_event_dates d ON d.event_id = e.id WHERE e.message_id = $1 \
         ORDER BY d.ends_at <= now(), d.starts_at LIMIT 1",
    )
    .bind(message.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((event, at, over, cancelled)) = found else {
        return Ok(None);
    };
    let mut who = match (over, cancelled) {
        (true, _) => Vec::new(),
        (false, true) => inbox::unfinished_cancelling(&mut *tx, message).await?,
        (false, false) => who_answered(&mut *tx, ChannelEventId::from_uuid(event)).await?,
    };
    who.retain(|w| *w != actor);
    sqlx::query("DELETE FROM channel_events WHERE id = $1")
        .bind(event)
        .execute(tx)
        .await?;
    Ok(Some(Going { who, at }))
}

impl Going {
    /// Tell them it's off, without a word of what it said; whose Activity says so.
    pub(crate) async fn tell(
        self,
        tx: &mut PgConnection,
        channel: ChannelId,
        message: MessageId,
    ) -> Result<Vec<UserId>, AppError> {
        inbox::event_news(tx, channel, message, &self.who, EventNews::Removed, self.at).await
    }
}

/// An event's message isn't edited as text: its line would say one thing and its card
/// another.
pub(crate) async fn refuse_edit(tx: &mut PgConnection, message: MessageId) -> Result<(), AppError> {
    let shows_one: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM channel_events WHERE message_id = $1)")
            .bind(message.as_uuid())
            .fetch_one(tx)
            .await?;
    match shows_one {
        true => Err(AppError::InvalidRequest(
            "this message shows an event: change the event instead".into(),
        )),
        false => Ok(()),
    }
}
