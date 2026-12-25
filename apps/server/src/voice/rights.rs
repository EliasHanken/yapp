//! What someone in a call may send follows what they may do now (T66, T84): being timed
//! out or muted for everyone, a lockdown's read-only hour and rules not agreed to reach
//! the call they're in, not only the next one. [`authz::media_rights`] decides, the hub holds the seat to it
//! ([`Hub::hold_to`]), and [`crate::media`] has the media server follow.
//!
//! [`Hub::hold_to`]: crate::hub::Hub::hold_to

use std::time::Duration;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelUse, UserId};

use crate::app::AppState;
use crate::authz::{self, MediaRights};
use crate::error::AppError;

/// How often what everyone in a call, or at a game, may do is read again, by default.
pub const READ_AGAIN_EVERY: Duration = Duration::from_secs(15);
/// How often seats are looked at for rights that were to change by themselves: a
/// time-out or a mute that ended.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Read what `user` may do in `channel`'s room now, and hold their seat there to it.
/// Returns what they may send, or `None` without a seat there; `NotFound` for someone who
/// may not be in the room, whose seat is the caller's to end.
pub(super) async fn refresh(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<Option<MediaRights>, AppError> {
    let turn = state.hub.rights_turn();
    let mut conn = state.pool.acquire().await?;
    let rights = authz::media_rights(&mut conn, user, channel).await?;
    drop(conn);
    if !rights.join {
        return Err(AppError::NotFound);
    }
    Ok(state.hub.hold_to(user, channel, turn, rights))
}

/// [`refresh`] for something only a seat there allows: `NotFound` without one.
pub(crate) async fn seated(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
) -> Result<MediaRights, AppError> {
    let rights = refresh(state, user, channel).await?;
    rights.ok_or(AppError::NotFound)
}

/// Why `user` may not speak in `channel`.
pub(crate) async fn why_silent(state: &AppState, user: UserId, channel: ChannelId) -> AppError {
    let why = async {
        let mut conn = state.pool.acquire().await?;
        crate::peace::ensure_may_act(&mut conn, user, channel).await?;
        if let Some(until) = super::mutes::muted_until(&mut conn, user, channel).await? {
            return Err(AppError::VoiceMuted(until));
        }
        authz::ensure_may_use(&mut conn, user, channel, ChannelUse::Speak).await
    };
    why.await.err().unwrap_or(AppError::Forbidden)
}

/// Give people back what a time-out or a mute took from them in a call when it ends on its
/// own, and read what everyone in a call or at a game may do again now and then, so that a
/// change nobody told us of doesn't stay apart from them for long.
pub fn spawn_clock(state: AppState) {
    tokio::spawn(async move {
        let mut look = tokio::time::interval(LOOK_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut read = tokio::time::interval(state.config.voice_recheck);
        read.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                _ = look.tick() => {}
                _ = read.tick() => {
                    if let Err(e) = read_all_again(&state).await {
                        tracing::warn!(error = %e, "reading what people in calls may do failed");
                    }
                    if let Err(e) = crate::games::seats::read_all_again(&state).await {
                        tracing::warn!(error = %e, "reading what people at games may do failed");
                    }
                    continue;
                }
            }
            let over = state.hub.rights_over(OffsetDateTime::now_utc());
            if !over.is_empty() {
                super::give_back(&state, &over).await;
            }
        }
    });
}

/// Hold every seat to what the database says now. A failed read changes nothing: the
/// next one is soon.
async fn read_all_again(state: &AppState) -> Result<(), AppError> {
    let seats = state.hub.voice_seats();
    if seats.is_empty() {
        return Ok(());
    }
    let turn = state.hub.rights_turn();
    let mut conn = state.pool.acquire().await?;
    let rights = authz::media_rights_of_each(&mut conn, &seats).await?;
    drop(conn);
    for ((user, channel), rights) in seats.into_iter().zip(rights) {
        if rights.join {
            state.hub.hold_to(user, channel, turn, rights);
        } else {
            super::recheck(state, &[user]).await;
        }
    }
    Ok(())
}
