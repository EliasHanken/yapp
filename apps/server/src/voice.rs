//! Voice channels (M2a slice 1): who may join which room, and keeping the hub's seats in
//! step with access and with what each person may send ([`rights`]). The seats
//! themselves live in the hub ([`crate::hub`]).
//! A direct or group conversation's room is its call ([`crate::calls`]).

pub mod asides;
pub mod ask;
pub mod company;
pub mod host;
pub mod http;
pub mod mutes;
pub mod restart;
pub mod rights;
pub mod terminals;
pub mod thrown;
pub mod turn;

use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, SessionId, UserId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::http::{JoinVoiceRequest, JoinVoiceResponse, MediaGrantDto, UpdateVoiceRequest};
use yapp_protocol::ping::{MAX_RTT_MS, VoicePingRequest};
use yapp_protocol::share::{ShareSlot, StartShareRequest};

use crate::app::AppState;
use crate::authz;
use crate::calls;
use crate::direct_calls;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::hub::{Arrival, CameraRefused, JoinRefused, PingReported, VoiceUpdated};
use crate::media::Occupant;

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
    let arrival = Arrival::new(state.hub.seat_turn(), req.self_mute, req.self_deaf);
    let room = room_if_readable(state, user, channel).await?;
    let conversation = matches!(room, Some(Room::Conversation));
    let _seat = conversation.then(|| direct_calls::NewSeat::taking(state, user, channel));
    match room {
        None => {
            let mut conn = state.pool.acquire().await?;
            return Err(authz::refusal(&mut conn, user, channel).await);
        }
        Some(Room::Conversation) => {
            calls::join(state, user, session, channel, arrival).await?;
        }
        Some(Room::None) => {
            return Err(AppError::InvalidRequest(
                "that channel has no voice room".into(),
            ));
        }
        Some(Room::Voice) => {
            // Before they'd take a seat, which others see.
            let mut conn = state.pool.acquire().await?;
            authz::ensure_may_use(&mut conn, user, channel, ChannelUse::Join).await?;
            drop(conn);
            state
                .hub
                .join_voice(user, session, channel, arrival)
                .map_err(refused)?;
        }
    }
    let from = passes_from(state, user, channel).await;
    // Access, or what they may send, may have changed between the check and taking the
    // seat, with the recheck that follows a change running before the seat existed.
    // Looking again closes that gap, and says what the pass may send.
    let rights = match rights::refresh(state, user, channel).await {
        Err(AppError::NotFound) => {
            state.hub.leave_voice_in(user, channel);
            return Err(AppError::NotFound);
        }
        looked => looked?,
    };
    let states = state.hub.voice_states(&[channel]);
    // No pass for a seat that's elsewhere already (taken from another device meanwhile).
    let most = state.config.most_share_mbit;
    let media = state
        .media
        .as_ref()
        .zip(rights)
        .map(|(m, rights)| crate::media::grant(m.as_ref(), user, channel, rights, from, most));
    // Last, with the seat standing: an offer is only ever made between two seats.
    let direct = if conversation && features.direct_calls {
        direct_calls::offer(state, user, session, channel, false).await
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
        JoinRefused::Overtaken => {
            AppError::InvalidRequest("you left, or joined again, since asking for this".into())
        }
        JoinRefused::NothingToReclaim => AppError::NotFound,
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
    let from = passes_from(state, user, channel).await;
    let rights = rights::seated(state, user, channel).await?;
    Ok(crate::media::grant(
        media.as_ref(),
        user,
        channel,
        rights,
        from,
        state.config.most_share_mbit,
    ))
}

/// From when on a pass for the seat `user` has in `channel` is good ([`crate::media::grant`]).
/// With the seat taken: from then on nobody is taken out for the one they had before.
async fn passes_from(state: &AppState, user: UserId, channel: ChannelId) -> OffsetDateTime {
    match &state.media {
        Some(media) => media.passes_from(&Occupant::of(user, channel)).await,
        None => OffsetDateTime::now_utc(),
    }
}

