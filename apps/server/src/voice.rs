//! Voice channels (M2a slice 1): who may join which room, and keeping the hub's seats in
//! step with access. The seats themselves live in the hub ([`crate::hub`]).
//! A direct or group conversation's room is its call ([`crate::calls`]).

use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelMedium, SessionId, UserId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::http::{JoinVoiceRequest, JoinVoiceResponse, MediaGrantDto, UpdateVoiceRequest};
use yapp_protocol::ping::{MAX_RTT_MS, VoicePingRequest};
use yapp_protocol::share::StartShareRequest;

use crate::app::AppState;
use crate::authz;
use crate::calls;
use crate::direct_calls;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::hub::{CameraRefused, JoinRefused, PingReported};

/// How long a seat is held after its device's last connection drops.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(30);
/// How long round trips reported in a room are gathered before they go out together
/// (`voice.pings`): one frame per seat holder per this, instead of one per report.
pub const PING_BATCH: Duration = Duration::from_secs(2);
/// A round trip older than this isn't sent any more: its device stopped reporting (apps
/// report every 5 s, so this is three missed reports).
pub const PING_STALE: Duration = Duration::from_secs(15);
/// Cameras on at once in one call, by default (the founder, 2026-12-21).
pub const MAX_CAMERAS: usize = 12;

