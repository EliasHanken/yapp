//! Your account's data and its end (beta slice 7, docs/plans/2026-12-18-beta-slice7.md).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use sqlx::{PgConnection, PgPool};
use yapp_domain::{InstallationId, UserId, WorkspaceId};
use yapp_protocol::keys::{Proof, ProofRequest};

use crate::app::AppState;
use crate::apps::tokens;
use crate::auth::{self, AuthedSession, Signed};
use crate::error::AppError;
use crate::http::{json_error, password_change_key};
use crate::password_slots;
use crate::two_factor::{self, Key, SignInCode};

pub mod deletion;
pub mod export;
pub mod keys;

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

/// What an app is told that sent no password.
const ASKS: &str = "this server asks for your password here, which this YAPP doesn't know yet: \
                    update it and try again";

/// The proof in a request, which may have no body.
pub(crate) fn proof_in(
    body: Result<Option<Json<ProofRequest>>, JsonRejection>,
) -> Result<Option<Proof>, AppError> {
    let body = body.map_err(json_error)?;
    Ok(body.and_then(|Json(req)| req.proof))
}

/// Whoever is signed in showed that it's them ([`Proof`]). What makes something that works without
/// signing in takes this.
pub(crate) struct Proven {
    who: Signed,
    checked: CheckedPassword,
    code: Option<String>,
}

impl Proven {
    /// Check `proof` of who has `session`. A wrong password counts with those at changing it.
    /// Call it before opening a transaction.
    pub(crate) async fn check(
        state: &AppState,
        session: &AuthedSession,
        proof: Option<Proof>,
    ) -> Result<Self, AppError> {
        let Proof { password, code } = proof.ok_or(AppError::Conflict(ASKS))?;
        (state.login_limiter)
            .check(&password_change_key(session))
            .map_err(|r| AppError::RateLimited {
                retry_after_s: r.0,
                limit: None,
            })?;
        let checked = check_password(&state.pool, session.user.id, &password).await?;
        Ok(Proven {
            who: session.signed(),
            checked,
            code,
        })
    }

    /// [`check`](Self::check), for what doesn't always need it.
    pub(crate) async fn check_if_any(
        state: &AppState,
        session: &AuthedSession,
        proof: Option<Proof>,
    ) -> Result<Option<Self>, AppError> {
        match proof {
            Some(_) => Ok(Some(Self::check(state, session, proof).await?)),
            None => Ok(None),
        }
    }

    /// `proven`, or what [`check`](Self::check) says without a proof.
    pub(crate) fn needed(proven: Option<&Self>) -> Result<&Self, AppError> {
        proven.ok_or(AppError::Conflict(ASKS))
    }

    pub(crate) fn who(&self) -> Signed {
        self.who
    }

    pub(crate) fn user(&self) -> UserId {
        self.who.user
    }

    /// Lock their account until the transaction ends, as [`CheckedPassword::lock_with_code`]: a new
    /// password and a recovery wait. What names them only, as the audit log does, doesn't: whoever
    /// writes that has the app locked, which is next here. `Unauthorized` if they were signed out
    /// meanwhile.
    pub(crate) async fn lock(&self, tx: &mut PgConnection, key: &Key) -> Result<(), AppError> {
        let code = SignInCode {
            key,
            code: self.code.as_deref(),
        };
        let sql = "SELECT password_hash FROM users WHERE id = $1 AND deleted_at IS NULL \
                   FOR NO KEY UPDATE";
        self.checked.still(tx, sql).await?;
        still_signed_in(tx, self.who).await?;
        self.checked.use_up(tx, code).await
    }
}

/// Which ends of what somebody made that works without signing in.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Ends<T> {
    All,
    Only(T),
    /// What works in this workspace, by whoever bans them from it. The audit log names that person.
    In(WorkspaceId, UserId),
}

impl<T> Ends<T> {
    pub(crate) fn only(&self) -> Option<&T> {
        match self {
            Ends::Only(one) => Some(one),
            Ends::All | Ends::In(..) => None,
        }
    }

    pub(crate) fn workspace(&self) -> Option<WorkspaceId> {
        match self {
            Ends::In(workspace, _) => Some(*workspace),
            Ends::All | Ends::Only(_) => None,
        }
    }

    /// Who does it, as the audit log has it, when it's `person` who made them.
    pub(crate) fn by(&self, person: UserId) -> UserId {
        match self {
            Ends::In(_, by) => *by,
            Ends::All | Ends::Only(_) => person,
        }
    }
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

/// For a recovery code, the operator's reset and an account that's emptied: end what `user` made that
/// works without signing in: AI tokens, agents' and other bots' tokens, link codes, and webhooks'
/// addresses. `user`'s row is locked.
pub(crate) async fn end_ways_in(tx: &mut PgConnection, user: UserId) -> Result<WaysIn, AppError> {
    Ok(WaysIn {
        ai_tokens: crate::ai_tokens::revoke_all_of(&mut *tx, user).await?,
        agents: crate::apps::agents::unlink_all_of(&mut *tx, user).await?,
        bots: tokens::end_made_by(&mut *tx, user, Ends::All).await?,
        webhooks: crate::webhooks::end_addresses_of(tx, user, Ends::All).await?,
    })
}

/// For a ban of `person` from `workspace` by `by`: end what they made that works there, and only
/// there. Their agents are gone from it by then, and their AI tokens for it end with the
/// membership. The caller holds both accounts ([`hold_for_ban`]). Answers the installations whose
/// bot has no token now: [`tokens::ended`] once it's committed.
pub(crate) async fn end_ways_in_to(
    tx: &mut PgConnection,
    person: UserId,
    workspace: WorkspaceId,
    by: UserId,
) -> Result<Vec<InstallationId>, AppError> {
    let bots = tokens::end_made_by(&mut *tx, person, Ends::In(workspace, by)).await?;
    tokens::end_codes_of(&mut *tx, person, Ends::In(workspace, by)).await?;
    crate::webhooks::end_addresses_of(tx, person, Ends::In(workspace, by)).await?;
    Ok(bots)
}

/// Hold the two accounts of a ban until the transaction ends, after the workspace and before what
/// belongs to them, as everywhere. `person`'s is locked: a token they're making is there when
/// theirs end, or is refused.
pub(crate) async fn hold_for_ban(
    tx: &mut PgConnection,
    person: UserId,
    by: UserId,
) -> Result<(), AppError> {
    for (sql, id) in [
        ("SELECT 1 FROM users WHERE id = $1 FOR KEY SHARE", by),
        (
            "SELECT 1 FROM users WHERE id = $1 FOR NO KEY UPDATE",
            person,
        ),
    ] {
        sqlx::query(sql)
            .bind(id.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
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
        let sql = "SELECT password_hash FROM users WHERE id = $1 AND deleted_at IS NULL FOR UPDATE";
        self.still(conn, sql).await
    }

    /// Whether it's their password still, by `sql`, which locks them.
    async fn still(&self, conn: &mut PgConnection, sql: &'static str) -> Result<(), AppError> {
        let now: Option<String> = sqlx::query_scalar(sql)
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
        self.use_up(conn, code).await
    }

    /// Their two-step code, used up, if two-step sign-in is on. The caller has them locked.
    async fn use_up(&self, conn: &mut PgConnection, code: SignInCode<'_>) -> Result<(), AppError> {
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
