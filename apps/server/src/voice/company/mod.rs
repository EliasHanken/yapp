//! Who watches a shared screen in a call (`voice.company.v1`), and sharing only sound and
//! listening to it (`voice.listen.v1`, T136). Who is with whom is the hub's
//! ([`crate::hub`]), in memory only. What is shared never comes here, and neither does the
//! name of a program end up in a log or the database.

pub mod http;

use sqlx::PgConnection;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ProgramName, SessionId, UserId};
use yapp_protocol::company::{ListenRequest, OnlySoundGoingOn, OnlySoundRequest, WatchRequest};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::share::ShareSlot;

use super::rights;
use super::turn::OVERTAKEN;
use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{CompanyRefused, OnlySound};
use crate::word_filter;

impl From<CompanyRefused> for AppError {
    fn from(refused: CompanyRefused) -> Self {
        match refused {
            CompanyRefused::NotThere => AppError::NotFound,
            CompanyRefused::Blocked => AppError::Forbidden,
            CompanyRefused::Overtaken => OVERTAKEN,
        }
    }
}

/// `session`'s device watches the screen that `req` names, as it asked in `turn`. Not found if
/// there is none in that call, or the device isn't in it.
pub(super) fn watch(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    req: WatchRequest,
) -> Result<(), AppError> {
    state.limit_change(user)?;
    let whose = (req.user_id, ShareSlot::of(req.second));
    Ok(state
        .hub
        .watch_share(user, session, req.channel_id, turn, whose, req.up_to)?)
}

/// `session`'s device shares the sound of a program in the call `req` names. Not found
/// without a seat there on this device; refused where `user` may not share, or not speak.
pub(super) async fn share_sound(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    req: OnlySoundRequest,
) -> Result<(), AppError> {
    let from = req.from.as_deref().map(ProgramName::parse).transpose();
    let from = from.map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit(RateLimitKind::Voice, user)?;
    // Moved since, it was meant for those in the call before.
    let channel = (state.hub)
        .voice_seat_here(user, session)
        .filter(|here| *here == req.channel_id)
        .ok_or(AppError::NotFound)?;
    let may = rights::seated(state, user, channel).await?;
    if !may.speak {
        return Err(rights::why_silent(state, user, channel).await);
    }
    if !may.share_screen {
        return Err(AppError::Forbidden);
    }
    let from = match from {
        Some(name) => allowed(&mut *state.pool.acquire().await?, user, channel, name).await?,
        None => None,
    };
    let now = OffsetDateTime::now_utc();
    // The seat may have moved or ended while the rights were looked up.
    let hub = &state.hub;
    Ok(hub.start_sound(user, session, channel, turn, from, now)?)
}

/// `session`'s device listens to the sound that `req` names. Not found if there is none in that
/// call, or the device isn't in it; forbidden with a block between the two.
pub(super) fn listen(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    req: ListenRequest,
) -> Result<(), AppError> {
    state.limit_change(user)?;
    Ok(state
        .hub
        .listen(user, session, req.channel_id, turn, req.user_id)?)
}

/// The sound that went on while the server restarted, as its app says: a name that isn't one
/// is left out, and it began no later than `now`.
pub(super) async fn went_on(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
    sound: OnlySoundGoingOn,
    now: OffsetDateTime,
) -> Result<OnlySound, AppError> {
    let name = sound.from.and_then(|name| ProgramName::parse(&name).ok());
    let from = match name {
        Some(name) => allowed(conn, user, channel, name).await?,
        None => None,
    };
    let since = sound.since.min(now);
    Ok(OnlySound { from, since })
}

/// `name`, unless the word filter there blocks it: everyone in the call reads it, and it's
/// whatever the sharer's app says. That's no reason to refuse the sound.
async fn allowed(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
    name: ProgramName,
) -> Result<Option<ProgramName>, AppError> {
    match word_filter::screen(conn, user, channel, &[name.as_str()], false).await {
        Ok(_) => Ok(Some(name)),
        Err(AppError::Filtered(_)) => Ok(None),
        Err(e) => Err(e),
    }
}
