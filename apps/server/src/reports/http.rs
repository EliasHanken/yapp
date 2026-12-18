//! HTTP handlers for reports: file one, read a queue, resolve one. A resolution runs its
//! action through the same functions as the moderation endpoints, with their own checks
//! and audit entries, then closes the report's group. Those who work a workspace's queue
//! hear `reports.changed` with the open count.

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use yapp_domain::{ReportId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::reports::{ReportRequest, ReportsResponse, ResolveAction, ResolveReportRequest};

use super::store::{self, OpenReport, Queue};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::{json_error, parse_id};
use crate::hub::Audience;
use crate::{chat, moderation, workspaces};

/// `POST /v1/reports`.
pub async fn file_report(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<ReportRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    // Counted before anything is looked up, so probing costs the same as reporting.
    state.limit(RateLimitKind::Reports, session.user.id)?;
    if let Some(queue) = store::file(&state.pool, session.user.id, &req).await? {
        tell_workers(&state, queue).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct QueueQuery {
    /// `open` (the default) or `closed`.
    status: Option<String>,
    before: Option<ReportId>,
}

impl QueueQuery {
    fn open(&self) -> Result<bool, AppError> {
        match self.status.as_deref() {
            None | Some("open") => Ok(true),
            Some("closed") => Ok(false),
            Some(_) => Err(AppError::InvalidRequest("status is open or closed".into())),
        }
    }
}

/// `GET /v1/workspaces/{id}/reports`.
pub async fn workspace_reports(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    query: Result<Query<QueueQuery>, QueryRejection>,
) -> Result<Json<ReportsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let queue = Queue::Workspace(workspace);
    let groups = store::queue(&state.pool, session.user.id, queue, q.open()?, q.before).await?;
    Ok(Json(ReportsResponse { groups }))
}

/// `GET /v1/admin/reports`: the server's own queue.
pub async fn instance_reports(
    State(state): State<AppState>,
    session: AuthedSession,
    query: Result<Query<QueueQuery>, QueryRejection>,
) -> Result<Json<ReportsResponse>, AppError> {
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let groups = store::queue(
        &state.pool,
        session.user.id,
        Queue::Instance,
        q.open()?,
        q.before,
    )
    .await?;
    Ok(Json(ReportsResponse { groups }))
}

/// `POST /v1/reports/{id}/resolve`.
pub async fn resolve_report(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<ResolveReportRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<ReportId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    // Claimed before acting, so two workers resolving at once can't both act.
    let claimed = store::claim(&state.pool, actor, id, req.action).await?;
    if let Err(e) = act(&state, actor, &claimed.report, &req).await {
        if let Err(again) = store::reopen(&state.pool, &claimed).await {
            tracing::warn!(error = %again, "reopening a report whose action failed");
        }
        return Err(e);
    }
    store::record_resolution(&state.pool, actor, &claimed, req.action).await?;
    tell_workers(&state, claimed.report.queue).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Do what resolving `report` asks, through the action's own function and checks.
async fn act(
    state: &AppState,
    actor: yapp_domain::UserId,
    report: &OpenReport,
    req: &ResolveReportRequest,
) -> Result<(), AppError> {
    if report.target == Some(actor) {
        return Err(AppError::Forbidden);
    }
    if req.action == ResolveAction::Dismiss {
        return store::ensure_outranks(&state.pool, actor, report).await;
    }
    // The server's admins aren't in the workspace: for now they only dismiss.
    let Queue::Workspace(workspace) = report.queue else {
        return Err(AppError::InvalidRequest(
            "a report to the server's admins can only be dismissed".into(),
        ));
    };
    let gone = || AppError::InvalidRequest("whoever it's about has deleted their account".into());
    match req.action {
        ResolveAction::DeleteMessage => {
            let (Some(channel), Some(message)) = (report.channel, report.message) else {
                return Err(AppError::InvalidRequest(
                    "this report isn't about a message".into(),
                ));
            };
            chat::delete(state, actor, channel, message).await?;
        }
        ResolveAction::Remove => {
            let target = report.target.ok_or_else(gone)?;
            let changed = workspaces::remove_member(&state.pool, actor, workspace, target).await?;
            state.access_changed(&[changed]).await;
        }
        ResolveAction::Ban => {
            let target = report.target.ok_or_else(gone)?;
            let changed =
                moderation::ban(&state.pool, actor, workspace, target, &req.reason).await?;
            state.access_changed(&[changed]).await;
        }
        // Refused when decoding; nothing to do.
        ResolveAction::Dismiss | ResolveAction::Unknown => {}
    }
    Ok(())
}

/// Tell everyone who works `queue` (on an app with `moderation.v1`) how many groups wait
/// that they are shown. Best effort: the queue itself is the truth.
async fn tell_workers(state: &AppState, queue: Queue) {
    let Queue::Workspace(workspace) = queue else {
        return;
    };
    let workers = match store::workers(&state.pool, workspace).await {
        Ok(workers) => workers,
        Err(e) => return tracing::warn!(error = %e, "listing report workers failed"),
    };
    for worker in workers {
        match store::open_groups(&state.pool, queue, worker).await {
            Ok(open) => {
                let frame = ServerFrame::ReportsChanged {
                    workspace_id: workspace,
                    open,
                };
                state
                    .hub
                    .send_to_user_as(worker.user, &frame, Audience::Moderation);
            }
            Err(e) => tracing::warn!(error = %e, "counting open reports failed"),
        }
    }
}
