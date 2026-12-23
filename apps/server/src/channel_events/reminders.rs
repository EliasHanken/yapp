//! Reminding those who answered an event before it starts, from the scheduled messages'
//! loop. What to tell and when is a row of its own ([`plan`]), and each is decided in one
//! transaction with that row held ([`tell_due`]): told, or dropped if it's no longer
//! theirs to hear. So nobody hears one twice, whatever runs at the same time or stops
//! halfway. One that comes late, because the server was down, is told while the event
//! runs and never after it.

use std::collections::BTreeSet;

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelEventId, ChannelId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::store::answered;
use crate::app::AppState;
use crate::authz;
use crate::error::AppError;
use crate::hub::Audience;

/// The most decided in one round; the rest wait for the next.
const BATCH: i64 = 100;

/// Whether someone who was told already may be told again, for the same moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Again {
    /// They asked to be told at another time.
    Yes,
    No,
}

/// Plan the reminders of `event` anew, for `who` or for everyone who answered it: one for
/// each date they come to, at the time they chose. Where that has passed already, at the
/// next one still ahead: someone who wants a day's notice of an evening that's in three
/// hours hears an hour before. The times are hours, not calendar days: a day before is 24
/// hours, also when the clocks change.
pub(super) async fn plan(
    tx: &mut PgConnection,
    event: ChannelEventId,
    who: Option<UserId>,
    again: Again,
) -> Result<(), AppError> {
    let who = who.map(|w| w.as_uuid());
    sqlx::query(
        "DELETE FROM channel_event_reminders WHERE event_id = $1 \
         AND ($2::uuid IS NULL OR user_id = $2) AND told_at IS NULL",
    )
    .bind(event.as_uuid())
    .bind(who)
    .execute(&mut *tx)
    .await?;
    const SQL: &str = concat!(
        "INSERT INTO channel_event_reminders AS r (event_id, user_id, starts_at, remind_at) \
         SELECT e.id, p.user_id, d.starts_at, soonest.remind_at \
         FROM channel_events e \
         JOIN channel_event_people p ON p.event_id = e.id \
         JOIN channel_event_dates d ON d.event_id = e.id \
         CROSS JOIN LATERAL (SELECT min(d.starts_at - make_interval(mins => b.mins)) AS remind_at \
             FROM unnest(ARRAY[0, 10, 60, 1440]) AS b(mins) \
             WHERE b.mins <= CASE p.remind WHEN 'day' THEN 1440 WHEN 'hour' THEN 60 ELSE 10 END \
             AND d.starts_at - make_interval(mins => b.mins) > now()) soonest \
         WHERE e.id = $1 AND ($2::uuid IS NULL OR p.user_id = $2) \
         AND e.cancelled_at IS NULL AND p.remind <> 'never' \
         AND soonest.remind_at IS NOT NULL AND ",
        answered!(),
        " ON CONFLICT (event_id, user_id, starts_at) DO UPDATE \
         SET remind_at = excluded.remind_at, told_at = NULL, put_away_at = NULL \
         WHERE $3 AND r.remind_at <> excluded.remind_at"
    );
    sqlx::query(SQL)
        .bind(event.as_uuid())
        .bind(who)
        .bind(again == Again::Yes)
        .execute(tx)
        .await?;
    Ok(())
}

/// Decide every reminder whose time has come, and tell their owners' devices.
pub async fn tell_due(state: &AppState) -> Result<(), AppError> {
    let waiting: Vec<(Uuid, Uuid, OffsetDateTime)> = sqlx::query_as(
        "SELECT event_id, user_id, starts_at FROM channel_event_reminders \
         WHERE told_at IS NULL AND remind_at <= now() ORDER BY remind_at LIMIT $1",
    )
    .bind(BATCH)
    .fetch_all(&state.pool)
    .await?;
    let mut told = BTreeSet::new();
    for reminder in waiting {
        // One failing doesn't hold up the rest; it's tried again next round.
        match decide(&state.pool, reminder).await {
            Ok(true) => {
                told.insert(UserId::from_uuid(reminder.1));
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "deciding an event's reminder failed"),
        }
    }
    for owner in told {
        announce(state, owner);
    }
    Ok(())
}

/// Tell one reminder, or drop it; whether it was told. It isn't if it was changed
/// meanwhile, the event is over or cancelled, or its owner no longer comes or can't read
/// the channel now.
async fn decide(
    pool: &PgPool,
    (event, owner, starts_at): (Uuid, Uuid, OffsetDateTime),
) -> Result<bool, AppError> {
    const SQL: &str = concat!(
        "SELECT e.channel_id, e.cancelled_at IS NULL AND EXISTS \
             (SELECT 1 FROM channel_event_dates d WHERE d.event_id = e.id \
              AND d.starts_at = r.starts_at AND d.ends_at > now() AND ",
        answered!(),
        ") FROM channel_event_reminders r JOIN channel_events e ON e.id = r.event_id \
         JOIN channel_event_people p ON p.event_id = r.event_id AND p.user_id = r.user_id \
         WHERE r.event_id = $1 AND r.user_id = $2 AND r.starts_at = $3 \
         AND r.told_at IS NULL AND r.remind_at <= now() FOR UPDATE OF r SKIP LOCKED"
    );
    let mut tx = pool.begin().await?;
    let found: Option<(Uuid, bool)> = sqlx::query_as(SQL)
        .bind(event)
        .bind(owner)
        .bind(starts_at)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((channel, wanted)) = found else {
        return Ok(false);
    };
    let (reader, channel) = (UserId::from_uuid(owner), ChannelId::from_uuid(channel));
    let tell = wanted && authz::can_read(&mut tx, reader, channel).await?;
    let sql = match tell {
        true => {
            "UPDATE channel_event_reminders SET told_at = now() \
             WHERE event_id = $1 AND user_id = $2 AND starts_at = $3"
        }
        false => {
            "DELETE FROM channel_event_reminders \
             WHERE event_id = $1 AND user_id = $2 AND starts_at = $3"
        }
    };
    sqlx::query(sql)
        .bind(event)
        .bind(owner)
        .bind(starts_at)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(tell)
}

/// `owner` has seen the reminder of `event`: put it away, on all their devices. Whether
/// there was one.
pub(super) async fn put_away(
    pool: &PgPool,
    owner: UserId,
    event: ChannelEventId,
) -> Result<bool, AppError> {
    let put = sqlx::query(
        "UPDATE channel_event_reminders SET put_away_at = now() WHERE event_id = $1 \
         AND user_id = $2 AND told_at IS NOT NULL AND put_away_at IS NULL",
    )
    .bind(event.as_uuid())
    .bind(owner.as_uuid())
    .execute(pool)
    .await?;
    Ok(put.rows_affected() > 0)
}

/// Tell `owner`'s devices that show events that what events are to them changed. The frame
/// says nothing else: each device reads the list again.
pub(super) fn announce(state: &AppState, owner: UserId) {
    let frame = ServerFrame::EventsChanged;
    state.hub.send_to_user_as(owner, &frame, Audience::Events);
}
