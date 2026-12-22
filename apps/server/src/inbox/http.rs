//! HTTP handlers for Activity, each only ever the caller's own list. Apps without
//! `inbox.v1` are answered as on an unknown route.

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use yapp_protocol::inbox::{InboxResponse, MAX_INBOX_DONE, SetInboxDoneRequest};

use super::announce;
use super::store::{self, Cursor, List};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::json_error;

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.inbox {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

#[derive(Debug, Deserialize)]
pub struct InboxQuery {
    before: Option<String>,
    #[serde(default)]
    done: bool,
}

/// `GET /v1/inbox`: what needs you, or with `done=true` what you finished.
pub async fn list_inbox(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    query: Result<Query<InboxQuery>, QueryRejection>,
) -> Result<Json<InboxResponse>, AppError> {
    require(features)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let list = match q.done {
        true => List::Done,
        false => List::Open,
    };
    let before = q.before.map(|b| Cursor::decode(&b, list)).transpose()?;
    let page = store::list(&state.pool, session.user.id, features, list, before).await?;
    Ok(Json(page))
}

/// `PUT /v1/inbox/done`: finish some of your items, or put them back.
pub async fn set_inbox_done(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<SetInboxDoneRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    if req.message_ids.len() > MAX_INBOX_DONE {
        return Err(AppError::InvalidRequest(format!(
            "at most {MAX_INBOX_DONE} messages at once"
        )));
    }
    let owner = session.user.id;
    state.limit_change(owner)?;
    let changed = match req.done {
        true => store::finish(&state.pool, owner, &req.message_ids).await?,
        false => store::put_back(&state.pool, owner, &req.message_ids).await?,
    };
    if changed {
        announce(&state, &[owner]);
    }
    Ok(StatusCode::NO_CONTENT)
}
