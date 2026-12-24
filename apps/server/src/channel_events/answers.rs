//! What people say about an event: Interested, about the event and theirs alone, and
//! Going, about one date and shown to everyone who reads the channel.

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use time::{Date, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{ChannelEventId, ChannelId, MessageId, RemindBefore, UserId};
use yapp_protocol::channel_events::EventDto;

use super::making::message_of;
use super::reminders::{self, Again};
use super::store;
use crate::error::AppError;
use crate::messaging;
use crate::peace;

/// An event after someone's answer.
pub(super) struct Answered {
    /// With `mine`, as whoever answered sees it.
    pub event: EventDto,
    /// Its message's revision.
    pub rev: u64,
    /// Whether what others see changed.
    pub seen_by_all: bool,
}

/// An event being answered, its channel's row held.
struct Answering {
    message: MessageId,
    workspace: Uuid,
    rev: i64,
    cancelled: bool,
}

/// Hold `channel` and find `event` there; `NotFound` to whoever can't read it.
async fn lock(
    tx: &mut PgConnection,
    who: UserId,
    channel: ChannelId,
    event: ChannelEventId,
) -> Result<Answering, AppError> {
    let message = message_of(&mut *tx, channel, event).await?;
    let found = messaging::lock_for_change(&mut *tx, who, channel, message).await?;
    // It may have gone with its message while the channel was waited for.
    let row: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT workspace_id, cancelled_at IS NOT NULL FROM channel_events WHERE id = $1",
    )
    .bind(event.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (workspace, cancelled) = row.ok_or(AppError::NotFound)?;
    store::hold_membership(tx, who, workspace).await?;
    Ok(Answering {
        message,
        workspace,
        rev: found.rev,
        cancelled,
    })
}

const CANCELLED: AppError = AppError::Conflict("this event was cancelled");
/// They answered for a time it no longer has. The app says it to people as it is.
const MOVED: AppError =
    AppError::Conflict("this event has a new time, so answer again for that one");

/// Say whether `who` is interested in `event`, and how long before it they want to be
/// reminded of the dates they come to.
pub(super) async fn interest(
    pool: &PgPool,
    who: UserId,
    channel: ChannelId,
    event: ChannelEventId,
    interested: bool,
    remind: RemindBefore,
) -> Result<Answered, AppError> {
    let mut tx = pool.begin().await?;
    let found = lock(&mut tx, who, channel, event).await?;
    if interested && found.cancelled {
        return Err(CANCELLED);
    }
    let before: Option<String> = sqlx::query_scalar(
        "SELECT remind FROM channel_event_people WHERE event_id = $1 AND user_id = $2",
    )
    .bind(event.as_uuid())
    .bind(who.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO channel_event_people (event_id, user_id, workspace_id, interested, remind) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (event_id, user_id) \
         DO UPDATE SET interested = excluded.interested, remind = excluded.remind",
    )
    .bind(event.as_uuid())
    .bind(who.as_uuid())
    .bind(found.workspace)
    .bind(interested)
    .bind(remind.as_str())
    .execute(&mut *tx)
    .await?;
    // Asked for another time, they hear at that one too if it's still ahead.
    let again = match before.is_some_and(|b| b != remind.as_str()) {
        true => Again::Yes,
        false => Again::No,
    };
    reminders::plan(&mut tx, event, Some(who), again).await?;
    finish(tx, who, channel, found, false).await
}

/// Say whether `who` is going to `event` on `day`, which started `at` when they saw it: a
/// yes is to that time and no other, a no is a no. Whoever reads the channel may, also where
/// only some roles post. Saying so is said to everyone there, so a time-out, a lockdown and
/// rules not agreed to stop it; taking it back is never stopped.
pub(super) async fn going(
    pool: &PgPool,
    who: UserId,
    channel: ChannelId,
    event: ChannelEventId,
    (day, at): (Date, OffsetDateTime),
    going: bool,
) -> Result<Answered, AppError> {
    let mut tx = pool.begin().await?;
    let found = lock(&mut tx, who, channel, event).await?;
    let date: Option<(OffsetDateTime, bool)> = sqlx::query_as(
        "SELECT starts_at, ends_at <= now() FROM channel_event_dates \
         WHERE event_id = $1 AND day = $2",
    )
    .bind(event.as_uuid())
    .bind(day)
    .fetch_optional(&mut *tx)
    .await?;
    // Moved to another day, this one is gone.
    let (starts_at, over) = date.ok_or(MOVED)?;
    let changed = match going {
        true => {
            if found.cancelled {
                return Err(CANCELLED);
            }
            if over {
                return Err(AppError::Conflict("this event is over"));
            }
            if starts_at != at {
                return Err(MOVED);
            }
            peace::ensure_may_act(&mut tx, who, channel).await?;
            say_going(&mut tx, who, event, found.workspace, day).await?
        }
        false => {
            let asked_again: Option<bool> = sqlx::query_scalar(
                "DELETE FROM channel_event_going \
                 WHERE event_id = $1 AND day = $2 AND user_id = $3 RETURNING asked_again",
            )
            .bind(event.as_uuid())
            .bind(day)
            .bind(who.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
            // Asked again, they weren't counted any more.
            asked_again == Some(false)
        }
    };
    reminders::plan(&mut tx, event, Some(who), Again::No).await?;
    finish(tx, who, channel, found, changed).await
}

/// Whether that's new: they hadn't said so, or it moved since.
async fn say_going(
    tx: &mut PgConnection,
    who: UserId,
    event: ChannelEventId,
    workspace: Uuid,
    day: Date,
) -> Result<bool, AppError> {
    sqlx::query(
        "INSERT INTO channel_event_people (event_id, user_id, workspace_id) \
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(event.as_uuid())
    .bind(who.as_uuid())
    .bind(workspace)
    .execute(&mut *tx)
    .await?;
    let said = sqlx::query(
        "INSERT INTO channel_event_going (event_id, day, user_id) VALUES ($1, $2, $3) \
         ON CONFLICT (event_id, day, user_id) DO UPDATE SET asked_again = false, said_at = now() \
         WHERE channel_event_going.asked_again",
    )
    .bind(event.as_uuid())
    .bind(day)
    .bind(who.as_uuid())
    .execute(tx)
    .await?;
    Ok(said.rows_affected() > 0)
}

/// Take the message's revision if others see something new, read the event as `who` sees
/// it, and commit.
async fn finish(
    mut tx: Transaction<'_, Postgres>,
    who: UserId,
    channel: ChannelId,
    found: Answering,
    seen_by_all: bool,
) -> Result<Answered, AppError> {
    let message = found.message;
    if seen_by_all {
        messaging::take_rev(&mut tx, channel, message, found.rev).await?;
    }
    let (mut event, rev) = store::of_message(&mut tx, message).await?;
    let mut mine = store::mine_of(&mut tx, who, &[message.as_uuid()]).await?;
    event.mine = Some(mine.remove(&message).unwrap_or_default());
    tx.commit().await?;
    Ok(Answered {
        event,
        rev,
        seen_by_all,
    })
}
