//! Recovery codes (beta slice 4, decision 16): ten per account, shown once, stored only
//! as SHA-256 hashes, each usable once to set a new password. Using one signs out every
//! session of the account, turns two-step sign-in off (the phone may be what was lost),
//! ends what the account made that works without signing in
//! ([`crate::account::end_ways_in`]), and signs in one new session.
//!
//! New codes, at sign-up or later, are one batch that waits [`PENDING`] for the app to
//! confirm the person saved them; only the latest batch waits. Confirming makes them work
//! and ends the earlier unused ones, so an account never swaps codes it has for ones
//! nobody kept. Changing the password ends every unused code, waiting or not: whoever had
//! the old one may have made them. The app says so, and that new ones are needed. A wrong,
//! used or unknown code and an unknown user all get the same `InvalidRecovery`. Codes
//! never reach a log; a use is logged with the account only, and the code's row keeps
//! when, and for [`crate::old_sign_ins::KEEP_DAYS`] from where.
//!
//! Someone who has none left gets one from whoever runs the server ([`by_operator`]). Any
//! recovery ends that one.
//!
//! Why SHA-256 and not argon2: a code is 80 uniformly random bits, so a slow hash adds
//! nothing against guessing (that's for low-entropy passwords) but would cost a password
//! hash for each of up to ten codes per attempt; with a plain hash a code is found by an
//! index, and the one password hash is paid only after a code matched.

pub mod by_operator;

use sqlx::{PgConnection, PgPool, PgTransaction};
use uuid::Uuid;
use yapp_domain::{InstallationId, NewPassword, RecoveryBatchId, SessionId, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::recovery;

use crate::auth::{self, SessionMeta, SessionRow, Signed};
use crate::error::AppError;
use crate::profiles::user_dto;

/// How long new codes wait to be confirmed.
pub const PENDING: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// New codes as people read them, and the batch that confirms them. No `Debug`: they're
/// secrets.
pub struct NewCodes {
    pub batch: RecoveryBatchId,
    pub shown: Vec<String>,
}

/// A new code's text, as it's hashed.
fn new_code() -> Result<String, AppError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
    Ok(recovery::from_bytes(bytes))
}

/// Ten new codes for `user`, waiting to be confirmed; they replace any earlier batch still
/// waiting. In the caller's transaction.
pub(crate) async fn make_pending(
    conn: &mut PgConnection,
    user: UserId,
) -> Result<NewCodes, AppError> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1 AND pending_until IS NOT NULL")
        .bind(user.as_uuid())
        .execute(&mut *conn)
        .await?;
    let batch = RecoveryBatchId::new();
    let mut shown = Vec::with_capacity(recovery::COUNT);
    for _ in 0..recovery::COUNT {
        let code = new_code()?;
        sqlx::query(
            "INSERT INTO recovery_codes (id, user_id, batch, code_hash, pending_until) \
             VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
        )
        .bind(Uuid::now_v7())
        .bind(user.as_uuid())
        .bind(batch.as_uuid())
        .bind(auth::token_hash(&code))
        .bind(PENDING.as_secs_f64())
        .execute(&mut *conn)
        .await?;
        shown.push(recovery::shown(&code));
    }
    Ok(NewCodes { batch, shown })
}

/// Ten new codes for `user`, waiting to be confirmed, if `password` is theirs.
pub async fn renew(pool: &PgPool, user: UserId, password: &str) -> Result<NewCodes, AppError> {
    let checked = crate::account::check_password(pool, user, password).await?;
    let mut tx = pool.begin().await?;
    checked.lock(&mut tx).await?;
    let codes = make_pending(&mut tx, user).await?;
    tx.commit().await?;
    tracing::info!(user = %user, "new recovery codes made, waiting to be saved");
    Ok(codes)
}

/// The person saved `batch`: its codes work from now on, and `user`'s earlier unused ones
/// end. Confirming a batch again is fine; one that waited too long, was replaced or isn't
/// `user`'s is `RecoveryCodesExpired`.
pub async fn confirm(pool: &PgPool, who: Signed, batch: RecoveryBatchId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, who.user).await?;
    // With the account held, so the session stays as it is until these work.
    crate::account::still_signed_in(&mut tx, who).await?;
    confirm_held(tx, who.user, batch).await
}

/// [`confirm`], whoever is signed in.
#[cfg(any(test, feature = "testing"))]
pub async fn confirm_for(
    pool: &PgPool,
    user: UserId,
    batch: RecoveryBatchId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, user).await?;
    confirm_held(tx, user, batch).await
}

/// One change to an account's codes at a time.
async fn lock(conn: &mut PgConnection, user: UserId) -> Result<(), AppError> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user.as_uuid())
        .execute(conn)
        .await?;
    Ok(())
}

