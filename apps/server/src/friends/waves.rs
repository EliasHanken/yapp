//! Waves (`waves.v1`): `POST /v1/friends/{user_id}/wave`, a silent hello between friends.
//! Held in memory only: the frame goes to the friend's devices and is gone. One rests until
//! it's answered or its time is up, so nobody is waved at over and over. Whether it was
//! passed on isn't said: it would tell of Do Not Disturb, or of someone who hides.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::UserId;
use yapp_protocol::friends::WAVE_WAITS_MINUTES;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::RateLimitKind;

use super::friends;
use super::http::require;
use crate::app::AppState;
use crate::auth::{AuthedSession, LoginLimiter};
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::http::parse_id;
use crate::hub::Audience;

/// Holds one wave per pair and direction.
pub(crate) fn limiter() -> LoginLimiter {
    LoginLimiter::new(1, Duration::from_secs(u64::from(WAVE_WAITS_MINUTES) * 60))
}

/// `POST /v1/friends/{user_id}/wave`.
pub async fn wave(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(to): Path<String>,
) -> Result<StatusCode, AppError> {
    require(features)?;
    let (me, to) = (session.user.id, parse_id::<UserId>(&to)?);
    state.limit_change(me)?;
    let friends: bool = sqlx::query_scalar(concat!("SELECT ", friends!("$1", "$2")))
        .bind(me.as_uuid())
        .bind(to.as_uuid())
        .fetch_one(&state.pool)
        .await?;
    if !friends {
        return Err(AppError::NotFound);
    }
    let theirs = format!("{to} {me}");
    if state.wave_limiter.counted(&theirs) > 0 {
        // It answers theirs: that hello is done, and either may begin another.
        state.wave_limiter.forget(&theirs);
    } else {
        let mine = state.wave_limiter.check(&format!("{me} {to}"));
        mine.map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: Some(RateLimitKind::Waves),
        })?;
    }
    if state.hub.takes_waves(to) {
        // An app from before waves ignores a frame it doesn't know.
        let waved = ServerFrame::FriendWaved { from: me };
        state.hub.send_to_user_as(to, &waved, Audience::Friends);
    }
    Ok(StatusCode::NO_CONTENT)
}
