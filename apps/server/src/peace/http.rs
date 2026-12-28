//! HTTP handlers for keeping the peace: slow mode, time-outs and lockdowns. Each change
//! is checked and audited below; these tell whoever needs to know, and have calls going
//! on follow ([`crate::voice::recheck`]).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::peace::{LockdownRequest, SetSlowModeRequest, TimeOutRequest, TimeoutsResponse};

use super::{lockdown, timeouts as store};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::hub::Audience;

/// `PUT /v1/channels/{id}/slow-mode`.
pub async fn set_slow_mode(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<SetSlowModeRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let can_see =
        crate::channel_settings::set_slow_mode(&state.pool, session.user.id, channel, req.seconds)
            .await?;
    state.directory_changed(&can_see);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/workspaces/{id}/timeouts/{user}`.
pub async fn time_out(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, user)): Path<(String, String)>,
    body: Result<Json<TimeOutRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let target = parse_id::<UserId>(&user)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let until = store::set(
            &state.pool,
            session.user.id,
            workspace,
            target,
            req.minutes,
            &req.reason,
        )
        .await?;
        tell_them(&state, workspace, target, Some(until)).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/workspaces/{id}/timeouts/{user}`.
pub async fn lift_timeout(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let target = parse_id::<UserId>(&user)?;
    to_the_end(async move {
        if store::lift(&state.pool, session.user.id, workspace, target).await? {
            tell_them(&state, workspace, target, None).await;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `GET /v1/workspaces/{id}/timeouts`.
pub async fn timeouts(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<TimeoutsResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let timeouts = store::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(TimeoutsResponse { timeouts }))
}

/// Tell `user`'s own apps (on `moderation.v1`) that they are timed out until `until`,
/// or no longer; and hold them to it in the call and at the game they're in.
async fn tell_them(
    state: &AppState,
    workspace: WorkspaceId,
    user: UserId,
    until: Option<time::OffsetDateTime>,
) {
    let frame = ServerFrame::ModerationYou {
        workspace_id: workspace,
        timed_out_until: until,
    };
    state
        .hub
        .send_to_user_as(user, &frame, Audience::Moderation);
    match until {
        Some(_) => state.recheck_seats(&[user]).await,
        None => {
            crate::voice::give_back(state, &[user]).await;
            crate::docs::live::recheck(state, crate::docs::live::Whose::People(&[user])).await;
        }
    }
}

/// `PUT /v1/workspaces/{id}/lockdown`.
pub async fn start_lockdown(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<LockdownRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let started = lockdown::start(&state.pool, session.user.id, workspace, &req.reason).await?;
        lockdown::announce(&state, workspace, Some(started)).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/workspaces/{id}/lockdown`.
pub async fn lift_lockdown(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    to_the_end(async move {
        lockdown::lift(&state.pool, session.user.id, workspace).await?;
        lockdown::announce(&state, workspace, None).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
