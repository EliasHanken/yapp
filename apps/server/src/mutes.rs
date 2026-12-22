//! Muting a channel or conversation: a person's own setting, kept here so all their
//! devices show it. Nobody else is told or affected. A mute lasts until unmuted, or, with
//! `mute.timed.v1`, a while (at most [`MUTE_FOR_MAX_SECONDS`]); the listings read a mute
//! whose time has passed as none (`messaging::list_workspaces`, `direct::list`).

use sqlx::PgPool;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::MUTE_FOR_MAX_SECONDS;

use crate::authz;
use crate::db;
use crate::error::AppError;

/// What to do with a mute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mute {
    Off,
    /// Until unmuted.
    On,
    /// For this many seconds from now.
    For(u32),
}

impl Mute {
    /// A mute for `for_seconds`, if it's one the server takes (1 s to a week); a mute
    /// until unmuted without it.
    pub fn on(for_seconds: Option<u32>) -> Result<Mute, AppError> {
        match for_seconds {
            None => Ok(Mute::On),
            Some(s) if (1..=MUTE_FOR_MAX_SECONDS).contains(&s) => Ok(Mute::For(s)),
            Some(_) => Err(AppError::InvalidRequest(format!(
                "a mute lasts from 1 to {MUTE_FOR_MAX_SECONDS} seconds"
            ))),
        }
    }
}

/// Mute or unmute `channel` for `user`; both are idempotent, and muting again replaces
/// how long. A channel `user` can't read is not found, as one that doesn't exist.
pub async fn set(
    pool: &PgPool,
    user: UserId,
    channel: ChannelId,
    mute: Mute,
) -> Result<(), AppError> {
    let mut conn = pool.acquire().await?;
    if !authz::can_read(&mut conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let seconds = match mute {
        Mute::Off => {
            sqlx::query("DELETE FROM channel_mutes WHERE user_id = $1 AND channel_id = $2")
                .bind(user.as_uuid())
                .bind(channel.as_uuid())
                .execute(&mut *conn)
                .await?;
            return Ok(());
        }
        Mute::On => None,
        Mute::For(s) => Some(i32::try_from(s).map_err(|e| AppError::Internal(e.into()))?),
    };
    sqlx::query(
        "INSERT INTO channel_mutes (user_id, channel_id, until) \
         VALUES ($1, $2, now() + $3::int * interval '1 second') \
         ON CONFLICT (user_id, channel_id) DO UPDATE SET until = excluded.until",
    )
    .bind(user.as_uuid())
    .bind(channel.as_uuid())
    .bind(seconds)
    .execute(&mut *conn)
    .await
    .map_err(db::not_found_if_gone)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mute_lasts_from_a_second_to_a_week_or_until_unmuted() {
        assert_eq!(Mute::on(None).unwrap(), Mute::On);
        assert_eq!(Mute::on(Some(1)).unwrap(), Mute::For(1));
        assert_eq!(
            Mute::on(Some(MUTE_FOR_MAX_SECONDS)).unwrap(),
            Mute::For(MUTE_FOR_MAX_SECONDS)
        );
        assert!(Mute::on(Some(0)).is_err());
        assert!(Mute::on(Some(MUTE_FOR_MAX_SECONDS + 1)).is_err());
    }
}
