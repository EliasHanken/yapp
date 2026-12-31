//! Your account's data and its end (beta slice 7, docs/plans/2026-12-18-beta-slice7.md).

use sqlx::{PgConnection, PgPool};
use yapp_domain::{InstallationId, UserId};

use crate::apps::tokens;
use crate::auth::{self, Signed};
use crate::error::AppError;
use crate::password_slots;
use crate::two_factor::{self, SignInCode};

pub mod deletion;
pub mod export;

/// `who` stays as they are until the transaction ends, and is still signed in. For making what
/// works without signing in, and for changing such a thing of somebody's **before** it's locked:
/// an account is always held before what belongs to it.
pub(crate) async fn hold_signed_in(conn: &mut PgConnection, who: Signed) -> Result<(), AppError> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR KEY SHARE")
        .bind(who.user.as_uuid())
        .execute(&mut *conn)
        .await?;
    still_signed_in(conn, who).await
}

/// `Unauthorized` if `who`'s session is over. The caller holds the account's row, so the answer
/// stays true until the caller is done.
pub(crate) async fn still_signed_in(conn: &mut PgConnection, who: Signed) -> Result<(), AppError> {
    let live: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM sessions WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL \
         AND expires_at > now() FOR SHARE",
    )
    .bind(who.session.as_uuid())
    .bind(who.user.as_uuid())
    .fetch_optional(conn)
    .await?;
    live.map(drop).ok_or(AppError::Unauthorized)
}

/// What [`end_ways_in`] ended.
#[derive(Debug)]
pub(crate) struct WaysIn {
    pub ai_tokens: u64,
    pub agents: u64,
    /// The installations whose bot has no token now: [`tokens::ended`] once it's committed.
    pub bots: Vec<InstallationId>,
    pub webhooks: u64,
}

/// For a recovery code and the operator's reset: end what `user` made that works without signing
/// in: AI tokens, agents' and other bots' tokens, link codes, and webhooks' addresses. `user`'s row
/// is locked.
pub(crate) async fn end_ways_in(tx: &mut PgConnection, user: UserId) -> Result<WaysIn, AppError> {
    Ok(WaysIn {
        ai_tokens: crate::ai_tokens::revoke_all_of(&mut *tx, user).await?,
        agents: crate::apps::agents::unlink_all_of(&mut *tx, user).await?,
        bots: tokens::end_made_by(&mut *tx, user).await?,
        webhooks: crate::webhooks::end_addresses_of(tx, user).await?,
    })
}

/// `user` gave their right password. It was checked with nothing locked, so a change made
/// under it must [`Self::lock`] the account first.
pub(crate) struct CheckedPassword {
    user: UserId,
    /// The hash it was checked against.
    phc: String,
}

/// Check `user`'s `password`: `WrongPassword` if it isn't theirs. Call it before opening a
/// transaction ([`password_slots`]). Callers limit guesses
/// ([`crate::http::password_change_key`]).
pub(crate) async fn check_password(
    pool: &PgPool,
    user: UserId,
    password: &str,
) -> Result<CheckedPassword, AppError> {
    let phc: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1 AND deleted_at IS NULL")
            .bind(user.as_uuid())
            .fetch_optional(pool)
            .await?
            .ok_or(AppError::Unauthorized)?;
    let (password, against) = (password.to_owned(), phc.clone());
    match password_slots::run(move || auth::verify_password(&password, &against)).await? {
        true => Ok(CheckedPassword { user, phc }),
        false => Err(AppError::WrongPassword),
    }
}

impl CheckedPassword {
    /// Whose it is.
    pub(crate) fn user(&self) -> UserId {
        self.user
    }

    /// Lock the account's row until the transaction ends. `WrongPassword` if the password
    /// changed since it was checked: as if the change had come first.
    pub(crate) async fn lock(&self, conn: &mut PgConnection) -> Result<(), AppError> {
        let now: Option<String> = sqlx::query_scalar(
            "SELECT password_hash FROM users WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(self.user.as_uuid())
        .fetch_optional(conn)
        .await?;
        match now.ok_or(AppError::Unauthorized)? == self.phc {
            true => Ok(()),
            false => Err(AppError::WrongPassword),
        }
    }

    /// [`lock`](Self::lock), and their two-step code too, used up, if two-step sign-in is on. For
    /// making what works without signing in.
    pub(crate) async fn lock_with_code(
        &self,
        conn: &mut PgConnection,
        code: SignInCode<'_>,
    ) -> Result<(), AppError> {
        self.lock(&mut *conn).await?;
        two_factor::check_sign_in(conn, self.user, code)
            .await
            .map_err(|e| match e {
                AppError::InvalidTwoFactor { .. } => {
                    AppError::InvalidTwoFactor { signing_in: false }
                }
                other => other,
            })
    }
}
