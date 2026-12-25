//! Playing a sound to the call someone is in. The server says who played what and no more:
//! no audio goes through it, and nothing of it is stored.

use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, SessionId, SoundId, UserId};
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{SoundPlayed, SoundRefused};
use crate::voice::rights;

/// Play `sound` in the voice room `session`'s device sits in, as `user`: whoever may speak
/// there may, also while they have muted themselves. Not found without a seat on this
/// device, and for a sound that isn't of that room's workspace.
pub(super) async fn play(
    state: &AppState,
    user: UserId,
    session: SessionId,
    sound: SoundId,
) -> Result<(), AppError> {
    // Before anything is looked up, so that trying costs as much as playing.
    let counted = state.limit_at(RateLimitKind::Sounds, user)?;
    let room = state
        .hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !rights::seated(state, user, room).await?.speak {
        return Err(rights::why_silent(state, user, room).await);
    }
    let length = playable(state, room, sound).await?;
    // The seat, or what they may do there, may have changed meanwhile: the hub looks again.
    let played = SoundPlayed {
        by: user,
        session,
        room,
        sound,
        length,
    };
    let limit = state.config.sounds_per_room;
    match state.hub.play_sound(played, limit, Instant::now()) {
        Ok(()) => Ok(()),
        Err(SoundRefused::NotSeated) => Err(AppError::NotFound),
        Err(SoundRefused::MayNotSpeak) => Err(rights::why_silent(state, user, room).await),
        Err(SoundRefused::Wait(wait)) => {
            // Others' sounds don't use up your turn.
            state.forgive(RateLimitKind::Sounds, user, counted);
            Err(AppError::RateLimited {
                retry_after_s: wait.as_millis().div_ceil(1000).try_into().unwrap_or(1),
                limit: Some(RateLimitKind::Sounds),
            })
        }
    }
}

/// How long `sound` plays, if it can be played in `room`: a voice room of the sound's own
/// workspace, where the soundboard is on. The call of a conversation is never one.
async fn playable(state: &AppState, room: ChannelId, sound: SoundId) -> Result<Duration, AppError> {
    let found: Option<(i32, bool)> = sqlx::query_as(
        "SELECT s.duration_ms, w.soundboard FROM sounds s \
         JOIN workspaces w ON w.id = s.workspace_id \
         JOIN channels c ON c.workspace_id = w.id AND c.medium = 'voice' \
         WHERE s.id = $1 AND c.id = $2",
    )
    .bind(sound.as_uuid())
    .bind(room.as_uuid())
    .fetch_optional(&state.pool)
    .await?;
    let (duration_ms, on) = found.ok_or(AppError::NotFound)?;
    if !on {
        return Err(AppError::InvalidRequest(
            "the soundboard is off in this workspace".into(),
        ));
    }
    let duration_ms = u64::try_from(duration_ms).map_err(|e| AppError::Internal(e.into()))?;
    Ok(Duration::from_millis(duration_ms))
}
