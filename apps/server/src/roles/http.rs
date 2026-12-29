//! `/v1/workspaces/{id}/roles` and `/v1/workspaces/{id}/members/{user}/roles/{role}`
//! (`roles.v1`). Apps without it are answered as on an unknown route.

use std::time::Instant;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use yapp_domain::{RoleId, RoleName, UserId, WorkspaceId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::roles::{
    CreateRoleRequest, EditRoleRequest, ListRolesResponse, RoleDto, RolesWentResponse,
};

use super::{Changed, Edit, New};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.roles {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

fn name(given: &str) -> Result<RoleName, AppError> {
    RoleName::parse(given).map_err(|e| AppError::InvalidRequest(e.to_string()))
}

/// `GET /v1/workspaces/{id}/roles`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
) -> Result<Json<ListRolesResponse>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let roles = super::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(ListRolesResponse { roles }))
}

/// `POST /v1/workspaces/{id}/roles`.
pub async fn create(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<CreateRoleRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<RoleDto>), AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    let new = New {
        name: name(&req.name)?,
        icon: req.icon,
        colour: req.colour,
        mentionable: req.mentionable,
        switches: req.switches.into_iter().collect(),
    };
    state.limit(RateLimitKind::Roles, me)?;
    let role = super::create(&state.pool, me, workspace, new).await?;
    Ok((StatusCode::CREATED, Json(role)))
}

/// `PATCH /v1/workspaces/{id}/roles/{role}`.
pub async fn edit(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, role)): Path<(String, String)>,
    body: Result<Json<EditRoleRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let role = parse_id::<RoleId>(&role)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    let edit = Edit {
        from: req.from,
        name: req.name.as_deref().map(name).transpose()?,
        icon: req.icon,
        colour: req.colour,
        mentionable: req.mentionable,
        switches: req.switches.map(|s| s.into_iter().collect()),
    };
    state.limit(RateLimitKind::Roles, me)?;
    to_the_end(async move {
        let as_of = Instant::now();
        let changed = super::edit(&state.pool, me, workspace, role, edit).await?;
        take_hold(&state, workspace, changed, as_of).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/workspaces/{id}/roles/{role}`.
pub async fn delete(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, role)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let role = parse_id::<RoleId>(&role)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Roles, me)?;
    to_the_end(async move {
        let as_of = Instant::now();
        let changed = super::delete(&state.pool, me, workspace, role).await?;
        take_hold(&state, workspace, changed, as_of).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `PUT /v1/workspaces/{id}/members/{user}/roles/{role}`.
pub async fn give(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(path): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    hand(state, session, features, path, true).await
}

/// `DELETE /v1/workspaces/{id}/members/{user}/roles/{role}`.
pub async fn take(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(path): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    hand(state, session, features, path, false).await
}

/// Give someone a role, or take it.
async fn hand(
    state: AppState,
    session: AuthedSession,
    features: ClientFeatures,
    (workspace, user, role): (String, String, String),
    give: bool,
) -> Result<Response, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let user = parse_id::<UserId>(&user)?;
    let role = parse_id::<RoleId>(&role)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Roles, me)?;
    to_the_end(async move {
        let as_of = Instant::now();
        if give {
            let changed = super::give(&state.pool, me, workspace, user, role).await?;
            take_hold(&state, workspace, changed, as_of).await;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let changed = super::take(&state.pool, me, workspace, user, role).await?;
        let (went, still) = (changed.went.clone(), changed.still.clone());
        take_hold(&state, workspace, changed, as_of).await;
        Ok(Json(RolesWentResponse { went, still }).into_response())
    })
    .await
}

/// Make `changed` count at once, wherever its people are: their apps ask again what they
/// may do, and a call they're in holds them to it. `as_of` was taken before the change.
pub(crate) async fn take_hold(
    state: &AppState,
    workspace: WorkspaceId,
    changed: Changed,
    as_of: Instant,
) {
    // A role may open a doc: whoever has one open asks again whether they still see it.
    state.hub.docs_ask_again(&changed.people);
    // Both look again at the calls they're in: what they may do in a lockdown or before
    // agreeing to the rules follows their roles.
    if changed.lowered {
        state.access_changed(&changed.people).await;
        changed.moved.for_the_others(state).await;
    } else {
        changed.moved.take_hold(state, as_of).await;
        // Whoever that didn't reach still has to hear that their role changed.
        let told = |user: &&UserId| changed.moved.tells(**user);
        let untold: Vec<UserId> = (changed.people.iter())
            .filter(|u| !told(u))
            .copied()
            .collect();
        state.access_grew(&untold, &[], as_of);
        state.recheck_seats(&changed.people).await;
    }
    if changed.reports {
        for user in changed.people {
            crate::reports::tell_role_changed(state, workspace, user).await;
        }
    }
}
