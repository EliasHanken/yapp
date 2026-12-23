//! What events need done now and then, at start-up and once a day: their moments worked
//! out again, in case a country changed its clocks, and those long past removed.

use std::time::Duration;

use sqlx::PgPool;
use time::{Date, OffsetDateTime, Time};
use uuid::Uuid;
use yapp_domain::{ChannelEventId, ChannelId, EventTime, MessageId, ZoneName};
use yapp_protocol::channel_events::EventChange;
use yapp_protocol::gateway::ServerFrame;

use super::reminders::{self, Again};
use super::{store, times};
use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Audience;
use crate::messaging;

/// How often, by default.
pub const UPKEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Days an event is kept after it ended. Its message stays, with its line of text.
const KEPT_DAYS: i32 = 30;

/// Do it now, and then every [`UPKEEP_EVERY`] until shutdown.
pub fn spawn_upkeep(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(UPKEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = work_out_again(&state).await {
                tracing::warn!(error = %e, "working out events' times again failed");
            }
            if let Err(e) = tidy(&state.pool).await {
                tracing::warn!(error = %e, "removing past events failed");
            }
        }
    });
}

/// Remove events that ended long ago; how many.
pub async fn tidy(pool: &PgPool) -> Result<u64, AppError> {
    let gone = sqlx::query(
        "DELETE FROM channel_events e WHERE NOT EXISTS (SELECT 1 FROM channel_event_dates d \
         WHERE d.event_id = e.id AND d.ends_at > now() - make_interval(days => $1))",
    )
    .bind(KEPT_DAYS)
    .execute(pool)
    .await?;
    Ok(gone.rows_affected())
}

/// A date still ahead, with what was written.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Ahead {
    event_id: Uuid,
    channel_id: Uuid,
    message_id: Uuid,
    day: Date,
    clock: Time,
    zone: String,
    starts_at: OffsetDateTime,
}

/// Work out the moment of every date ahead again from what was written, by the zone rules
/// this server has now, and move those that differ. Those going still are: it's the same
/// time on the clock, which is what they said yes to. How many moved.
pub async fn work_out_again(state: &AppState) -> Result<usize, AppError> {
    let ahead: Vec<Ahead> = sqlx::query_as(
        "SELECT d.event_id, e.channel_id, e.message_id, d.day, e.clock, e.zone, d.starts_at \
         FROM channel_event_dates d JOIN channel_events e ON e.id = d.event_id \
         WHERE d.starts_at > now() AND e.cancelled_at IS NULL",
    )
    .fetch_all(&state.pool)
    .await?;
    let mut moved = 0;
    for date in ahead {
        // One failing doesn't hold up the rest.
        match move_if_changed(state, &date).await {
            Ok(true) => moved += 1,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(error = %e, event = %date.event_id, "an event's time wasn't worked out again")
            }
        }
    }
    Ok(moved)
}

async fn move_if_changed(state: &AppState, date: &Ahead) -> Result<bool, AppError> {
    let now = times::moment(&EventTime {
        day: date.day,
        clock: date.clock,
        zone: ZoneName::parse(&date.zone)?,
    })?;
    if now == date.starts_at {
        return Ok(false);
    }
    let channel = ChannelId::from_uuid(date.channel_id);
    let message = MessageId::from_uuid(date.message_id);
    let mut tx = state.pool.begin().await?;
    let rev = messaging::next_rev(&mut tx, channel).await?;
    // Only if nobody changed it since it was read.
    let same = sqlx::query(
        "UPDATE channel_event_dates d SET starts_at = $4, \
             ends_at = $4 + make_interval(mins => e.minutes) \
         FROM channel_events e WHERE e.id = d.event_id AND d.event_id = $1 AND d.day = $2 \
         AND d.starts_at = $3 AND e.clock = $5 AND e.zone = $6",
    )
    .bind(date.event_id)
    .bind(date.day)
    .bind(date.starts_at)
    .bind(now)
    .bind(date.clock)
    .bind(&date.zone)
    .execute(&mut *tx)
    .await?;
    if same.rows_affected() == 0 {
        return Ok(false);
    }
    let event = ChannelEventId::from_uuid(date.event_id);
    reminders::plan(&mut tx, event, None, Again::No).await?;
    messaging::take_rev(&mut tx, channel, message, rev).await?;
    let (event, rev) = store::of_message(&mut tx, message).await?;
    tx.commit().await?;
    let frame = ServerFrame::EventChanged(Box::new(EventChange {
        channel_id: channel,
        message_id: message,
        rev,
        event,
    }));
    state.hub.publish_to(channel, &frame, Audience::Events);
    Ok(true)
}
