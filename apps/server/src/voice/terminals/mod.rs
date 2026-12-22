//! Sharing a terminal in a call, and watching one (`terminal.v1`, T91). The seats and the
//! lists are the hub's ([`crate::hub`]), and what is on a terminal never comes here: it
//! goes through the media server, which takes it from the sharer only once told to
//! ([`crate::media::MaySend`]) and hands it only to those it's addressed to.

pub mod http;

use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{SessionId, UserId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::terminal::{MAX_TERMINALS, TerminalShareDto};

use super::rights;
use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{TerminalRefused, WatchRefused};

/// How long the media server may take to say that someone may send.
const CONFIRMED_WITHIN: Duration = Duration::from_secs(5);

fn not_listening() -> AppError {
    AppError::InvalidRequest("connect to the gateway with terminal.v1 first".into())
}

/// `session`'s device shares a terminal in the call it's in, or goes on sharing it after
/// connecting to the media server anew. Not found without a seat on this device or a
/// media service; forbidden where `user` may not share one. Unless the media server says
/// that they may send, there is no share: also one that went on is over.
pub(super) async fn share(
    state: &AppState,
    user: UserId,
    session: SessionId,
) -> Result<TerminalShareDto, AppError> {
    state.limit(RateLimitKind::Voice, user)?;
    let media = state.media.as_ref().ok_or(AppError::NotFound)?;
    let hub = &state.hub;
    let channel = hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !rights::seated(state, user, channel).await?.share_terminal {
        return Err(AppError::Forbidden);
    }
    let now = OffsetDateTime::now_utc();
    let share = match hub.begin_terminal(user, session, channel, now) {
        Ok(share) => share,
        // The seat may have moved or ended while the rights were looked up.
        Err(TerminalRefused::NotSeated) => return Err(AppError::NotFound),
        Err(TerminalRefused::NotConnected) => return Err(not_listening()),
        Err(TerminalRefused::Full) => {
            const { assert!(MAX_TERMINALS == 4, "the sentence below says so") };
            let full = "4 terminals are shared in this call: that's as many as a call may have";
            return Err(AppError::Conflict(full));
        }
    };
    let telling = crate::media::tell(media.as_ref(), hub, user, channel);
    let refused = match tokio::time::timeout(CONFIRMED_WITHIN, telling).await {
        Ok(Ok(Some(_))) if hub.terminal_confirmed(user, share.id) => return Ok(share),
        // It was stopped, or its seat ended, meanwhile.
        Ok(Ok(Some(_))) => AppError::NotFound,
        Ok(Ok(None)) => {
            AppError::Conflict("your app isn't connected to the call yet: try again in a moment")
        }
        Ok(Err(e)) => {
            tracing::warn!(error = %e, %user, %channel, "letting someone share a terminal failed");
            unanswered()
        }
        Err(_) => {
            tracing::warn!(%user, %channel, "the media server didn't say in time that someone may share a terminal");
            unanswered()
        }
    };
    hub.end_terminal(user, share.id);
    Err(refused)
}

fn unanswered() -> AppError {
    AppError::Unavailable("the call's media server didn't answer, so the terminal isn't shared")
}

/// `session`'s device stopped sharing its terminal. Fine if it shared none.
pub(super) fn stop(state: &AppState, user: UserId, session: SessionId) {
    if let Some(id) = state.hub.terminal_of(user, session) {
        state.hub.end_terminal(user, id);
    }
}

/// `session`'s device watches the terminal `sharer` shares in the call they're both in, or
/// needs a fresh screen of it. Not found if there is none there; forbidden if the sharer
/// doesn't show it to `user` (it isn't said why), or `user` may not watch one there.
pub(super) async fn watch(
    state: &AppState,
    user: UserId,
    session: SessionId,
    sharer: UserId,
) -> Result<(), AppError> {
    state.limit_change(user)?;
    let hub = &state.hub;
    let channel = hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !rights::seated(state, user, channel).await?.watch_terminal {
        return Err(AppError::Forbidden);
    }
    let watched = hub.watch_terminal(user, session, sharer, Instant::now());
    watched.map_err(|refused| match refused {
        WatchRefused::NotThere => AppError::NotFound,
        WatchRefused::NotConnected => not_listening(),
        WatchRefused::NotForYou => AppError::Forbidden,
        WatchRefused::TooSoon { retry_after_s } => AppError::RateLimited {
            retry_after_s,
            limit: None,
        },
    })
}

/// `session`'s device no longer shows its terminal to `watcher`. Not found if it shares
/// none.
pub(super) fn remove_watcher(
    state: &AppState,
    user: UserId,
    session: SessionId,
    watcher: UserId,
) -> Result<(), AppError> {
    match state.hub.remove_watcher(user, session, watcher) {
        true => Ok(()),
        false => Err(AppError::NotFound),
    }
}
