//! A profile's extras (`profile_extras.v1`): a status sentence, local time, here since
//! and a personal colour.
//!
//! They're seen by the people who see the profile ([`crate::profiles::can_see`]), and
//! only by apps that name the feature. The sentence is part of presence: it shows while
//! the person shows as connected and not invisible, changes live
//! ([`crate::presence::changed`]), and is never sent once its end has passed; a sweep
//! clears ended ones and tells watchers. Local time is off unless turned on, and turning
//! it off forgets the offset. Bios aren't word-filtered, so neither are sentences: both
//! are reported like any profile (docs/security/threat-model.md).

use std::time::Duration;

use sqlx::PgConnection;
use time::{OffsetDateTime, Time, UtcOffset};
use uuid::Uuid;
use yapp_domain::{ProfileColour, StatusText, UserId, UtcOffsetMinutes};
use yapp_protocol::http::{ProfileDto, UpdateProfileRequest};
use yapp_protocol::profile::StatusTextDto;

use crate::app::AppState;
use crate::calendar;
use crate::error::AppError;
use crate::hub::Chosen;

/// How often ended sentences are cleared. Apps stop showing one at its end by
/// themselves; this only tidies the row and tells watchers' apps that missed it.
const SWEEP_EVERY: Duration = Duration::from_secs(60);

/// A change to the extras, checked.
#[derive(Debug, Default)]
pub(crate) struct Change {
    status: Option<StatusChange>,
    local_time: Option<LocalTimeChange>,
    colour: Option<Option<ProfileColour>>,
}

#[derive(Debug)]
enum StatusChange {
    /// A new sentence, ending then (or not).
    Set(StatusText, Option<OffsetDateTime>),
    Clear,
    /// A new end for the sentence there is.
    End(Option<OffsetDateTime>),
}

#[derive(Debug)]
enum LocalTimeChange {
    On(UtcOffsetMinutes),
    Off,
    /// The clock moved (summer time) while it's on.
    Offset(UtcOffsetMinutes),
}

impl Change {
    /// Check the extras in `req`, at `now`.
    pub(crate) fn parse(req: &UpdateProfileRequest, now: OffsetDateTime) -> Result<Self, AppError> {
        let invalid = |why: &str| AppError::InvalidRequest(why.to_owned());
        let end = match req.status_clear_at {
            Some(Some(at)) => {
                let at = calendar::in_utc(at)
                    .ok_or_else(|| invalid("status_clear_at: a time that can be told in UTC"))?;
                if at <= now {
                    return Err(invalid("a status's end must be in the future"));
                }
                Some(Some(at))
            }
            end => end,
        };
        let status = match (&req.status_text, end) {
            (Some(Some(text)), end) => {
                let text =
                    StatusText::parse(text).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                Some(StatusChange::Set(text, end.flatten()))
            }
            (Some(None), _) => Some(StatusChange::Clear),
            (None, Some(end)) => Some(StatusChange::End(end)),
            (None, None) => None,
        };
        let offset = req
            .utc_offset_minutes
            .map(UtcOffsetMinutes::new)
            .transpose()
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let local_time = match (req.local_time, offset) {
            (Some(true), Some(offset)) => Some(LocalTimeChange::On(offset)),
            (Some(true), None) => {
                return Err(invalid("turning local time on needs utc_offset_minutes"));
            }
            (Some(false), None) => Some(LocalTimeChange::Off),
            (Some(false), Some(_)) => {
                return Err(invalid("local time is off: an offset can't come with it"));
            }
            (None, Some(offset)) => Some(LocalTimeChange::Offset(offset)),
            (None, None) => None,
        };
        Ok(Self {
            status,
            local_time,
            colour: req.colour,
        })
    }

