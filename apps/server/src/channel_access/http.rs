//! `/v1/channels/{id}/access` (`channel.access.v1`). Apps without it are answered as on an
//! unknown route.

use std::time::Instant;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use yapp_domain::ChannelId;
use yapp_protocol::channel_access::{ChannelAccessResponse, SetChannelAccessRequest};
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

fn known_to(features: ClientFeatures) -> Result<(), AppError> {
    match features.channel_access {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

/// `GET /v1/channels/{id}/access`.
pub async fn get(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
) -> Result<Json<ChannelAccessResponse>, AppError> {
    known_to(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let access = super::get(&state.pool, session.user.id, channel).await?;
    Ok(Json(access))
}

/// `PUT /v1/channels/{id}/access`.
pub async fn set(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<SetChannelAccessRequest>, JsonRejection>,
) -> Result<Json<ChannelAccessResponse>, AppError> {
    known_to(features)?;
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Roles, me)?;
    to_the_end(async move {
        // Taken before the change: the hub won't let it undo a loss of access after it.
        let as_of = Instant::now();
        let (access, done) = super::set(&state.pool, me, channel, req).await?;
        if let Some(done) = done {
            done.take_hold(&state, channel, as_of).await;
        }
        Ok(Json(access))
    })
    .await
}
