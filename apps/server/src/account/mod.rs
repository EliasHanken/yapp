//! Your account's data and its end (beta slice 7, docs/plans/2026-12-18-beta-slice7.md).

use sqlx::{PgConnection, PgPool};
use yapp_domain::UserId;

use crate::auth;
use crate::error::AppError;
use crate::password_slots;
use crate::two_factor::{self, SignInCode};

pub mod deletion;
pub mod export;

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
    /// what goes on without them, so that a stolen session can't make it.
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
