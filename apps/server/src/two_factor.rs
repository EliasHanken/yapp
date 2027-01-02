//! Two-step sign-in (`two_factor.v1`, docs/plans/2026-12-19-two-factor.md): a 6-digit
//! TOTP code from an authenticator app after the password.
//!
//! An account has at most one row in `two_factor`. `setup` (with the password) keeps a new
//! secret there, waiting; `enable` (with a code from it) turns it on; `disable` (password
//! and a code), a recovery code, or the operator delete the row. Signing in checks the code
//! under the row's lock ([`check_sign_in`]), so two sign-ins can't both use one step.
//!
//! Secrets are sealed under the server's key file ([`sealed`]). Secrets, codes and the key
//! never reach a log; changes are logged with the account's id only.

pub mod http;
pub mod sealed;
pub mod totp;

use anyhow::Context as _;
use sqlx::{PgConnection, PgExecutor, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{UserId, Username};
use yapp_protocol::two_factor::TwoFactorSetup;

pub use sealed::Key;

use crate::account::check_password;
use crate::error::AppError;

/// What a sign-in brings for two-step sign-in: the server's key, and the code if one was
/// sent. No `Debug`: the code is a secret.
#[derive(Clone, Copy)]
pub struct SignInCode<'a> {
    pub key: &'a Key,
    pub code: Option<&'a str>,
}

/// A row as stored.
struct Row {
    sealed: sealed::Sealed,
    enabled_at: Option<OffsetDateTime>,
    last_step: Option<i64>,
}

type RawRow = (Vec<u8>, Vec<u8>, Option<OffsetDateTime>, Option<i64>);

impl Row {
    fn from_raw((ciphertext, nonce, enabled_at, last_step): RawRow) -> anyhow::Result<Row> {
        let nonce = nonce
            .try_into()
            .map_err(|_| anyhow::anyhow!("a two-step nonce isn't 24 bytes"))?;
        Ok(Row {
            sealed: sealed::Sealed { ciphertext, nonce },
            enabled_at,
            last_step,
        })
    }

    /// The step `code` is for, if it's right now and newer than the last one used.
    fn accepts(&self, key: &Key, user: UserId, code: &str) -> anyhow::Result<Option<u64>> {
        let secret = key.open(user, &self.sealed)?;
        let now = u64::try_from(OffsetDateTime::now_utc().unix_timestamp()).unwrap_or(0);
        let last = self.last_step.and_then(|s| u64::try_from(s).ok());
        Ok(totp::accepted_step(&secret, code, totp::step_at(now), last))
    }
}

/// `user`'s row, locked until the transaction ends.
async fn locked_row(conn: &mut PgConnection, user: UserId) -> Result<Option<Row>, AppError> {
    let raw: Option<RawRow> = sqlx::query_as(
        "SELECT secret_ct, nonce, enabled_at, last_step FROM two_factor \
         WHERE user_id = $1 FOR UPDATE",
    )
    .bind(user.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(raw.map(Row::from_raw).transpose()?)
}

fn step_value(step: u64) -> anyhow::Result<i64> {
    i64::try_from(step).context("a TOTP step past i64")
}

/// When it was turned on for `user`; `None` while it's off (a setup not finished is off).
pub async fn status(
    db: impl PgExecutor<'_>,
    user: UserId,
) -> Result<Option<OffsetDateTime>, AppError> {
    let enabled_at: Option<Option<OffsetDateTime>> =
        sqlx::query_scalar("SELECT enabled_at FROM two_factor WHERE user_id = $1")
            .bind(user.as_uuid())
            .fetch_optional(db)
            .await?;
    Ok(enabled_at.flatten())
}

/// A new secret for `user` (whose username the authenticator app shows), if `password` is
/// theirs: kept waiting for [`enable`], replacing any setup not finished. `Conflict` when
/// it's on already.
pub async fn setup(
    pool: &PgPool,
    key: &Key,
    user: UserId,
    username: &str,
    password: &str,
) -> Result<TwoFactorSetup, AppError> {
    let checked = check_password(pool, user, password).await?;
    let mut tx = pool.begin().await?;
    // One change to the account's two-step sign-in at a time.
    checked.lock(&mut tx).await?;
    if locked_row(&mut tx, user)
        .await?
        .is_some_and(|row| row.enabled_at.is_some())
    {
        return Err(AppError::Conflict("two-step sign-in is on already"));
    }
    let secret = totp::new_secret()?;
    let sealed = key.seal(user, &secret)?;
    sqlx::query(
        "INSERT INTO two_factor (user_id, secret_ct, nonce) VALUES ($1, $2, $3) \
         ON CONFLICT (user_id) DO UPDATE SET secret_ct = EXCLUDED.secret_ct, \
         nonce = EXCLUDED.nonce, last_step = NULL, created_at = now()",
    )
    .bind(user.as_uuid())
    .bind(&sealed.ciphertext)
    .bind(&sealed.nonce[..])
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user, "two-step sign-in set up, waiting for a code");
    Ok(TwoFactorSetup {
        secret: totp::encode_secret(&secret),
        uri: totp::uri(username, &secret),
    })
}

