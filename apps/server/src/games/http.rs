//! The games' routes (`games.v1`), and those of playing together (`games.together.v1`): what
//! each answers is in [`yapp_protocol::games`] and [`yapp_protocol::game_seats`]. An app that
//! doesn't name the feature is answered as on an unknown route.

use std::convert::Infallible;

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use yapp_domain::{GameDigest, GameId, Power, WorkspaceId};
use yapp_protocol::game_seats::{
    GameSeatResponse, SetGameScoreRequest, SetGamesRequest, TakeGameSeatRequest,
};
use yapp_protocol::games::GameListResponse;
use yapp_protocol::http::AuditAction;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::moderation;
use crate::standing;
use crate::workspaces;

use super::seats;

fn require(named: bool) -> Result<(), AppError> {
    match named {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// A request's turn ([`crate::hub::Hub::game_turn`]). A handler takes it first: signing in
/// is read from the database too, and requests could pass each other there.
pub struct Turn(pub(super) u64);

impl FromRequestParts<AppState> for Turn {
    type Rejection = Infallible;

    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        Ok(Turn(state.hub.game_turn()))
    }
}

/// `GET /v1/games`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<GameListResponse>, AppError> {
    require(features.games)?;
    let mut games = super::list_for(&state, session.user.id).await?;
    if !features.games_program {
        // It would keep what the game's page stores in one place, evening after evening, and the
        // program would know its guests again by that.
        games.retain(|game| game.program.is_none());
    }
    Ok(Json(GameListResponse { games }))
}

/// `GET /v1/games/{id}/packages/{digest}`, packed with gzip for an app that takes it.
pub async fn package(
    State(state): State<AppState>,
    _session: AuthedSession,
    features: ClientFeatures,
    Path((id, digest)): Path<(String, String)>,
    asked: HeaderMap,
) -> Result<(HeaderMap, Body), AppError> {
    require(features.games)?;
    let id = parse_id::<GameId>(&id)?;
    let digest = GameDigest::parse(&digest).map_err(|_| AppError::NotFound)?;
    super::package(&state, id, &digest, super::copies::takes_gzip(&asked)).await
}

/// `PUT /v1/games/seat`: sit down at a game in a channel.
pub async fn sit(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<TakeGameSeatRequest>, JsonRejection>,
) -> Result<Json<GameSeatResponse>, AppError> {
    require(features.games_together)?;
    let Json(req) = body.map_err(json_error)?;
    let (user, device) = (session.user.id, session.session_id);
    let app = seats::Knows {
        tables: features.games_table,
        programs: features.games_program,
    };
    let sitting = async move { seats::sit(&state, user, device, turn, req, app).await };
    let seat = to_the_end(sitting).await?;
    Ok(Json(GameSeatResponse { seat }))
}

/// `DELETE /v1/games/seat`: get up. Fine without a seat, and never limited.
pub async fn get_up(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    require(features.games_together)?;
    state
        .hub
        .leave_game(session.user.id, session.session_id, turn);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/games/seat/score`: how it goes for whoever sits there, as their game says it.
pub async fn score(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<SetGameScoreRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    require(features.games_together && features.games_score)?;
    let Json(req) = body.map_err(json_error)?;
    let (user, device) = (session.user.id, session.session_id);
    state.limit_scores(user)?;
    seats::say_how_it_goes(&state, user, device, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/workspaces/{id}/games`: the workspace's switch, for whoever manages it. Everyone in
/// it is told to read their workspaces again; turned off, everyone who sits there gets up.
pub async fn switch(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<SetGamesRequest>, JsonRejection>,
) -> Result<Json<SetGamesRequest>, AppError> {
    require(features.games_together)?;
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let actor = session.user.id;
    state.limit_change(actor)?;
    to_the_end(async move {
        let mut tx = state.pool.begin().await?;
        standing::ensure_may(&mut tx, actor, workspace, Power::ManageSettings).await?;
        let changed = sqlx::query("UPDATE workspaces SET games = $2 WHERE id = $1 AND games <> $2")
            .bind(workspace.as_uuid())
            .bind(req.enabled)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 1;
        if changed {
            let action = match req.enabled {
                true => AuditAction::GamesEnabled,
                false => AuditAction::GamesDisabled,
            };
            moderation::record(&mut tx, workspace, actor, action, None, "").await?;
        }
        tx.commit().await?;
        // Also when it was so already: what follows a change may have failed the last time.
        let members = workspaces::member_ids(&mut *state.pool.acquire().await?, workspace).await?;
        if !req.enabled {
            seats::recheck(&state, &members).await;
        }
        if changed {
            state.directory_changed(&members);
        }
        Ok(Json(req))
    })
    .await
}