async fn confirm_held(
    mut tx: PgTransaction<'_>,
    user: UserId,
    batch: RecoveryBatchId,
) -> Result<(), AppError> {
    let (waiting, confirmed): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE pending_until > now()), \
                count(*) FILTER (WHERE pending_until IS NULL) \
         FROM recovery_codes WHERE user_id = $1 AND batch = $2",
    )
    .bind(user.as_uuid())
    .bind(batch.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if waiting == 0 {
        return match confirmed {
            0 => Err(AppError::RecoveryCodesExpired),
            _ => Ok(()),
        };
    }
    by_operator::end(&mut tx, user).await?;
    sqlx::query(
        "DELETE FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL AND NOT untold \
         AND (pending_until IS NULL OR batch <> $2)",
    )
    .bind(user.as_uuid())
    .bind(batch.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE recovery_codes SET pending_until = NULL WHERE user_id = $1 AND batch = $2")
        .bind(user.as_uuid())
        .bind(batch.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(user = %user, "recovery codes saved and in use");
    Ok(())
}

/// End `user`'s unused codes, those waiting to be confirmed too; used ones keep their
/// record, and so does one the server hasn't told of yet. In the caller's transaction,
/// which holds the lock on `user`'s row.
pub(crate) async fn end_unused(conn: &mut PgConnection, user: UserId) -> Result<(), AppError> {
    by_operator::end(conn, user).await?;
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL AND NOT untold")
        .bind(user.as_uuid())
        .execute(conn)
        .await?;
    Ok(())
}

/// How many of `user`'s own codes are left: one made by whoever runs the server isn't.
pub async fn codes_left(pool: &PgPool, user: UserId) -> Result<u8, AppError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM recovery_codes \
         WHERE user_id = $1 AND used_at IS NULL AND pending_until IS NULL \
         AND works_until IS NULL",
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
    /// Two-step sign-in was on, and is now off: the authenticator may be what was lost.
    pub two_factor_turned_off: bool,
    /// They had passkeys, now removed: whoever took the account may have added one.
    pub passkeys_removed: bool,
    /// Whose bots have no token now.
    pub bots_ended: Vec<InstallationId>,
    /// How many webhooks have no address now.
    pub webhooks_ended: u64,
}

/// Use `code` to set `username`'s password to `new`: the code is marked used, every
/// session ends, two-step sign-in is turned off, passkeys are removed, and one new session
/// is signed in. One made by whoever runs the server ends the account's others too: they
/// were said to be lost, and the app asks for new ones once none are left. One of the
/// person's own ends an unused one of those: somebody else may have asked for it. Any
/// failure is `InvalidRecovery`.
/// `from` is the client's network, kept on the code's row for a while.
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
        WHERE rc.code_hash = $1 AND rc.used_at IS NULL AND rc.pending_until IS NULL \
        AND NOT rc.ended AND (rc.works_until IS NULL OR rc.works_until > now()) \
        AND lower(u.username) = lower($2) AND u.kind = 'person' \
        AND u.deleted_at IS NULL";
    let found: Option<(Uuid, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(FIND)
        .bind(&hash)
        .bind(username.trim())
        .fetch_optional(pool)
        .await?;
    let Some((code_id, user_id, uname, display_name, avatar)) = found else {
        return Err(AppError::InvalidRecovery);
    };
    let password = new.as_str().to_owned();
    let phc = crate::password_slots::run(move || auth::hash_password(&password)).await??;

    let mut tx = pool.begin().await?;
    // The account before its code, the order everything else takes them in: a password
    // change going on finishes first, and ends the code.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    // Used once: of two at the same time, one finds it already used.
    let claimed: Option<bool> = sqlx::query_scalar(
        "UPDATE recovery_codes SET used_at = now(), used_from = $2 \
         WHERE id = $1 AND used_at IS NULL AND pending_until IS NULL \
         AND NOT ended AND (works_until IS NULL OR works_until > now()) \
         RETURNING works_until IS NOT NULL",
    )
    .bind(code_id)
    .bind(from)
    .fetch_optional(&mut *tx)
    .await?;
    let by_operator = claimed.ok_or(AppError::InvalidRecovery)?;
    let id = UserId::from_uuid(user_id);
    match by_operator {
        true => end_unused(&mut tx, id).await?,
        // Its record stays: signed in nowhere, they hear only now that one was made.
        false => _ = by_operator::end(&mut tx, id).await?,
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
    // What they made that works without signing in ends too, whoever made the code.
    let gone = crate::account::end_ways_in(&mut tx, id).await?;
    let two_factor_turned_off = crate::two_factor::turn_off(&mut tx, id).await?;
    let passkeys_removed = crate::passkeys::remove_except(&mut tx, id, &[]).await?;
    let (token, session) = auth::insert_session(&mut *tx, id, meta).await?;
    tx.commit().await?;
    tracing::info!(
        user = %id,
        sessions_ended = ended.len(),
        ai_tokens_ended = gone.ai_tokens,
        agents_unlinked = gone.agents,
        bots_ended = gone.bots.len(),
        webhooks_ended = gone.webhooks,
        two_factor_turned_off,
        passkeys_removed,
        by_operator,
        "recovery code used"
    );
    Ok(Recovered {
        token,
        session,
        user: user_dto(user_id, uname, display_name, avatar, false),
        ended: ended
            .into_iter()
            .map(|(s,)| SessionId::from_uuid(s))
            .collect(),
        two_factor_turned_off,
        passkeys_removed: passkeys_removed > 0,
        bots_ended: gone.bots,
        webhooks_ended: gone.webhooks,
    })
}
