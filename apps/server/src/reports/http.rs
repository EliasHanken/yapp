//! HTTP handlers for reports: file one, read a queue, resolve one. A resolution runs its
//! action through the same functions as the moderation endpoints, with their own checks
//! and audit entries, then closes the report's group. Those who work a workspace's queue
//! hear `reports.changed` with the open count.

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use sqlx::PgConnection;
use yapp_domain::{ChannelId, LookPictureId, ReportId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::reports::{ReportRequest, ReportsResponse, ResolveAction, ResolveReportRequest};

use super::store::{self, OpenReport, Queue};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::hub::Audience;
use crate::messaging::{self, Deleted};
use crate::{chat, looks, moderation, workspaces};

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
    // Reporting a friend request declined it: the reporter's devices refetch their list.
    if req.friend_request.is_some() {
        crate::friends::changed(&state, [session.user.id]);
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
    to_the_end(async move {
        let actor = session.user.id;
        // Claimed before acting, so two workers resolving at once can't both act. The
        // action runs in the claim's transaction: if it fails, nothing is done and the
        // report stays open; if it works, it commits with the report closed and audited.
        let mut claim = store::claim(&state.pool, actor, id).await?;
        let report = claim.report;
        let done = act(claim.conn(), actor, &report, &req).await?;
        store::finish(claim, actor, req.action).await?;
        match done {
            Done::Nothing => {}
            Done::Deleted(channel, deleted) => {
                chat::publish_delete(&state, channel, *deleted).await;
            }
            Done::TakenOut(workspace, user) => {
                state.access_changed(&[user]).await;
                state.members_changed(workspace);
            }
            Done::Banned(workspace, who) => moderation::banned(&state, workspace, &who).await,
            Done::LookTakenAway(workspace, pictures) => {
                looks::delete_files(&state.objects, &pictures).await;
                looks::http::tell_members(&state, workspace).await;
            }
        }
        tell_workers(&state, report.queue).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// What an action did that others must hear of, once it's committed.
enum Done {
    Nothing,
    Deleted(ChannelId, Box<Deleted>),
    TakenOut(WorkspaceId, UserId),
    Banned(WorkspaceId, moderation::Banned),
    /// These pictures of its look are nobody's now.
    LookTakenAway(WorkspaceId, Vec<LookPictureId>),
}

/// Do what resolving `report` asks in `tx`, through the action's own function and checks.
async fn act(
    tx: &mut PgConnection,
    actor: UserId,
    report: &OpenReport,
    req: &ResolveReportRequest,
) -> Result<Done, AppError> {
    if report.target == Some(actor) {
        return Err(AppError::Forbidden);
    }
    if req.action == ResolveAction::Dismiss {
        store::ensure_outranks(tx, actor, report).await?;
        return Ok(Done::Nothing);
    }
    if req.action == ResolveAction::TakeLookAway {
        let workspace = report.look_of.ok_or_else(|| {
            AppError::InvalidRequest("this report isn't about how a workspace looks".into())
        })?;
        let pictures = looks::take_away(tx, workspace).await?;
        return Ok(Done::LookTakenAway(workspace, pictures));
    }
    // The server's admins aren't in the workspace: for now they do nothing else in it.
    let Queue::Workspace(workspace) = report.queue else {
        return Err(AppError::InvalidRequest(
            "a report to the server's admins can only be dismissed, or a look taken away".into(),
        ));
    };
    let gone = || AppError::InvalidRequest("whoever it's about has deleted their account".into());
    Ok(match req.action {
        ResolveAction::DeleteMessage => {
            let (Some(channel), Some(message)) = (report.channel, report.message) else {
                return Err(AppError::InvalidRequest(
                    "this report isn't about a message".into(),
                ));
            };
            let deleted = messaging::delete_message_in(tx, actor, channel, message).await?;
            Done::Deleted(channel, Box::new(deleted))
        }
        ResolveAction::Remove => {
            let target = report.target.ok_or_else(gone)?;
            let out = workspaces::remove_member_in(tx, actor, workspace, target).await?;
            Done::TakenOut(workspace, out)
        }
        ResolveAction::Ban => {
            let target = report.target.ok_or_else(gone)?;
            let out = moderation::ban_in(tx, actor, workspace, target, &req.reason).await?;
            Done::Banned(workspace, out)
        }
        // Done above, or refused when decoding.
        ResolveAction::Dismiss | ResolveAction::TakeLookAway | ResolveAction::Unknown => {
            Done::Nothing
        }
    })
}

/// What `user`'s app (with `moderation.v1`) is told as it connects: how many groups
/// wait for them in each workspace whose reports they work, so its badge starts right.
/// None waiting is said too: an app that hid a workspace's reports until a new one comes
/// must hear that those it knew are closed, or a new one would look like an old one.
pub async fn counts_on_connect(
    pool: &sqlx::PgPool,
    user: UserId,
) -> Result<Vec<ServerFrame>, AppError> {
    let mut frames = Vec::new();
    for (workspace, worker) in store::queues_of(pool, user).await? {
        let open = store::open_groups(pool, Queue::Workspace(workspace), worker).await?;
        frames.push(ServerFrame::ReportsChanged {
            workspace_id: workspace,
            open,
        });
    }
    Ok(frames)
}

/// `user`'s role in `workspace` changed: tell them how many groups wait for them there
/// now, none if they no longer work its reports. Best effort, like [`tell_workers`].
pub async fn tell_role_changed(state: &AppState, workspace: WorkspaceId, user: UserId) {
    let queues = match store::queues_of(&state.pool, user).await {
        Ok(queues) => queues,
        Err(e) => return tracing::warn!(error = %e, "listing report queues failed"),
    };
    let open = match queues.into_iter().find(|(ws, _)| *ws == workspace) {
        None => 0,
        Some((_, worker)) => {
            match store::open_groups(&state.pool, Queue::Workspace(workspace), worker).await {
                Ok(open) => open,
                Err(e) => return tracing::warn!(error = %e, "counting open reports failed"),
            }
        }
    };
    let frame = ServerFrame::ReportsChanged {
        workspace_id: workspace,
        open,
    };
    state
        .hub
        .send_to_user_as(user, &frame, Audience::Moderation);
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