/// Join `channel`'s voice room from `session`, leaving any other. In a conversation
/// that starts or answers its call, and an app that speaks direct calls (`features`)
/// is told if the call may go direct ([`direct_calls::offer`]).
pub async fn join(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    req: JoinVoiceRequest,
    features: ClientFeatures,
) -> Result<JoinVoiceResponse, AppError> {
    let room = room_if_readable(state, user, channel).await?;
    let conversation = matches!(room, Some(Room::Conversation));
    let states = match room {
        None => {
            let mut conn = state.pool.acquire().await?;
            return Err(authz::refusal(&mut conn, user, channel).await);
        }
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
    // follows a change running before the seat existed. Looking again closes that gap,
    // and says what the pass may send.
    let rights = media_rights(state, user, channel).await?;
    if !rights.join {
        state.hub.leave_voice_in(user, channel);
        return Err(AppError::NotFound);
    }
    let now = OffsetDateTime::now_utc();
    let media = state
        .media
        .as_ref()
        .map(|m| crate::media::grant(m.as_ref(), user, channel, rights, now));
    // Last, with the seat standing: an offer is only ever made between two seats.
    let direct = if conversation && features.direct_calls {
        direct_calls::offer(state, user, session, channel).await
    } else {
        None
    };
    Ok(JoinVoiceResponse {
        states,
        media,
        direct,
    })
}

/// The error for a join the hub refused.
pub(crate) fn refused(refused: JoinRefused) -> AppError {
    match refused {
        JoinRefused::NotConnected => {
            AppError::InvalidRequest("connect to the gateway before joining voice".into())
        }
        JoinRefused::Full => AppError::InvalidRequest("that voice channel is full".into()),
        // Only starting a call is limited when joining.
        JoinRefused::Limited { retry_after_s } => AppError::RateLimited {
            retry_after_s,
            limit: Some(RateLimitKind::Calls),
        },
    }
}

/// A fresh pass into the room of the seat `session` holds, to reconnect its audio. Not
/// found without a seat on this device or a media service.
pub async fn media_grant(
    state: &AppState,
    user: UserId,
    session: SessionId,
) -> Result<MediaGrantDto, AppError> {
    let media = state.media.as_ref().ok_or(AppError::NotFound)?;
    let channel = state
        .hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    let rights = media_rights(state, user, channel).await?;
    if !rights.join {
        return Err(AppError::NotFound);
    }
    let now = OffsetDateTime::now_utc();
    Ok(crate::media::grant(
        media.as_ref(),
        user,
        channel,
        rights,
        now,
    ))
}

/// `session`'s device started sharing (M2b), or switched what it shares: others in its
/// room see it. Not found without a seat on this device; forbidden where `user` may not
/// share. The media server carries a share only if the pass allows it: this is what
/// others are told, as with muting.
pub async fn start_share(
    state: &AppState,
    user: UserId,
    session: SessionId,
    req: StartShareRequest,
) -> Result<(), AppError> {
    state.limit(RateLimitKind::Voice, user)?;
    let channel = state
        .hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !media_rights(state, user, channel).await?.share_screen {
        return Err(AppError::Forbidden);
    }
    let now = OffsetDateTime::now_utc();
    // The seat may have moved or ended while the rights were looked up.
    if state
        .hub
        .start_sharing(user, session, channel, req.kind, now)
    {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

/// `session`'s device turned its camera on (`camera.v1`): others in its room see it.
/// Not found without a seat on this device; forbidden where `user` may not send video,
/// timed out included; refused when the room has [`crate::app::Config::voice_max_cameras`]
/// on already. As with shares, the media server carries the camera only if the pass
/// allows it: this is what others are told.
pub async fn start_camera(
    state: &AppState,
    user: UserId,
    session: SessionId,
) -> Result<(), AppError> {
    state.limit(RateLimitKind::Voice, user)?;
    let channel = state
        .hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !media_rights(state, user, channel).await?.camera {
        return Err(AppError::Forbidden);
    }
    let max = state.config.voice_max_cameras;
    // The seat may have moved or ended while the rights were looked up.
    match state.hub.start_camera(user, session, channel, max) {
        Ok(()) => Ok(()),
        Err(CameraRefused::NotSeated) => Err(AppError::NotFound),
        Err(CameraRefused::Full) => Err(AppError::CamerasFull(max)),
    }
}

/// `session`'s device turned its camera off. Fine if it wasn't on.
pub fn stop_camera(state: &AppState, user: UserId, session: SessionId) {
    state.hub.stop_camera(user, session);
}

/// `session`'s device reports its round trip to the media server (`voice.ping.v1`):
/// kept on its seat, clamped to [`MAX_RTT_MS`], and sent with the room's others to the
/// devices holding its seats a moment later ([`PING_BATCH`]), until it is older than
/// [`PING_STALE`]. Not found without a seat on this device; limited per person (across
/// their devices), since each report reaches everyone in the call.
pub fn report_ping(
    state: &AppState,
    user: UserId,
    session: SessionId,
    req: VoicePingRequest,
) -> Result<(), AppError> {
    state.limit(RateLimitKind::VoicePings, user)?;
    let rtt_ms = req.rtt_ms.min(MAX_RTT_MS);
    match state
        .hub
        .report_ping(user, session, rtt_ms, std::time::Instant::now())
    {
        PingReported::NotSeated => Err(AppError::NotFound),
        PingReported::Kept => Ok(()),
        PingReported::First(channel) => {
            let hub = state.hub.clone();
            let (wait, max_age) = (state.config.voice_ping_batch, state.config.voice_ping_stale);
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                hub.send_pings(channel, std::time::Instant::now(), max_age);
            });
            Ok(())
        }
    }
}

/// `session`'s device stopped sharing. Fine if it wasn't.
pub fn stop_share(state: &AppState, user: UserId, session: SessionId) {
    state.hub.stop_sharing(user, session);
}

/// Change mute or deafen. Not found if `user` isn't in voice.
/// Unmuting or undeafening shows you louder to everyone in the channel, so it counts
/// against a limit; muting and deafening never do.
pub fn update(state: &AppState, user: UserId, req: UpdateVoiceRequest) -> Result<(), AppError> {
    if req.self_mute == Some(false) || req.self_deaf == Some(false) {
        state.limit(RateLimitKind::Voice, user)?;
    }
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
        Some(ChannelMedium::Text | ChannelMedium::Forum) => Ok(Some(Room::None)),
        // `parse` never gives Unknown; both mean the database holds something odd.
        Some(ChannelMedium::Unknown) | None => Err(AppError::Internal(anyhow::anyhow!(
            "unknown medium {medium:?}"
        ))),
    }
}

/// [`authz::media_rights`], on a connection from the pool.
async fn media_rights(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<authz::MediaRights, AppError> {
    let mut conn = state.pool.acquire().await?;
    authz::media_rights(&mut conn, user, channel).await
}

pub(crate) async fn can_read(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(authz::can_read(&mut conn, user, channel).await?)
}