    /// Store the change, in `conn`'s transaction. Returns the new choice of status and
    /// sentence, and its change counter, when the sentence changed.
    pub(crate) async fn store(
        &self,
        conn: &mut PgConnection,
        user: UserId,
        now: OffsetDateTime,
    ) -> Result<Option<(Chosen, i64)>, AppError> {
        let id = user.as_uuid();
        let chosen = match &self.status {
            None => None,
            Some(change) => Some(store_status(conn, id, change, now).await?),
        };
        match &self.local_time {
            None => {}
            Some(LocalTimeChange::On(offset)) => {
                sqlx::query(
                    "UPDATE users SET local_time = true, utc_offset_minutes = $2 WHERE id = $1",
                )
                .bind(id)
                .bind(offset.minutes())
                .execute(&mut *conn)
                .await?;
            }
            Some(LocalTimeChange::Off) => {
                sqlx::query(
                    "UPDATE users SET local_time = false, utc_offset_minutes = NULL WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *conn)
                .await?;
            }
            Some(LocalTimeChange::Offset(offset)) => {
                let moved = sqlx::query(
                    "UPDATE users SET utc_offset_minutes = $2 WHERE id = $1 AND local_time",
                )
                .bind(id)
                .bind(offset.minutes())
                .execute(&mut *conn)
                .await?
                .rows_affected();
                if moved == 0 {
                    return Err(AppError::InvalidRequest(
                        "local time is off: send local_time true with the offset".into(),
                    ));
                }
            }
        }
        if let Some(colour) = self.colour {
            sqlx::query("UPDATE users SET colour = $2 WHERE id = $1")
                .bind(id)
                .bind(colour.map(ProfileColour::as_str))
                .execute(&mut *conn)
                .await?;
        }
        Ok(chosen)
    }
}

async fn store_status(
    conn: &mut PgConnection,
    id: Uuid,
    change: &StatusChange,
    now: OffsetDateTime,
) -> Result<(Chosen, i64), AppError> {
    let row = match change {
        StatusChange::Set(text, end) => {
            sqlx::query_as(
                "UPDATE users SET status_text = $2, status_clear_at = $3, \
                 presence_rev = presence_rev + 1 WHERE id = $1 \
                 RETURNING presence, status_text, status_clear_at, presence_rev",
            )
            .bind(id)
            .bind(text.as_str())
            .bind(end)
            .fetch_one(&mut *conn)
            .await?
        }
        StatusChange::Clear => {
            sqlx::query_as(
                "UPDATE users SET status_text = NULL, status_clear_at = NULL, \
                 presence_rev = presence_rev + 1 WHERE id = $1 \
                 RETURNING presence, status_text, status_clear_at, presence_rev",
            )
            .bind(id)
            .fetch_one(&mut *conn)
            .await?
        }
        StatusChange::End(end) => sqlx::query_as(
            "UPDATE users SET status_clear_at = $2, presence_rev = presence_rev + 1 \
             WHERE id = $1 AND status_text IS NOT NULL \
             AND (status_clear_at IS NULL OR status_clear_at > $3) \
             RETURNING presence, status_text, status_clear_at, presence_rev",
        )
        .bind(id)
        .bind(end)
        .bind(now)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| AppError::InvalidRequest("there's no status to set an end for".into()))?,
    };
    crate::presence::chosen_from(row)
}

/// What the extras columns hold, as read with a profile.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct Stored {
    presence: String,
    status_text: Option<String>,
    status_clear_at: Option<OffsetDateTime>,
    utc_offset_minutes: Option<i16>,
    colour: Option<String>,
    created_at: OffsetDateTime,
}

impl Stored {
    /// `user`'s extras.
    pub(crate) async fn read(conn: &mut PgConnection, user: UserId) -> Result<Self, AppError> {
        Ok(sqlx::query_as(
            "SELECT presence, status_text, status_clear_at, utc_offset_minutes, colour, \
             created_at FROM users WHERE id = $1",
        )
        .bind(user.as_uuid())
        .fetch_one(&mut *conn)
        .await?)
    }

    /// Put the extras on `profile`, as its owner (`own`) or someone else sees them at
    /// `now`: a sentence that ended, or anyone's while they show as invisible, isn't.
    pub(crate) fn fill(self, profile: &mut ProfileDto, own: bool, now: OffsetDateTime) {
        let invisible = self.presence == yapp_domain::Presence::Invisible.as_str();
        profile.status_text = self
            .status_text
            .map(|text| StatusTextDto {
                text,
                clear_at: self.status_clear_at,
            })
            .filter(|s| s.shows_at(now) && (own || !invisible));
        profile.utc_offset_minutes = self.utc_offset_minutes;
        profile.here_since = Some(
            self.created_at
                .to_offset(UtcOffset::UTC)
                .replace_time(Time::MIDNIGHT),
        );
        // A colour the CHECK allows but this build doesn't know can't be stored by it;
        // read one as unknown rather than fail the profile.
        profile.colour = self
            .colour
            .map(|c| ProfileColour::parse(&c).unwrap_or(ProfileColour::Unknown));
    }
}

/// Clear sentences that ended by `now`, and tell those who see them. Returns how many.
pub async fn sweep(state: &AppState, now: OffsetDateTime) -> Result<u64, AppError> {
    // Each row's sentence is gone now: what's left to say is its status and counter.
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "UPDATE users SET status_text = NULL, status_clear_at = NULL, \
         presence_rev = presence_rev + 1 WHERE status_clear_at <= $1 \
         RETURNING id, presence, presence_rev",
    )
    .bind(now)
    .fetch_all(&state.pool)
    .await?;
    let swept = rows.len() as u64;
    let mut conn = state.pool.acquire().await?;
    for (id, presence, rev) in rows {
        let (chosen, rev) = crate::presence::chosen_from((presence, None, None, rev))?;
        crate::presence::changed(state, &mut conn, UserId::from_uuid(id), chosen, rev).await?;
    }
    Ok(swept)
}

/// Sweep ended sentences every minute, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state, OffsetDateTime::now_utc()).await {
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "sweeping ended status sentences failed"),
            }
        }
    });
}
