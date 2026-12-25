//! The games' routes (`games.v1`): what each answers is in [`yapp_protocol::games`]. An app
//! that doesn't name the feature is answered as on an unknown route.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use yapp_domain::{GameDigest, GameId};
use yapp_protocol::games::GameListResponse;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::parse_id;

fn require(features: ClientFeatures) -> Result<(), AppError> {
    match features.games {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `GET /v1/games`.
pub async fn list(
    State(state): State<AppState>,
    _session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<GameListResponse>, AppError> {
    require(features)?;
    let games = super::list(&state.pool).await?;
    Ok(Json(GameListResponse { games }))
}

/// `GET /v1/games/{id}/packages/{digest}`.
pub async fn package(
    State(state): State<AppState>,
    _session: AuthedSession,
    features: ClientFeatures,
    Path((id, digest)): Path<(String, String)>,
) -> Result<(HeaderMap, Body), AppError> {
    require(features)?;
    let id = parse_id::<GameId>(&id)?;
    let digest = GameDigest::parse(&digest).map_err(|_| AppError::NotFound)?;
    super::package(&state, id, &digest).await
}
