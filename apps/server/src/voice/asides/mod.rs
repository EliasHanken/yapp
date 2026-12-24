//! Side talk (`voice.aside.v1`, docs/plans/2026-12-22-side-talk.md, T99): in a call, talking
//! to a few people in it without the others hearing. This server never gets the sound. It
//! says who may be talked to and tells everyone who sees the call who talks to whom; the
//! speaker's app has the media server hand the track to those alone, and a listener's app
//! plays it only if this server says that it's meant for them.
//!
//! Someone who can't be reached is refused in one way for every reason, so that it doesn't
//! show that they blocked the speaker.

pub mod http;

use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::aside::{AsideTo, MAX_ASIDE};
use yapp_protocol::http::RateLimitKind;

use super::rights;
use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{AsideRefused, TalkRefused};

/// To a request that crossed a later one: what that said stands.
const OVERTAKEN: AppError = AppError::Conflict("you asked for something else since");

/// Whether others may talk aside to `user`.
pub async fn reachable(pool: &PgPool, user: UserId) -> Result<bool, AppError> {
    let reachable = sqlx::query_scalar("SELECT aside_reachable FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_one(pool)
        .await?;
    Ok(reachable)
}

/// `user` chooses whether others may talk aside to them. Turned off, whoever does now
/// stops.
async fn set_reachable(state: &AppState, user: UserId, reachable: bool) -> Result<(), AppError> {
    sqlx::query("UPDATE users SET aside_reachable = $2 WHERE id = $1")
        .bind(user.as_uuid())
        .bind(reachable)
        .execute(&state.pool)
        .await?;
    if !reachable {
        state.hub.out_of_asides(&[user]);
    }
    Ok(())
}

/// Which of `people` turned side talk off.
async fn closed(pool: &PgPool, people: AsideTo) -> Result<Vec<UserId>, AppError> {
    let ids: Vec<Uuid> = people.people().map(|who| who.as_uuid()).collect();
    let closed: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1) AND NOT aside_reachable")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(closed.into_iter().map(UserId::from_uuid).collect())
}

/// `session`'s device talks aside to `to` from now on. Not found without a seat on it;
/// refused where `user` may not speak, and if one of `to` can't be reached: then whom they
/// had chosen before stands. So does what was asked for after `turn`.
async fn choose(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    to: &[UserId],
) -> Result<(), AppError> {
    state.limit(RateLimitKind::Asides, user)?;
    let to = few_others(user, to)?;
    let channel = state
        .hub
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    if !rights::seated(state, user, channel).await?.speak {
        return Err(rights::why_silent(state, user, channel).await);
    }
    let off = closed(&state.pool, to).await?;
    match state
        .hub
        .choose_aside(user, session, channel, turn, to, &off)
    {
        Ok(()) => {}
        // The seat may have moved or ended while the rights were looked up.
        Err(AsideRefused::NotSeated) => return Err(AppError::NotFound),
        Err(AsideRefused::Unreachable(who)) => return Err(unreachable(state, channel, who).await?),
        Err(AsideRefused::Overtaken) => return Err(OVERTAKEN),
    }
    // Someone may have turned it off between the look and being chosen: then nobody was
    // there to take them off. Looking again closes that gap.
    match closed(&state.pool, to).await {
        Ok(off) if off.is_empty() => Ok(()),
        Ok(off) => {
            state.hub.out_of_asides(&off);
            Ok(())
        }
        Err(e) => {
            state.hub.end_aside(user, session, turn);
            Err(e)
        }
    }
}

/// `to` as one to [`MAX_ASIDE`] people, `user` not among them.
fn few_others(user: UserId, to: &[UserId]) -> Result<AsideTo, AppError> {
    let few: AsideTo = to.iter().copied().collect();
    // Whoever didn't fit isn't in it.
    let all = to.iter().all(|who| few.has(*who));
    if few.is_empty() || few.has(user) || !all {
        return Err(AppError::InvalidRequest(format!(
            "choose 1 to {MAX_ASIDE} others in the call"
        )));
    }
    Ok(few)
}

/// The refusal about `who`: which of them, if they're in `channel`'s call, where the asker
/// sees them anyway.
async fn unreachable(
    state: &AppState,
    channel: ChannelId,
    who: UserId,
) -> Result<AppError, AppError> {
    let there = state.hub.voice_channel_of(who) == Some(channel);
    let name: Option<String> =
        sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1 AND $2")
            .bind(who.as_uuid())
            .bind(there)
            .fetch_optional(&state.pool)
            .await?;
    Ok(AppError::AsideUnreachable(name.map(|name| (who, name))))
}

/// `session`'s device began or stopped talking to those chosen, as it said in `turn`.
/// Stopping is always fine and never limited: a mark that can't be taken back would say
/// something untrue.
fn talk(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    on: bool,
) -> Result<(), AppError> {
    if on {
        state.limit(RateLimitKind::Asides, user)?;
    }
    match state.hub.talk_aside(user, session, turn, on) {
        Err(_) if !on => Ok(()),
        Err(TalkRefused::NobodyChosen) => Err(AppError::NotFound),
        Err(TalkRefused::Deafened) => Err(AppError::Conflict(
            "you're deafened: undeafen to talk aside",
        )),
        Err(TalkRefused::Overtaken) => Err(OVERTAKEN),
        Ok(()) => Ok(()),
    }
}
