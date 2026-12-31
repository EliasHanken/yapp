//! `PUT /v1/account/doing` (`doing.v1`, docs/plans/2026-12-30-playing.md): what a device's
//! person is doing, such as the game they play, for their friends. The hub alone holds it,
//! and decides who's told ([`crate::hub::Hub::set_doing`]). It's written nowhere else: not
//! in the database, a log, an export or an error.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use yapp_domain::DoingName;
use yapp_protocol::doing::{DoingDto, SetDoingRequest};
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::json_error;

/// `PUT /v1/account/doing`. That it's over is always taken, limit or not. A refused one ends
/// what the device said before, which isn't so any more.
pub async fn set(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<SetDoingRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    if !features.doing {
        return Err(AppError::UnknownEndpoint);
    }
    let said = match body.map_err(json_error) {
        Ok(Json(SetDoingRequest { doing: Some(doing) })) => says(&state, &session, doing).await,
        Ok(Json(SetDoingRequest { doing: None })) => {
            state.hub.clear_doing(session.user.id, session.session_id);
            Ok(())
        }
        Err(e) => Err(e),
    };
    if said.is_err() {
        state.hub.clear_doing(session.user.id, session.session_id);
    }
    said.map(|()| StatusCode::NO_CONTENT)
}

async fn says(state: &AppState, session: &AuthedSession, doing: DoingDto) -> Result<(), AppError> {
    let user = session.user.id;
    state.limit(RateLimitKind::Presence, user)?;
    let name =
        DoingName::parse(&doing.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let doing = DoingDto {
        kind: doing.kind,
        name: name.as_str().to_owned(),
    };
    let friends = crate::presence::friends(&state.pool, user).await?;
    (state.hub).set_doing(user, session.session_id, doing, &friends);
    Ok(())
}
