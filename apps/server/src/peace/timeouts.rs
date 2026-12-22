//! Time-outs: someone may read a workspace but not act in it until a time, 5 minutes to
//! a week away. Set by those with `TimeOut` on people they outrank, lifted early by
//! them too, and over on their own (the gate compares with now; a sweeper forgets them).

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{Power, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::peace::{
    MAX_PEACE_REASON_CHARS, TIMEOUT_MAX_MINUTES, TIMEOUT_MIN_MINUTES, TimeoutDto,
};

use crate::error::AppError;
use crate::moderation::{BanLock, lock_bans, record};
use crate::profiles::user_dto;
use crate::standing::{self, Standing, StandingRow, join_standing, standing_columns};

/// Time `target` out in `workspace` for `minutes`, as `actor`. Returns when it ends.
pub(super) async fn set(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    minutes: u32,
    reason: &str,
) -> Result<OffsetDateTime, AppError> {
    if !(TIMEOUT_MIN_MINUTES..=TIMEOUT_MAX_MINUTES).contains(&minutes) {
        return Err(AppError::InvalidRequest(format!(
            "a time-out is {TIMEOUT_MIN_MINUTES} to {TIMEOUT_MAX_MINUTES} minutes"
        )));
    }
    let reason = reason.trim();
    if reason.chars().count() > MAX_PEACE_REASON_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a reason is at most {MAX_PEACE_REASON_CHARS} characters"
        )));
    }
    let mut tx = pool.begin().await?;
    // Before reading where they stand: a role given meanwhile counts.
    lock_bans(&mut tx, workspace, BanLock::Change).await?;
    let actor_standing = Standing::of(&mut tx, actor, workspace).await?;
    actor_standing.may(Power::TimeOut)?;
    if target == actor {
        return Err(AppError::InvalidRequest(
            "you can't time yourself out".into(),
        ));
    }
    // Only someone in the workspace: anyone else is as unknown as a wrong id.
    let Some(target_level) = standing::level_of(&mut tx, target, workspace).await? else {
        return Err(AppError::NotFound);
    };
    actor_standing.may_on(Power::TimeOut, Some(target_level))?;
    if crate::apps::is_bot(&mut tx, target).await? {
        return Err(AppError::UninstallApp);
    }
    let until: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO member_timeouts (workspace_id, user_id, until, by_user, reason) \
         VALUES ($1, $2, now() + make_interval(mins => $3), $4, $5) \
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET until = EXCLUDED.until, \
             by_user = EXCLUDED.by_user, reason = EXCLUDED.reason, created_at = now() \
         RETURNING until",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .bind(i32::try_from(minutes).unwrap_or(i32::MAX))
    .bind(actor.as_uuid())
    .bind(reason)
    .fetch_one(&mut *tx)
    .await?;
    let detail = match reason {
        "" => format!("{minutes} min"),
        why => format!("{minutes} min: {why}"),
    };
    record(
        &mut tx,
        workspace,
        actor,
        AuditAction::TimedOut,
        Some(target),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(until)
}

/// Lift `target`'s time-out in `workspace` early, as `actor`. Returns whether one was
/// going on.
pub(super) async fn lift(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    lock_bans(&mut tx, workspace, BanLock::Change).await?;
    let actor_standing = Standing::of(&mut tx, actor, workspace).await?;
    actor_standing.may(Power::TimeOut)?;
    let target_level = standing::level_of(&mut tx, target, workspace).await?;
    actor_standing.may_on(Power::TimeOut, target_level)?;
    let lifted = sqlx::query(
        "DELETE FROM member_timeouts WHERE workspace_id = $1 AND user_id = $2 AND until > now()",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if lifted {
        record(
            &mut tx,
            workspace,
            actor,
            AuditAction::TimeoutLifted,
            Some(target),
            "",
        )
        .await?;
    }
    tx.commit().await?;
    Ok(lifted)
}

/// Time-outs going on in `workspace`, ending soonest first, for those with `TimeOut`.
pub(super) async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<TimeoutDto>, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::TimeOut).await?;
    type Row = (
        Uuid,
        String,
        String,
        Option<Uuid>,
        bool,
        OffsetDateTime,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot', t.until, t.reason \
         FROM member_timeouts t JOIN users u ON u.id = t.user_id \
         WHERE t.workspace_id = $1 AND t.until > now() ORDER BY t.until, u.id",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, username, display_name, avatar, bot, until, reason)| TimeoutDto {
                user: user_dto(id, username, display_name, avatar, bot),
                until,
                reason,
            },
        )
        .collect())
}

