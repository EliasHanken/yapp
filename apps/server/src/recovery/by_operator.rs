//! `yapp-server admin recovery-code`: one recovery code for someone who has none, made by
//! whoever runs the server once they're sure who's asking (#847). It's used like any other
//! ([`super::recover`]), but works only for [`LASTS`], and only the newest one made this
//! way does. It isn't one of the person's own ([`super::codes_left`]), which go on working
//! until it's used.
//!
//! Whoever asked may not have been the account's owner, so their devices are told, and the
//! code ends once the owner changes the password, saves new codes or gets back in with one
//! of their own. The command is another program than the server: it leaves word in the
//! database, and the server logs it and tells them ([`spawn_teller`]).

use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{UserId, Username};
use yapp_protocol::gateway::ServerFrame;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Audience;

/// How long such a code works.
pub const LASTS: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the server looks for codes the command made.
pub const TOLD_EVERY: Duration = Duration::from_secs(10);

/// How long devices that connect are told that one was made.
const NEWS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A code just made. No `Debug`: it's a secret.
pub struct Made {
    pub user: UserId,
    /// As people read it, this once.
    pub shown: String,
    pub works_until: OffsetDateTime,
    /// An earlier one, not used yet, that this one ended.
    pub replaced: bool,
    /// How many devices are signed in to the account: whoever has one may need no code.
    pub signed_in_on: i64,
    /// They asked for the account to be deleted: getting in with the code keeps it.
    pub deletion_asked: bool,
}

/// Why none was made.
#[derive(Debug, thiserror::Error)]
pub enum NotMade {
    #[error("nobody here is called {0}")]
    Unknown(String),
    #[error("{0} is a bot: bots have no password, and no recovery codes")]
    Bot(String),
    #[error("{0}'s account was deleted: nothing can bring it back")]
    Deleted(String),
    #[error(transparent)]
    Failed(#[from] AppError),
}

impl From<sqlx::Error> for NotMade {
    fn from(e: sqlx::Error) -> Self {
        NotMade::Failed(e.into())
    }
}

/// A new code for `username`, which ends an earlier unused one made this way.
pub async fn make(pool: &PgPool, username: &Username) -> Result<Made, NotMade> {
    let mut tx = pool.begin().await?;
    let found: Option<(Uuid, bool, bool)> = sqlx::query_as(
        "SELECT id, kind <> 'person', deleted_at IS NOT NULL FROM users \
         WHERE lower(username) = $1 FOR UPDATE",
    )
    .bind(username.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    let name = || username.as_str().to_owned();
    let user = match found {
        None => return Err(NotMade::Unknown(name())),
        Some((_, true, _)) => return Err(NotMade::Bot(name())),
        Some((_, _, true)) => return Err(NotMade::Deleted(name())),
        Some((id, false, false)) => UserId::from_uuid(id),
    };
    let replaced = end(&mut tx, user).await?;
    let code = super::new_code()?;
    let works_until: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO recovery_codes (id, user_id, batch, code_hash, works_until, untold) \
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5), true) RETURNING works_until",
    )
    .bind(Uuid::now_v7())
    .bind(user.as_uuid())
    .bind(Uuid::now_v7())
    .bind(crate::auth::token_hash(&code))
    .bind(LASTS.as_secs_f64())
    .fetch_one(&mut *tx)
    .await?;
    let signed_in_on: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions \
         WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let deletion_asked: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account_deletions \
         WHERE user_id = $1 AND purged_at IS NULL)",
    )
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Made {
        user,
        shown: yapp_protocol::recovery::shown(&code),
        works_until,
        replaced,
        signed_in_on,
        deletion_asked,
    })
}

/// End the unused code the command made for `user`, if there is one, and say whether there
/// was. Its row stays, so that the server still logs it and `user` still hears of it. In the
/// caller's transaction, which holds the lock on `user`'s row.
pub(super) async fn end(conn: &mut PgConnection, user: UserId) -> Result<bool, AppError> {
    let ended = sqlx::query(
        "UPDATE recovery_codes SET ended = true \
         WHERE user_id = $1 AND used_at IS NULL AND works_until IS NOT NULL AND NOT ended",
    )
    .bind(user.as_uuid())
    .execute(conn)
    .await?;
    Ok(ended.rows_affected() > 0)
}

/// When the last code was made for `user` this way, if that's still news, for a device that
/// connects. Used ones count: whoever used it may not be `user`. So do ended ones, until
/// `user` changes the password or saves new codes.
pub(crate) async fn made_lately(
    pool: &PgPool,
    user: UserId,
) -> Result<Option<OffsetDateTime>, AppError> {
    let at = sqlx::query_scalar(
        "SELECT max(created_at) FROM recovery_codes WHERE user_id = $1 \
         AND works_until IS NOT NULL AND created_at > now() - make_interval(secs => $2)",
    )
    .bind(user.as_uuid())
    .bind(NEWS.as_secs_f64())
    .fetch_one(pool)
    .await?;
    Ok(at)
}

/// Log for whom the command made a code and tell their devices, soon after, until shutdown.
pub(crate) fn spawn_teller(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(state.config.recovery_told_every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = tell_untold(&state).await {
                tracing::warn!(error = %e, "telling of recovery codes the command made failed");
            }
        }
    });
}

/// One look: every code not told yet, the newest last, as that's the one to ask about.
pub async fn tell_untold(state: &AppState) -> Result<(), AppError> {
    let mut untold: Vec<(Uuid, OffsetDateTime)> = sqlx::query_as(
        "UPDATE recovery_codes SET untold = false WHERE untold RETURNING user_id, created_at",
    )
    .fetch_all(&state.pool)
    .await?;
    untold.sort_by_key(|(_, at)| *at);
    for (user, at) in untold {
        let user = UserId::from_uuid(user);
        tracing::info!(%user, "a recovery code was made by whoever runs the server");
        // Older apps skip a frame they don't know (ADR-0007).
        let frame = ServerFrame::RecoveryCodeMade { at };
        state.hub.send_to_user_as(user, &frame, Audience::Account);
    }
    Ok(())
}