/// Turn it on for `user` with a code from the secret [`setup`] made, which shows the
/// authenticator has it. Returns when. The code's step is used up, so it can't sign in.
pub async fn enable(
    pool: &PgPool,
    key: &Key,
    user: UserId,
    code: &str,
) -> Result<OffsetDateTime, AppError> {
    let mut tx = pool.begin().await?;
    let row = match locked_row(&mut tx, user).await? {
        None => return Err(AppError::Conflict("set up two-step sign-in first")),
        Some(row) if row.enabled_at.is_some() => {
            return Err(AppError::Conflict("two-step sign-in is on already"));
        }
        Some(row) => row,
    };
    let step = row
        .accepts(key, user, code)?
        .ok_or(AppError::InvalidTwoFactor { signing_in: false })?;
    let enabled_at: OffsetDateTime = sqlx::query_scalar(
        "UPDATE two_factor SET enabled_at = now(), last_step = $2 WHERE user_id = $1 \
         RETURNING enabled_at",
    )
    .bind(user.as_uuid())
    .bind(step_value(step)?)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user, "two-step sign-in turned on");
    Ok(enabled_at)
}

/// Turn it off for `user`, with their password and a current code. `Conflict` when it's
/// off (a setup not finished is off, and stays).
pub async fn disable(
    pool: &PgPool,
    key: &Key,
    user: UserId,
    password: &str,
    code: &str,
) -> Result<(), AppError> {
    let checked = check_password(pool, user, password).await?;
    let mut tx = pool.begin().await?;
    // One change to the account's two-step sign-in at a time.
    checked.lock(&mut tx).await?;
    let row = locked_row(&mut tx, user)
        .await?
        .filter(|row| row.enabled_at.is_some())
        .ok_or(AppError::Conflict("two-step sign-in is off"))?;
    row.accepts(key, user, code)?
        .ok_or(AppError::InvalidTwoFactor { signing_in: false })?;
    turn_off(&mut tx, user).await?;
    tx.commit().await?;
    tracing::info!(user = %user, "two-step sign-in turned off");
    Ok(())
}

/// The second step of signing in, in the transaction that makes the session, after the
/// password was right. An account without it on passes; with it on, no code is
/// `TwoFactorRequired`, and a wrong or used one `InvalidTwoFactor`. A right one uses up
/// its step: the row stays locked until the transaction ends, so a second sign-in with
/// the same code waits and then finds it used.
pub async fn check_sign_in(
    conn: &mut PgConnection,
    user: UserId,
    given: SignInCode<'_>,
) -> Result<(), AppError> {
    let Some(row) = locked_row(conn, user)
        .await?
        .filter(|row| row.enabled_at.is_some())
    else {
        return Ok(());
    };
    let code = given
        .code
        .ok_or(AppError::TwoFactorRequired { update_app: false })?;
    let step = row
        .accepts(given.key, user, code)?
        .ok_or(AppError::InvalidTwoFactor { signing_in: true })?;
    sqlx::query("UPDATE two_factor SET last_step = $2 WHERE user_id = $1")
        .bind(user.as_uuid())
        .bind(step_value(step)?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Delete `user`'s row, in the caller's transaction (a recovery code, `disable`). Whether
/// it was on; a setup not finished goes too.
pub(crate) async fn turn_off(conn: &mut PgConnection, user: UserId) -> Result<bool, AppError> {
    let was_on: Option<bool> = sqlx::query_scalar(
        "DELETE FROM two_factor WHERE user_id = $1 RETURNING enabled_at IS NOT NULL",
    )
    .bind(user.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(was_on.unwrap_or(false))
}

/// `yapp-server admin two-factor-off`: turn it off for `username`, for someone who lost
/// both their phone and their recovery codes. Every device of theirs is signed out, their passkeys
/// are removed, and what they made that works without signing in ends, their unused recovery codes
/// too. The account and whether it was on; `None` when there's no such account. Logged by the
/// account's id.
pub async fn turn_off_by_operator(
    pool: &PgPool,
    username: &Username,
) -> Result<Option<(UserId, bool)>, AppError> {
    let mut tx = pool.begin().await?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(username) = $1 AND kind = 'person' FOR UPDATE",
    )
    .bind(username.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id.map(UserId::from_uuid) else {
        return Ok(None);
    };
    let was_on = turn_off(&mut tx, id).await?;
    // The sessions first, as after a recovery code. No network stays trusted for the sign-in
    // delay either.
    sqlx::query(
        "UPDATE sessions SET client_key = NULL, revoked_at = coalesce(revoked_at, now()) \
         WHERE user_id = $1",
    )
    .bind(id.as_uuid())
    .execute(&mut *tx)
    .await?;
    // What they made that works without signing in, as after a recovery code. Another process
    // than the server's does this, so what's open ends when the server looks next.
    crate::account::end_ways_in(&mut tx, id).await?;
    // And their passkeys: they sign in with their password.
    crate::passkeys::remove_all_beside_the_server(&mut tx, id).await?;
    // Every recovery code too, whoever made it: they save new ones.
    crate::recovery::end_unused(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!(user = %id, was_on, "two-step sign-in turned off by the operator");
    Ok(Some((id, was_on)))
}