/// When `user`'s time-out in `workspace` ends, if one is going on.
pub async fn timed_out_until(
    conn: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
) -> Result<Option<OffsetDateTime>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT until FROM member_timeouts \
         WHERE workspace_id = $1 AND user_id = $2 AND until > now()",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(conn)
    .await?)
}

/// Whether `me` may start a new conversation with `others`: not if they share no
/// workspace with one of them except where the gate holds `me` back: timed out
/// (`TimedOut`) or read-only in a lockdown (`Forbidden`). A friend is always reachable:
/// a workspace's time-out or lockdown is about acting there, and a friend said yes to
/// `me` directly.
pub async fn may_start_direct(
    conn: &mut PgConnection,
    me: UserId,
    others: &[Uuid],
) -> Result<(), AppError> {
    // Each workspace I'm in, and whether the gate lets me act there now.
    let mine: Vec<MyWorkspace> = sqlx::query_as(concat!(
        "SELECT m.workspace_id, m.created_at, l.started_at, t.until, ",
        standing_columns!("m"),
        "FROM memberships m \
         LEFT JOIN workspace_lockdowns l ON l.workspace_id = m.workspace_id \
         LEFT JOIN member_timeouts t ON t.workspace_id = m.workspace_id \
             AND t.user_id = m.user_id AND t.until > now()",
        join_standing!("m"),
        "WHERE m.user_id = $1"
    ))
    .bind(me.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let mut free = Vec::new();
    let mut refusal: Option<AppError> = None;
    for w in mine {
        let gate = super::Gate {
            standing: w.standing.standing(),
            bot: false,
            timed_out_until: w.until,
            lockdown_since: w.started_at,
            joined_at: Some(w.created_at),
            slow_mode_s: 0,
            // A workspace's rules are for acting in it, not for conversations.
            rules_version: 0,
            rules_accepted: 0,
        };
        match gate.may_act() {
            Ok(()) => free.push(w.workspace_id),
            // The latest time-out says when; a time-out says more than a lockdown.
            Err(AppError::TimedOut(until)) => {
                refusal = Some(match refusal {
                    Some(AppError::TimedOut(other)) => AppError::TimedOut(other.max(until)),
                    _ => AppError::TimedOut(until),
                });
            }
            Err(e) => {
                if refusal.is_none() {
                    refusal = Some(e);
                }
            }
        }
    }
    let Some(refusal) = refusal else {
        // Nothing holds me back: the caller's own reachability check answers.
        return Ok(());
    };
    let reachable: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM unnest($2::uuid[]) o(id) WHERE EXISTS (SELECT 1 FROM memberships \
         WHERE workspace_id = ANY($1) AND user_id = o.id) OR ",
        crate::friends::friends!("$3", "o.id")
    ))
    .bind(&free)
    .bind(others)
    .bind(me.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    if reachable == i64::try_from(others.len()).unwrap_or(i64::MAX) {
        Ok(())
    } else {
        Err(refusal)
    }
}

#[derive(sqlx::FromRow)]
struct MyWorkspace {
    workspace_id: Uuid,
    #[sqlx(flatten)]
    standing: StandingRow,
    created_at: OffsetDateTime,
    started_at: Option<OffsetDateTime>,
    until: Option<OffsetDateTime>,
}
