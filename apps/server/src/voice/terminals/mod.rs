//! Sharing a terminal in a call, and watching one (`terminal.v1`, T91). The seats and the
//! lists are the hub's ([`crate::hub`]), and what is on a terminal never comes here: it
//! goes through the media server, which takes it from the sharer only once told to
//! ([`crate::media::MaySend`]) and hands it only to those it's addressed to.

pub mod http;

use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{SessionId, TerminalId, UserId};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::terminal::{MAX_TERMINALS, TerminalShareDto};

use super::rights;
use crate::app::AppState;
use crate::authz;
use crate::error::AppError;
use crate::hub::{TerminalRefused, WatchRefused};

/// How long the media server may take to say that someone may send.
const CONFIRMED_WITHIN: Duration = Duration::from_secs(5);

fn not_listening() -> AppError {
    AppError::InvalidRequest("connect to the gateway with terminal.v1 first".into())
}

/// `session`'s device shares a terminal in the call it's in. Not found without a seat on
/// this device or a media service; forbidden where `user` may not share one. Unless the
/// media server says that they may send, there is no share. Whatever the error, one that
/// went on is over, as the app takes it to mean that it may send nothing.
pub(super) async fn share(
    state: &AppState,
    user: UserId,
    session: SessionId,
) -> Result<TerminalShareDto, AppError> {
    confirm(state, user, session, None).await
}

/// `session`'s device goes on with its share `id` after connecting to the media server
/// anew. Like [`share`], but not found if that share is over: the person said yes to that
/// one and to no other.
pub(super) async fn go_on(
    state: &AppState,
    user: UserId,
    session: SessionId,
    id: TerminalId,
) -> Result<(), AppError> {
    confirm(state, user, session, Some(id)).await.map(drop)
}

async fn confirm(
    state: &AppState,
    user: UserId,
    session: SessionId,
    again: Option<TerminalId>,
) -> Result<TerminalShareDto, AppError> {
    let turn = state.hub.terminal_turn();
    let shared = begin(state, user, session, turn, again).await;
    if shared.is_err() {
        state.hub.terminal_refused(user, session, turn);
    }
    shared
}

/// A new share, or `again` that one, asked for in `turn`. What an error leaves behind is
/// the caller's to end.
async fn begin(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    again: Option<TerminalId>,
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
    let begun = match again {
        Some(id) => hub.terminal_again(user, session, channel, turn, id),
        None => hub.begin_terminal(user, session, channel, turn, OffsetDateTime::now_utc()),
    };
    let share = match begun {
        Ok(share) => share,
        // The seat may have moved or ended while the rights were looked up.
        Err(TerminalRefused::NotSeated | TerminalRefused::Over) => return Err(AppError::NotFound),
        Err(TerminalRefused::NotConnected) => return Err(not_listening()),
        Err(TerminalRefused::Full) => {
            const { assert!(MAX_TERMINALS == 4, "the sentence below says so") };
            let full = "4 terminals are shared in this call: that's as many as a call may have";
            return Err(AppError::Conflict(full));
        }
    };
    let telling = crate::media::tell(media.as_ref(), hub, user, channel);
    match tokio::time::timeout(CONFIRMED_WITHIN, telling).await {
        Ok(Ok(Some(_))) if hub.terminal_confirmed(user, share.id) => Ok(share),
        // It was stopped, or its seat ended, meanwhile.
        Ok(Ok(Some(_))) => Err(AppError::NotFound),
        Ok(Ok(None)) => Err(AppError::Conflict(
            "your app isn't connected to the call yet: try again in a moment",
        )),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, %user, %channel, "letting someone share a terminal failed");
            Err(unanswered())
        }
        Err(_) => {
            tracing::warn!(%user, %channel, "the media server didn't say in time that someone may share a terminal");
            Err(unanswered())
        }
    }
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

/// `session`'s device no longer shows its terminal to `watcher`, who is remembered as long
/// as it's shared: so only someone of the room, who could watch it. Not found otherwise,
/// or if it shares none.
pub(super) async fn remove_watcher(
    state: &AppState,
    user: UserId,
    session: SessionId,
    watcher: UserId,
) -> Result<(), AppError> {
    state.limit_change(user)?;
    let hub = &state.hub;
    let channel = hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    let mut conn = state.pool.acquire().await?;
    let of_the_room = authz::can_read(&mut conn, watcher, channel).await?;
    drop(conn);
    match of_the_room && hub.remove_watcher(user, session, watcher) {
        true => Ok(()),
        false => Err(AppError::NotFound),
    }
}
