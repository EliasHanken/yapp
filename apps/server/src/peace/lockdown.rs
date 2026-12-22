//! A raid lockdown: one row while it lasts. Every invite to the workspace stops working
//! (`invites::authorized!`; nothing is revoked, so lifting restores them), those who joined in the hour before
//! are read-only ([`super::Gate`]), and every channel's slow mode is at least 30 s. A
//! spike of joins suggests one to those who may start it, never more.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use yapp_domain::{Power, Role, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::peace::{LockdownDto, MAX_PEACE_REASON_CHARS};

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Audience;
use crate::moderation::record;
use crate::standing;

/// The lockdown of `workspace`, if one is going on.
pub async fn current(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Option<LockdownDto>, AppError> {
    let row: Option<(OffsetDateTime, String)> = sqlx::query_as(
        "SELECT started_at, reason FROM workspace_lockdowns WHERE workspace_id = $1",
    )
    .bind(workspace.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(since, reason)| LockdownDto { since, reason }))
}

/// Start a lockdown of `workspace` as `actor`. `Conflict` if one is going on.
pub(super) async fn start(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    reason: &str,
) -> Result<LockdownDto, AppError> {
    let reason = reason.trim();
    if reason.chars().count() > MAX_PEACE_REASON_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a reason is at most {MAX_PEACE_REASON_CHARS} characters"
        )));
    }
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::Lockdown).await?;
    let since: Option<OffsetDateTime> = sqlx::query_scalar(
        "INSERT INTO workspace_lockdowns (workspace_id, started_by, reason) VALUES ($1, $2, $3) \
         ON CONFLICT (workspace_id) DO NOTHING RETURNING started_at",
    )
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .bind(reason)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(since) = since else {
        return Err(AppError::Conflict("this workspace is locked down already"));
    };
    record(
        &mut tx,
        workspace,
        actor,
        AuditAction::LockdownStarted,
        None,
        reason,
    )
    .await?;
    tx.commit().await?;
    Ok(LockdownDto {
        since,
        reason: reason.to_owned(),
    })
}

/// Lift `workspace`'s lockdown as `actor`. `Conflict` if none is going on.
pub(super) async fn lift(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::Lockdown).await?;
    let lifted = sqlx::query("DELETE FROM workspace_lockdowns WHERE workspace_id = $1")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    if !lifted {
        return Err(AppError::Conflict("this workspace isn't locked down"));
    }
    record(
        &mut tx,
        workspace,
        actor,
        AuditAction::LockdownLifted,
        None,
        "",
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Tell everyone in `workspace` (on `moderation.v1`) that its lockdown started or was
/// lifted; and hold those it makes read-only to that in the calls they're in.
pub(super) async fn announce(
    state: &AppState,
    workspace: WorkspaceId,
    lockdown: Option<LockdownDto>,
) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    let members = crate::workspaces::member_ids(&mut conn, workspace).await?;
    let lifted = lockdown.is_none();
    let frame = ServerFrame::WorkspaceLockdown {
        workspace_id: workspace,
        lockdown,
    };
    drop(conn);
    for member in &members {
        state
            .hub
            .send_to_user_as(*member, &frame, Audience::Moderation);
    }
    if lifted {
        crate::voice::give_back(state, &members).await;
    } else {
        crate::voice::recheck(state, &members).await;
    }
    Ok(())
}

/// Joins in the last 10 minutes over which a lockdown is suggested, at the least.
const SPIKE_FLOOR: i64 = 10;
/// How many times a workspace's usual hourly joins make a spike.
const SPIKE_TIMES: i64 = 5;
/// A workspace is suggested a lockdown at most this often.
const SUGGEST_EVERY: Duration = Duration::from_secs(60 * 60);

/// When each workspace was last suggested a lockdown, on this server.
#[derive(Default)]
pub struct Suggested(Mutex<HashMap<WorkspaceId, Instant>>);

impl Suggested {
    /// Whether `workspace` may be suggested one now; if so, it was.
    fn take(&self, workspace: WorkspaceId, now: Instant) -> bool {
        let mut last = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let recent = last
            .get(&workspace)
            .is_some_and(|at| now.duration_since(*at) < SUGGEST_EVERY);
        if !recent {
            last.insert(workspace, now);
        }
        !recent
    }
}

/// Whether the joins in the last 10 minutes are a spike: over
/// `max(10, 5 × the usual hourly joins over the last week)`.
fn is_spike(last_10_min: i64, last_week: i64) -> bool {
    let hourly = last_week / (7 * 24);
    last_10_min > SPIKE_FLOOR.max(SPIKE_TIMES * hourly)
}

/// After someone joined `workspace`: if joins are spiking and it isn't locked down,
/// suggest a lockdown to those who may start one, at most once an hour. Best effort.
pub async fn suggest_after_join(state: &AppState, workspace: WorkspaceId) {
    if let Err(e) = suggest(state, workspace).await {
        tracing::warn!(error = %e, "checking for a join spike failed");
    }
}

async fn suggest(state: &AppState, workspace: WorkspaceId) -> Result<(), AppError> {
    let (recent, week, locked): (i64, i64, bool) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE created_at > now() - interval '10 minutes'), count(*), \
         EXISTS (SELECT 1 FROM workspace_lockdowns WHERE workspace_id = $1) \
         FROM memberships WHERE workspace_id = $1 AND created_at > now() - interval '7 days'",
    )
    .bind(workspace.as_uuid())
    .fetch_one(&state.pool)
    .await?;
    if locked
        || !is_spike(recent, week)
        || !state.lockdown_suggested.take(workspace, Instant::now())
    {
        return Ok(());
    }
    let roles: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT user_id, role FROM memberships WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_all(&state.pool)
            .await?;
    let frame = ServerFrame::SuggestLockdown {
        workspace_id: workspace,
        joins: u32::try_from(recent).unwrap_or(u32::MAX),
    };
    for (user, role) in roles {
        if Role::parse(&role).is_some_and(|r| r.may(Power::Lockdown)) {
            state
                .hub
                .send_to_user_as(UserId::from_uuid(user), &frame, Audience::Moderation);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spike_is_over_ten_and_five_times_the_usual() {
        assert!(!is_spike(10, 10), "ten is the floor");
        assert!(is_spike(11, 11));
        // 168 joins a week is one an hour: five times that is still under the floor.
        assert!(is_spike(11, 168));
        // 50 an hour usually: a spike is over 250.
        assert!(!is_spike(200, 50 * 168));
        assert!(is_spike(251, 50 * 168));
    }

    #[test]
    fn a_workspace_is_suggested_at_most_once_an_hour() {
        let suggested = Suggested::default();
        let ws = WorkspaceId::new();
        let now = Instant::now();
        assert!(suggested.take(ws, now));
        assert!(!suggested.take(ws, now + Duration::from_secs(60)));
        assert!(suggested.take(WorkspaceId::new(), now), "another workspace");
        assert!(suggested.take(ws, now + SUGGEST_EVERY));
    }
}
