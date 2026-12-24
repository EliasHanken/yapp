//! The soundboard's routes (`soundboard.v1`): what each takes and answers is in
//! [`yapp_protocol::soundboard`]. An app that doesn't name the feature is answered as on an
//! unknown route.

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use yapp_domain::{ReactionEmoji, SoundId, SoundName, WorkspaceId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::soundboard::{
    EditSoundRequest, PlaySoundRequest, SetSoundboardRequest, SoundDto, SoundListResponse,
};

use super::{Label, playing};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.soundboard {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `GET /v1/workspaces/{id}/sounds`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
) -> Result<Json<SoundListResponse>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let sounds = super::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(SoundListResponse { sounds }))
}

/// `GET /v1/sounds/{id}`.
pub async fn file(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Body), AppError> {
    require(features)?;
    super::file(&state, session.user.id, parse_id::<SoundId>(&id)?).await
}

#[derive(Debug, Deserialize)]
pub struct AddQuery {
    name: String,
    emoji: Option<String>,
}

impl AddQuery {
    fn label(&self) -> Result<Label, AppError> {
        let name =
            SoundName::parse(&self.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let emoji = self.emoji.as_deref().map(ReactionEmoji::parse).transpose();
        let emoji = emoji
            .map_err(|_| AppError::InvalidRequest("a sound's emoji is a single emoji".into()))?;
        Label::new(name, emoji)
    }
}

/// `POST /v1/workspaces/{id}/sounds?name=...&emoji=...`: the file as the body.
pub async fn add(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    query: Result<Query<AddQuery>, QueryRejection>,
    body: Body,
) -> Result<(StatusCode, Json<SoundDto>), AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Query(query) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let label = query.label()?;
    let me = session.user.id;
    state.limit(RateLimitKind::Uploads, me)?;
    let sound = super::add(&state, me, workspace, label, body).await?;
    Ok((StatusCode::CREATED, Json(sound)))
}

/// `PATCH /v1/workspaces/{id}/sounds/{sound_id}`.
pub async fn edit(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, id)): Path<(String, String)>,
    body: Result<Json<EditSoundRequest>, JsonRejection>,
) -> Result<Json<SoundDto>, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let id = parse_id::<SoundId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    let label = Label::new(req.name, req.emoji)?;
    let me = session.user.id;
    state.limit_change(me)?;
    let edited = to_the_end(async move { super::edit(&state, me, workspace, id, label).await });
    Ok(Json(edited.await?))
}

/// `DELETE /v1/workspaces/{id}/sounds/{sound_id}`.
pub async fn remove(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let id = parse_id::<SoundId>(&id)?;
    let me = session.user.id;
    state.limit_change(me)?;
    to_the_end(async move { super::remove(&state, me, workspace, id).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/workspaces/{id}/soundboard`: everyone in it is told to read their workspaces
/// again.
pub async fn switch(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<SetSoundboardRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit_change(me)?;
    to_the_end(async move {
        let members = super::switch(&state.pool, me, workspace, req.enabled).await?;
        state.directory_changed(&members);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /v1/voice/sound`.
pub async fn play(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<PlaySoundRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    playing::play(&state, session.user.id, session.session_id, req.sound_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
