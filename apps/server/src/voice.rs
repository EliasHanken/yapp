//! Voice channels (M2a slice 1): who may join which room, and keeping the hub's seats in
//! step with access. The seats themselves live in the hub ([`crate::hub`]).

use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelMedium, SessionId, UserId};
use yapp_protocol::http::{JoinVoiceRequest, JoinVoiceResponse, MediaGrantDto, UpdateVoiceRequest};

use crate::app::AppState;
use crate::authz;
use crate::error::AppError;
use crate::hub::JoinRefused;

/// How long a seat is held after its device's last connection drops.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(30);

/// Join `channel`'s voice room from `session`, leaving any other.
pub async fn join(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    req: JoinVoiceRequest,
) -> Result<JoinVoiceResponse, AppError> {
    match medium_if_readable(state, user, channel).await? {
        None => return Err(AppError::NotFound),
        Some(ChannelMedium::Text) => {
            return Err(AppError::InvalidRequest(
                "that channel has no voice room".into(),
            ));
        }
        Some(ChannelMedium::Voice) => {}
    }
    let states = state
        .hub
        .join_voice(user, session, channel, req.self_mute, req.self_deaf)
        .map_err(|refused| match refused {
            JoinRefused::NotConnected => {
                AppError::InvalidRequest("connect to the gateway before joining voice".into())
            }
            JoinRefused::Full => AppError::InvalidRequest("that voice channel is full".into()),
        })?;
    // Access may have gone between the check and taking the seat, with the recheck that
    // follows a change running before the seat existed. Looking again closes that gap.
    if !can_read(state, user, channel).await? {
        state.hub.leave_voice_in(user, channel);
        return Err(AppError::NotFound);
    }
    let media = state
        .media
        .as_ref()
        .map(|m| crate::media::grant(m.as_ref(), user, channel, OffsetDateTime::now_utc()));
    Ok(JoinVoiceResponse { states, media })
}

/// A fresh pass into the room of the seat `session` holds, to reconnect its audio. Not
/// found without a seat on this device or a media service.
pub fn media_grant(
    state: &AppState,
    user: UserId,
    session: SessionId,
) -> Result<MediaGrantDto, AppError> {
    let media = state.media.as_ref().ok_or(AppError::NotFound)?;
    match state.hub.voice_seat_of(user) {
        Some((channel, seat)) if seat == session => Ok(crate::media::grant(
            media.as_ref(),
            user,
            channel,
            OffsetDateTime::now_utc(),
        )),
        _ => Err(AppError::NotFound),
    }
}

/// Change mute or deafen. Not found if `user` isn't in voice.
pub fn update(state: &AppState, user: UserId, req: UpdateVoiceRequest) -> Result<(), AppError> {
    if state.hub.update_voice(user, req.self_mute, req.self_deaf) {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

/// What `users` can read changed: anyone of them in a voice channel they can no longer
/// read leaves it now (their devices also reconnect, see [`crate::hub::Hub::access_changed`]).
pub async fn recheck(state: &AppState, users: &[UserId]) {
    for user in users {
        let Some(channel) = state.hub.voice_channel_of(*user) else {
            continue;
        };
        match can_read(state, *user, channel).await {
            Ok(true) => {}
            Ok(false) => state.hub.leave_voice_in(*user, channel),
            Err(e) => {
                // Failing closed: someone we can't vouch for leaves.
                tracing::warn!(error = %e, "voice access recheck failed");
                state.hub.leave_voice_in(*user, channel);
            }
        }
    }
}

/// A gateway connection of `session` ended: if its device held `user`'s seat and has no
/// other connection, the seat ends after the grace period unless the device comes back.
pub fn device_gone(state: &AppState, user: UserId, session: SessionId) {
    let Some(drop_id) = state.hub.voice_device_gone(user, session) else {
        return;
    };
    let hub = state.hub.clone();
    let grace = state.config.voice_grace;
    tokio::spawn(async move {
        tokio::time::sleep(grace).await;
        hub.expire_voice(user, drop_id);
    });
}

async fn medium_if_readable(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<Option<ChannelMedium>, AppError> {
    const SQL: &str = concat!(
        "SELECT c.medium FROM channels c WHERE c.id = $1 AND ",
        authz::readable_predicate!("$2")
    );
    let medium: Option<String> = sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(user.as_uuid())
        .fetch_optional(&state.pool)
        .await?;
    medium
        .map(|m| {
            ChannelMedium::parse(&m)
                .ok_or_else(|| AppError::Internal(anyhow::anyhow!("unknown medium {m:?}")))
        })
        .transpose()
}

async fn can_read(state: &AppState, user: UserId, channel: ChannelId) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(authz::can_read(&mut conn, user, channel).await?)
}
