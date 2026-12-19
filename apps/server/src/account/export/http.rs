//! HTTP handlers for exports: ask, see how it's going, download. Each finds only the
//! session's own export, and answers apps without `account.v1` as an unknown route.

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode};
use yapp_protocol::account::{AccountExportResponse, ExportRequest};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, password_change_key};

/// `POST /v1/account/export`: start building an export of your data.
pub async fn ask(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<ExportRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<AccountExportResponse>), AppError> {
    if !features.account {
        return Err(AppError::UnknownEndpoint);
    }
    let Json(req) = body.map_err(json_error)?;
    // Guessing the password here is limited like changing it, on the same key.
    state
        .login_limiter
        .check(&password_change_key(&session))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    let export = super::request(&state, session.user.id, &req.password).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(AccountExportResponse {
            export: Some(export),
        }),
    ))
}

/// `GET /v1/account/export`: your latest export, if any.
pub async fn get_export(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<AccountExportResponse>, AppError> {
    if !features.account {
        return Err(AppError::UnknownEndpoint);
    }
    let export = super::current(&state.pool, session.user.id).await?;
    Ok(Json(AccountExportResponse { export }))
}

/// `GET /v1/account/export/download`: the zip, to its owner's sessions only.
pub async fn download(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<(HeaderMap, Body), AppError> {
    if !features.account {
        return Err(AppError::UnknownEndpoint);
    }
    super::download(&state, session.user.id).await
}
