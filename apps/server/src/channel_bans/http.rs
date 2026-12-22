//! `/v1/channels/{id}/bans` (`channel.bans.v1`). Apps without it are answered as on an
//! unknown route.

use std::time::Instant;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::channel_bans::{ChannelBansResponse, KeepOutRequest};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.channel_bans {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `PUT /v1/channels/{id}/bans/{user}`.
pub async fn keep_out(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, user)): Path<(String, String)>,
    body: Result<Json<KeepOutRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let target = parse_id::<UserId>(&user)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        super::keep_out(&state.pool, session.user.id, channel, target, &req).await?;
        super::lost(&state, target, channel).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/channels/{id}/bans/{user}`.
pub async fn let_back_in(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((channel, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    known_to(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let target = parse_id::<UserId>(&user)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        // Taken before the change: the hub won't let it undo a loss of access after it.
        let as_of = Instant::now();
        if super::let_back_in(&state.pool, session.user.id, channel, target).await? {
            super::regained(&state, target, channel, as_of).await?;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `GET /v1/channels/{id}/bans`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
) -> Result<Json<ChannelBansResponse>, AppError> {
    known_to(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let bans = super::list(&state.pool, session.user.id, channel).await?;
    Ok(Json(ChannelBansResponse { bans }))
}
