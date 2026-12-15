//! Voice channels (M2a slice 1): who may join which room, and keeping the hub's seats in
//! step with access. The seats themselves live in the hub ([`crate::hub`]).
//! A direct or group conversation's room is its call ([`crate::calls`]).

use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelMedium, SessionId, UserId};
use yapp_protocol::http::{JoinVoiceRequest, JoinVoiceResponse, MediaGrantDto, UpdateVoiceRequest};

use crate::app::AppState;
use crate::authz;
use crate::calls;
use crate::error::AppError;
use crate::hub::JoinRefused;

/// How long a seat is held after its device's last connection drops.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(30);

/// Join `channel`'s voice room from `session`, leaving any other. In a conversation
/// that starts or answers its call.
pub async fn join(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    req: JoinVoiceRequest,
) -> Result<JoinVoiceResponse, AppError> {
    let states = match room_if_readable(state, user, channel).await? {
        None => return Err(AppError::NotFound),
        Some(Room::Conversation) => calls::join(state, user, session, channel, req).await?,
        Some(Room::None) => {
            return Err(AppError::InvalidRequest(
                "that channel has no voice room".into(),
            ));
        }
        Some(Room::Voice) => state
            .hub
            .join_voice(user, session, channel, req.self_mute, req.self_deaf)
            .map_err(refused)?,
    };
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

/// The error for a join the hub refused.
pub(crate) fn refused(refused: JoinRefused) -> AppError {
    match refused {
        JoinRefused::NotConnected => {
            AppError::InvalidRequest("connect to the gateway before joining voice".into())
        }
        JoinRefused::Full => AppError::InvalidRequest("that voice channel is full".into()),
        JoinRefused::Limited { retry_after_s } => AppError::RateLimited { retry_after_s },
    }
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
/// read leaves it now, and a call they can't join any more stops ringing them (their
/// devices also reconnect, see [`crate::hub::Hub::access_changed`]).
pub async fn recheck(state: &AppState, users: &[UserId]) {
    calls::recheck_rings(state, users).await;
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

/// What kind of voice room a channel has.
enum Room {
    /// A voice channel's.
    Voice,
    /// A direct or group conversation's: its call.
    Conversation,
    /// None: a text channel.
    None,
}

async fn room_if_readable(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<Option<Room>, AppError> {
    const SQL: &str = concat!(
        "SELECT c.kind = 'direct', c.medium FROM channels c WHERE c.id = $1 AND ",
        authz::readable_predicate!("$2")
    );
    let found: Option<(bool, String)> = sqlx::query_as(SQL)
        .bind(channel.as_uuid())
        .bind(user.as_uuid())
        .fetch_optional(&state.pool)
        .await?;
    let Some((direct, medium)) = found else {
        return Ok(None);
    };
    if direct {
        return Ok(Some(Room::Conversation));
    }
    match ChannelMedium::parse(&medium) {
        Some(ChannelMedium::Voice) => Ok(Some(Room::Voice)),
        Some(ChannelMedium::Text) => Ok(Some(Room::None)),
        None => Err(AppError::Internal(anyhow::anyhow!(
            "unknown medium {medium:?}"
        ))),
    }
}

pub(crate) async fn can_read(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(authz::can_read(&mut conn, user, channel).await?)
}
