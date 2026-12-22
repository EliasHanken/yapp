//! HTTP handlers for Activity, each only ever the caller's own list. Apps without
//! `inbox.v1` are answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use serde::Deserialize;
use yapp_protocol::inbox::InboxResponse;

use super::store::{self, Cursor};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.inbox {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

#[derive(Debug, Deserialize)]
pub struct InboxQuery {
    before: Option<String>,
}

/// `GET /v1/inbox`: what needs you, newest first.
pub async fn list_inbox(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    query: Result<Query<InboxQuery>, QueryRejection>,
) -> Result<Json<InboxResponse>, AppError> {
    require(features)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let before = q.before.as_deref().map(Cursor::decode).transpose()?;
    let page = store::list(&state.pool, session.user.id, features, before).await?;
    Ok(Json(page))
}
