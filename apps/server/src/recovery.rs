//! Recovery codes (beta slice 4, decision 16): ten per account, shown once, stored only
//! as SHA-256 hashes, each usable once to set a new password. Using one signs out every
//! session of the account and signs in one new session. A wrong, used or unknown code
//! and an unknown user all get the same `InvalidRecovery`. Codes never reach a log; a use
//! is logged with the account only, and the code's row keeps when and from where.
//!
//! Why SHA-256 and not argon2: a code is 80 uniformly random bits, so a slow hash adds
//! nothing against guessing (that's for low-entropy passwords) but would cost a password
//! hash for each of up to ten codes per attempt; with a plain hash a code is found by an
//! index, and the one password hash is paid only after a code matched.

use anyhow::Context as _;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{NewPassword, SessionId, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::recovery;

use crate::auth::{self, SessionMeta, SessionRow};
use crate::error::AppError;
use crate::profiles::user_dto;

/// Ten new codes for `user`, as people read them, replacing any not yet used (used ones
/// stay, as the record of their use). In the caller's transaction.
pub(crate) async fn replace_codes(
    conn: &mut PgConnection,
    user: UserId,
) -> Result<Vec<String>, AppError> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL")
        .bind(user.as_uuid())
        .execute(&mut *conn)
        .await?;
    let mut shown = Vec::with_capacity(recovery::COUNT);
    for _ in 0..recovery::COUNT {
        let mut bytes = [0u8; 10];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
        let code = recovery::from_bytes(bytes);
        sqlx::query("INSERT INTO recovery_codes (id, user_id, code_hash) VALUES ($1, $2, $3)")
            .bind(Uuid::now_v7())
            .bind(user.as_uuid())
            .bind(auth::token_hash(&code))
            .execute(&mut *conn)
            .await?;
        shown.push(recovery::shown(&code));
    }
    Ok(shown)
}

/// Ten new codes for `user`, if `password` is theirs.
pub async fn renew(pool: &PgPool, user: UserId, password: &str) -> Result<Vec<String>, AppError> {
    let mut tx = pool.begin().await?;
    let (phc,): (String,) =
        sqlx::query_as("SELECT password_hash FROM users WHERE id = $1 FOR UPDATE")
            .bind(user.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    let password = password.to_owned();
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&password, &phc))
        .await
        .context("password verification task")?;
    if !ok {
        return Err(AppError::WrongPassword);
    }
    let codes = replace_codes(&mut tx, user).await?;
    tx.commit().await?;
    tracing::info!(user = %user, "recovery codes replaced");
    Ok(codes)
}

/// How many of `user`'s codes are left.
pub async fn codes_left(pool: &PgPool, user: UserId) -> Result<u8, AppError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL",
    )
    .bind(user.as_uuid())
    .fetch_one(pool)
    .await?;
    Ok(u8::try_from(n).unwrap_or(u8::MAX))
}

/// A recovery that worked: the new session, and the ones it ended.
pub struct Recovered {
    pub token: String,
    pub session: SessionRow,
    pub user: UserDto,
    pub ended: Vec<SessionId>,
}

/// Use `code` to set `username`'s password to `new`: the code is marked used, every
/// session ends, and one new session is signed in. Any failure is `InvalidRecovery`.
/// `from` is the client's network, kept on the code's row.
pub async fn recover(
    pool: &PgPool,
    username: &str,
    code: &str,
    new: &NewPassword,
    meta: SessionMeta<'_>,
    from: &str,
) -> Result<Recovered, AppError> {
    let hash = auth::token_hash(&recovery::canonical(code).ok_or(AppError::InvalidRecovery)?);
    // Found by its hash first, so a wrong code costs no password hashing.
    const FIND: &str = "SELECT rc.id, u.id, u.username, u.display_name, u.avatar_id \
        FROM recovery_codes rc JOIN users u ON u.id = rc.user_id \
        WHERE rc.code_hash = $1 AND rc.used_at IS NULL \
        AND lower(u.username) = lower($2) AND u.kind = 'person'";
    let found: Option<(Uuid, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(FIND)
        .bind(&hash)
        .bind(username.trim())
        .fetch_optional(pool)
        .await?;
    let Some((code_id, user_id, uname, display_name, avatar)) = found else {
        return Err(AppError::InvalidRecovery);
    };
    let password = new.as_str().to_owned();
    let phc = tokio::task::spawn_blocking(move || auth::hash_password(&password))
        .await
        .context("password hashing task")??;

    let mut tx = pool.begin().await?;
    // Used once: of two at the same time, one finds it already used.
    let claimed = sqlx::query(
        "UPDATE recovery_codes SET used_at = now(), used_from = $2 \
         WHERE id = $1 AND used_at IS NULL",
    )
    .bind(code_id)
    .bind(from)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if claimed != 1 {
        return Err(AppError::InvalidRecovery);
    }
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(&phc)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let ended: Vec<(Uuid,)> = sqlx::query_as(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1 AND revoked_at IS NULL RETURNING id",
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    // No network stays trusted for the account's sign-in delay, signed out or not: whoever
    // forced this may have signed in from theirs (as after a password change).
    sqlx::query("UPDATE sessions SET client_key = NULL WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let id = UserId::from_uuid(user_id);
    let (token, session) = auth::insert_session(&mut *tx, id, meta).await?;
    tx.commit().await?;
    tracing::info!(user = %id, sessions_ended = ended.len(), "recovery code used");
    Ok(Recovered {
        token,
        session,
        user: user_dto(user_id, uname, display_name, avatar, false),
        ended: ended
            .into_iter()
            .map(|(s,)| SessionId::from_uuid(s))
            .collect(),
    })
}
