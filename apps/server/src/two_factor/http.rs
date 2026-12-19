//! `/v1/account/two-factor`: the session's own two-step sign-in. Apps without
//! `two_factor.v1` are answered as on an unknown route. Setting up, turning on and
//! turning off each guess a password or a code, so they share the password-change limit.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use yapp_protocol::two_factor::{
    TwoFactorDisableRequest, TwoFactorEnableRequest, TwoFactorSetup, TwoFactorSetupRequest,
    TwoFactorStatus,
};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::{json_error, password_change_key};

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.two_factor {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// A password or code guess, limited like changing the password, on the same key.
fn limit(state: &AppState, session: &AuthedSession) -> Result<(), AppError> {
    state
        .login_limiter
        .check(&password_change_key(session))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })
}

/// `GET /v1/account/two-factor`.
pub async fn status(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<TwoFactorStatus>, AppError> {
    require(features)?;
    let enabled_at = super::status(&state.pool, session.user.id).await?;
    Ok(Json(TwoFactorStatus { enabled_at }))
}

/// `POST /v1/account/two-factor/setup`: a new secret, said once.
pub async fn setup(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<TwoFactorSetupRequest>, JsonRejection>,
) -> Result<Json<TwoFactorSetup>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    limit(&state, &session)?;
    let setup = super::setup(
        &state.pool,
        &state.config.two_factor_key,
        session.user.id,
        &session.user.username,
        &req.password,
    )
    .await?;
    Ok(Json(setup))
}

/// `POST /v1/account/two-factor/enable`: answers the status, now on.
pub async fn enable(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<TwoFactorEnableRequest>, JsonRejection>,
) -> Result<Json<TwoFactorStatus>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    limit(&state, &session)?;
    let enabled_at = super::enable(
        &state.pool,
        &state.config.two_factor_key,
        session.user.id,
        &req.code,
    )
    .await?;
    Ok(Json(TwoFactorStatus {
        enabled_at: Some(enabled_at),
    }))
}

/// `POST /v1/account/two-factor/disable`: answers the status, now off.
pub async fn disable(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<TwoFactorDisableRequest>, JsonRejection>,
) -> Result<Json<TwoFactorStatus>, AppError> {
    require(features)?;
    let Json(req) = body.map_err(json_error)?;
    limit(&state, &session)?;
    super::disable(
        &state.pool,
        &state.config.two_factor_key,
        session.user.id,
        &req.password,
        &req.code,
    )
    .await?;
    Ok(Json(TwoFactorStatus { enabled_at: None }))
}
