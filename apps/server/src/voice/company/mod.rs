//! Who watches a shared screen in a call (`voice.company.v1`), and sharing only sound and
//! listening to it (`voice.listen.v1`, T136). Who is with whom is the hub's
//! ([`crate::hub`]), in memory only. What is shared never comes here, and neither does the
//! name of a program end up in a log or the database.

pub mod http;

use time::OffsetDateTime;
use yapp_domain::{ProgramName, SessionId, UserId};
use yapp_protocol::company::{OnlySoundGoingOn, OnlySoundRequest};
use yapp_protocol::http::RateLimitKind;

use super::rights;
use crate::app::AppState;
use crate::error::AppError;
use crate::hub::{CompanyRefused, OnlySound};

impl From<CompanyRefused> for AppError {
    fn from(refused: CompanyRefused) -> Self {
        match refused {
            CompanyRefused::NotThere => AppError::NotFound,
            CompanyRefused::Blocked => AppError::Forbidden,
        }
    }
}

/// `session`'s device watches the screen `sharer` shares in the call they're both in. Not
/// found if there is none.
pub(super) fn watch(
    state: &AppState,
    user: UserId,
    session: SessionId,
    sharer: UserId,
) -> Result<(), AppError> {
    state.limit_change(user)?;
    Ok(state.hub.watch_share(user, session, sharer)?)
}

/// `session`'s device shares the sound of a program in the call it's in. Not found without a
/// seat on this device; refused where `user` may not share, or not speak.
pub(super) async fn share_sound(
    state: &AppState,
    user: UserId,
    session: SessionId,
    req: OnlySoundRequest,
) -> Result<(), AppError> {
    let from = req.from.as_deref().map(ProgramName::parse).transpose();
    let from = from.map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit(RateLimitKind::Voice, user)?;
    let channel = (state.hub)
        .voice_seat_here(user, session)
        .ok_or(AppError::NotFound)?;
    let may = rights::seated(state, user, channel).await?;
    if !may.speak {
        return Err(rights::why_silent(state, user, channel).await);
    }
    if !may.share_screen {
        return Err(AppError::Forbidden);
    }
    let now = OffsetDateTime::now_utc();
    // The seat may have moved or ended while the rights were looked up.
    match state.hub.start_sound(user, session, channel, from, now) {
        true => Ok(()),
        false => Err(AppError::NotFound),
    }
}

/// `session`'s device listens to the sound `sharer` shares in the call they're both in. Not
/// found if there is none; forbidden with a block between them.
pub(super) fn listen(
    state: &AppState,
    user: UserId,
    session: SessionId,
    sharer: UserId,
) -> Result<(), AppError> {
    state.limit_change(user)?;
    Ok(state.hub.listen(user, session, sharer)?)
}

/// The sound that went on while the server restarted, as its app says: a name that isn't one
/// is left out, and it began no later than `now`.
pub(super) fn went_on(sound: OnlySoundGoingOn, now: OffsetDateTime) -> OnlySound {
    OnlySound {
        from: sound.from.and_then(|name| ProgramName::parse(&name).ok()),
        since: sound.since.min(now),
    }
}