/// `session`'s device started a share (M2b), or switched what it shares there, as it asked in
/// `turn`: others in its room see it. Not found without a seat on this device; forbidden where `user` may not
/// share. The media server carries a share only if the pass allows it: this is what
/// others are told, as with muting.
pub async fn start_share(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    slot: ShareSlot,
    req: StartShareRequest,
) -> Result<(), AppError> {
    state.limit(RateLimitKind::Voice, user)?;
    let channel = state
        .hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !rights::seated(state, user, channel).await?.share_screen {
        return Err(AppError::Forbidden);
    }
    let now = OffsetDateTime::now_utc();
    // The seat may have moved or ended while the rights were looked up.
    let hub = &state.hub;
    Ok(hub.start_sharing(user, session, channel, turn, (slot, req), now)?)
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
    if !rights::seated(state, user, channel).await?.camera {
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

/// `session`'s device stopped its share in `slot`. Fine if there was none.
pub fn stop_share(state: &AppState, user: UserId, session: SessionId, turn: u64, slot: ShareSlot) {
    state.hub.stop_sharing(user, session, turn, slot);
}

/// Change mute or deafen. Not found if `user` isn't in voice; unmuting is refused, with
/// the reason, where they may not speak now.
/// Unmuting or undeafening shows you louder to everyone in the channel, so it counts
/// against a limit; muting and deafening never do.
pub async fn update(
    state: &AppState,
    user: UserId,
    req: UpdateVoiceRequest,
) -> Result<(), AppError> {
    if req.self_mute == Some(false) || req.self_deaf == Some(false) {
        state.limit(RateLimitKind::Voice, user)?;
    }
    let change = || state.hub.update_voice(user, req.self_mute, req.self_deaf);
    let mut changed = change();
    let channel = state.hub.voice_channel_of(user);
    if let (VoiceUpdated::MayNotSpeak, Some(channel)) = (changed, channel) {
        // It may be over since it was last looked at.
        hold_to_rights(state, user, channel).await?;
        changed = change();
    }
    match (changed, state.hub.voice_channel_of(user)) {
        (VoiceUpdated::Done, _) => Ok(()),
        (VoiceUpdated::MayNotSpeak, Some(channel)) => {
            Err(rights::why_silent(state, user, channel).await)
        }
        (VoiceUpdated::MayNotSpeak, None) | (VoiceUpdated::NotSeated, _) => Err(AppError::NotFound),
    }
}

/// What `users` can read, or may do, changed: anyone of them in a voice channel they can
/// no longer read leaves it now, anyone who may send something else than before is held
/// to that in the call they're in, and a call they can't join any more stops ringing
/// them (on a loss of access their devices also reconnect, see
/// [`crate::hub::Hub::access_changed`]). `users` may be a whole workspace: nothing is
/// read for those neither in a call nor rung by one.
pub async fn recheck(state: &AppState, users: &[UserId]) {
    let users = &state.hub.in_or_rung(users)[..];
    calls::recheck_rings(state, users).await;
    for user in users {
        let Some(channel) = state.hub.voice_channel_of(*user) else {
            continue;
        };
        if let Err(e) = hold_to_rights(state, *user, channel).await {
            // Failing closed: someone we can't vouch for leaves.
            tracing::warn!(error = %e, "voice access recheck failed");
            state.hub.leave_voice_in(*user, channel);
        }
    }
}

/// `users` may do more again: give it back to them in the calls they're in. Nothing was
/// taken from them now, so if that can't be read they stay as they are; it's read again soon
/// ([`rights::spawn_clock`]).
pub async fn give_back(state: &AppState, users: &[UserId]) {
    for user in users {
        let Some(channel) = state.hub.voice_channel_of(*user) else {
            continue;
        };
        if let Err(e) = hold_to_rights(state, *user, channel).await {
            tracing::warn!(error = %e, %user, "reading what someone in a call may do again failed");
        }
    }
}

/// Hold `user`'s seat in `channel` to what they may do there now; it ends if they may not
/// be there. An error if that can't be read, and nothing changed.
async fn hold_to_rights(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    match rights::refresh(state, user, channel).await {
        Ok(_) => Ok(()),
        Err(AppError::NotFound) => {
            state.hub.leave_voice_in(user, channel);
            Ok(())
        }
        Err(e) => Err(e),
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

pub(crate) async fn can_read(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(authz::can_read(&mut conn, user, channel).await?)
}
