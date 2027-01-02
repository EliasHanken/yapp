//! Calls outlive a restart of this server (`voice.reclaim.v1`, ADR-0013). The media server
//! lets them go on meanwhile, but the seats were here, in memory. So for a moment after
//! the start, nobody still in a room is taken out for having no seat: their app asks for
//! it back ([`reclaim`]).
//!
//! Everything about who may be there is checked afresh. The media server says who was in
//! the room; the database whether they may still be, and what they may send: time-outs,
//! mutes for everyone, bans and access live there, so they outlive a restart. Whoever was
//! disconnected or moved away before it was taken out of the room, so there's nothing for
//! them to take back. Until someone has, they're held to the same rights ([`hold`]).

use std::collections::HashSet;
use std::time::Duration;

use sqlx::PgConnection;
use time::OffsetDateTime;
use tokio::sync::{RwLock, RwLockReadGuard};
use tokio::time::Instant;
use uuid::Uuid;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::http::{JoinVoiceResponse, ReclaimVoiceRequest};
use yapp_protocol::share::{MediaSource, ShareDto, ShareSlot};

use super::{Room, company, refused, rights, room_if_readable};
use crate::app::AppState;
use crate::auth::LoginLimiter;
use crate::authz;
use crate::calls;
use crate::direct_calls;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::hub::Arrival;
use crate::media::{
    MaySend, MediaBackend, Occupant, Present, hold_speaker, sources, take_out, tell, within,
};

/// How long people have. An app in a call tries again at least every 3 s; one attempt may
/// hang for 10 s on a server that went away; what's left is for signing in and asking.
/// Past it, someone whose app is gone, or older, would sit in the room unseen.
pub const MOMENT: Duration = Duration::from_secs(20);
/// How often, in that moment, those still without a seat are held to what they may do.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// This run of the server, and whether seats from before it may still be taken back.
#[derive(Debug)]
pub struct Restart {
    /// Names this run ([`yapp_protocol::gateway::Ready::run`]).
    run: String,
    since: Instant,
    /// Held to read while a seat is being taken back, so the moment ends before or after
    /// that, never in the middle.
    open: RwLock<bool>,
    /// How often each person asks: every time, the media server is asked too.
    asks: LoginLimiter,
}

/// How often someone may ask for their seat in a minute: several times what an app does
/// whose connection comes and goes. One refused asks again a moment later.
const ASKS: usize = 60;

impl Default for Restart {
    fn default() -> Self {
        Restart {
            run: name(),
            since: Instant::now(),
            open: RwLock::new(true),
            asks: LoginLimiter::new(ASKS, Duration::from_secs(60)),
        }
    }
}

/// A name no other run has. Random, so it doesn't say since when the server is up.
fn name() -> String {
    let mut bytes = [0; 16];
    match getrandom::fill(&mut bytes) {
        Ok(()) => Uuid::from_bytes(bytes),
        Err(_) => Uuid::now_v7(),
    }
    .to_string()
}

impl Restart {
    pub fn run(&self) -> &str {
        &self.run
    }

    /// The moment isn't over, and won't be while this is held.
    async fn open(&self) -> Option<RwLockReadGuard<'_, bool>> {
        let open = self.open.read().await;
        open.then_some(open)
    }

    /// Whether people may still be on their way back to where they sat.
    pub(crate) async fn is_open(&self) -> bool {
        *self.open.read().await
    }

    async fn close(&self) {
        *self.open.write().await = false;
    }
}

/// Someone who may be in the room, but isn't in it on the media server: it restarted too
/// and their app isn't back there yet, or their call is over. Which it is their app
/// knows; it asks again for as long as its call goes on and the moment lasts.
const NOT_THERE_YET: AppError = AppError::Unavailable("you aren't in that call's room yet");

/// Give `user` back the seat in `channel` that `session` held when the server stopped, as
/// muted and deafened as their app says, and sharing what it still shares. `NotFound` for
/// good: the moment is over, they sit elsewhere now, the call is over, they left or asked
/// again since, or they may not be there any more. While the media server doesn't have them
/// in that room, [`NOT_THERE_YET`].
///
/// Two who heard each other directly go on so while this server is away, and it has offered
/// them nothing yet: back in a conversation's call they're told so, as when joining, and
/// once both are, the rule is asked anew ([`direct_calls::offer`]).
pub async fn reclaim(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    req: ReclaimVoiceRequest,
    features: ClientFeatures,
) -> Result<JoinVoiceResponse, AppError> {
    let asked = state.hub.seat_turn();
    let _moment = (state.voice_restart.open().await).ok_or(AppError::NotFound)?;
    (state.voice_restart.asks)
        .check(&user.to_string())
        .map_err(|refused| AppError::RateLimited {
            retry_after_s: refused.0,
            limit: None,
        })?;
    let media = state.media.as_ref().ok_or(AppError::NotFound)?;
    let call = match room_if_readable(state, user, channel).await? {
        Some(Room::Voice) => false,
        Some(Room::Conversation) => true,
        Some(Room::None) | None => return Err(AppError::NotFound),
    };
    let _seat = call.then(|| direct_calls::NewSeat::taking(state, user, channel));
    let turn = state.hub.rights_turn();
    let mut conn = state.pool.acquire().await?;
    let may = authz::media_rights(&mut conn, user, channel).await?;
    drop(conn);
    if !may.join || !state.hub.may_reclaim(user, session, channel, asked, call) {
        return Err(AppError::NotFound);
    }
    let who = Occupant::of(user, channel);
    let there = media.in_room(&who.room).await.map_err(AppError::Internal)?;
    if !there.iter().any(|p| p.who == who) {
        return Err(NOT_THERE_YET);
    }
    // Others never see them unmuted, not even until they're held to their rights below.
    // Nor without their shares: they're the same as before, so with the time each began, as
    // far as they may share.
    let now = OffsetDateTime::now_utc();
    // An app that doesn't know such a sound could neither show nor stop it.
    let keeps = features.listening && may.keeps_only_sound();
    let only_sound = match req.only_sound.filter(|_| keeps) {
        Some(sound) => {
            let mut conn = state.pool.acquire().await?;
            Some(company::went_on(&mut conn, user, channel, sound, now).await?)
        }
        None => None,
    };
    let arrival = Arrival {
        turn: asked,
        self_mute: req.self_mute || !may.speak,
        self_deaf: req.self_deaf,
        sharing: ShareSlot::BOTH.map(|slot| {
            let share = match slot {
                ShareSlot::First => req.sharing,
                ShareSlot::Second => req.second_share,
            };
            let share = share.filter(|_| may.share_screen)?.in_slot(slot);
            let since = share.since.min(now);
            Some(ShareDto { since, ..share })
        }),
        only_sound,
    };
    (state.hub)
        .reclaim_seat(user, session, channel, arrival, call)
        .map_err(refused)?;
    state.hub.hold_to(user, channel, turn, may);
    // As when joining: something may have changed since, before there was a seat to hold
    // to it. If that can't be read just now, they're held to what was, and read again soon
    // like everyone in a call: ending the seat would end a call that goes on.
    match rights::refresh(state, user, channel).await {
        Err(AppError::NotFound) => {
            state.hub.leave_voice_in(user, channel);
            return Err(AppError::NotFound);
        }
        Err(e) => {
            tracing::warn!(error = %e, %user, %channel, "reading again what someone back in a call may do failed");
        }
        Ok(_) => {}
    }
    let states = state.hub.voice_states(&[channel]);
    // Last, as when joining.
    let direct = match call && features.direct_calls {
        true => direct_calls::offer(state, user, session, channel, false).await,
        false => None,
    };
    Ok(JoinVoiceResponse {
        states,
        // They're in the room already.
        media: None,
        direct,
    })
}

/// The moment after the start, until it's over: from then on no seat is taken back, and
/// the calls nobody came back to have ended.
pub(crate) async fn moment(state: &AppState, media: &dyn MediaBackend) {
    let over = Instant::now() + state.config.voice_reclaim;
    let mut look = tokio::time::interval(LOOK_EVERY);
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = state.shutdown.cancelled() => return,
            () = tokio::time::sleep_until(over) => break,
            _ = look.tick() => {}
        }
        if let Ok(Err(e)) = tokio::time::timeout_at(over, hold(state, media)).await {
            tracing::warn!(error = %e, "looking at who is still in a call failed");
        }
    }
    state.voice_restart.close().await;
    let going_on = state.hub.end_unclaimed_calls();
    if let Err(e) = calls::forget_kept(state, &going_on).await {
        tracing::warn!(error = %e, "forgetting the calls kept through the restart failed");
    }
}

/// Hold those in a room without a seat there to what the database says they may do now:
/// out if they may not be there, sit elsewhere or may have been signed out ([`signed_out`]),
/// and sending no more than they may. No data either: that's for a terminal shared from a
/// seat, and none is shared across a restart. A second microphone stays: they may have been
/// talking aside (`voice.aside.v1`) when the server stopped, and it isn't known to whom. No
/// app plays it before it's said anew, and once they have their seat it's for the checks of
/// the rooms ([`crate::media::reconcile`]).
async fn hold(state: &AppState, media: &dyn MediaBackend) -> Result<(), AppError> {
    let present = media.occupants().await.map_err(AppError::Internal)?;
    let mut unseated: Vec<(Present, (UserId, ChannelId))> = Vec::new();
    for person in present {
        // A bot isn't waited for, it comes in anew. What holds people to less, below, would let
        // it hear.
        if hold_speaker(media, &state.hub, &person).await.is_break() {
            continue;
        }
        let Some((user, channel)) = person.who.seat() else {
            // No room of ours.
            take_out(media, &person.who).await;
            continue;
        };
        match state.hub.voice_channel_of(user) {
            Some(at) if at == channel => {}
            // They've sat down elsewhere since: this one isn't given back any more.
            Some(_) => take_out(media, &person.who).await,
            None => unseated.push((person, (user, channel))),
        }
    }
    if unseated.is_empty() {
        return Ok(());
    }
    let seats: Vec<_> = unseated.iter().map(|(_, seat)| *seat).collect();
    let mut conn = state.pool.acquire().await?;
    let rights = authz::media_rights_of_each(&mut conn, &seats).await?;
    let signed_out = signed_out(&mut conn, &seats, state.voice_restart.since.elapsed()).await?;
    drop(conn);
    for ((person, (user, channel)), rights) in unseated.into_iter().zip(rights) {
        // In a seat meanwhile: that is followed now, and the next look sees to any other room.
        if state.hub.voice_channel_of(user).is_some() {
            continue;
        }
        // A track that isn't what it says nobody may send, and holding them to their
        // rights wouldn't take it down.
        if !rights.join
            || signed_out.contains(&user)
            || person.sends.contains(&MediaSource::Unknown)
        {
            take_out(media, &person.who).await;
            continue;
        }
        let may = sources(rights);
        let mut left = person.may_send.unwrap_or_else(MaySend::anything);
        if left.data || !within(&left.sources, &may) || !within(&person.sends, &may) {
            // Only ever less than they could.
            left.sources.retain(|source| may.contains(source));
            left.data = false;
            if let Err(e) = media.restrict(&person.who, &left).await {
                tracing::warn!(error = %e, room = %person.who.room, identity = %person.who.identity, "holding someone still in a call to their rights failed");
            }
            // They may have sat down meanwhile, and been held to less since: that stands.
            if let Err(e) = tell(media, &state.hub, user, channel).await {
                tracing::warn!(error = %e, %user, %channel, "telling again what someone back in a call may send failed");
            }
        }
    }
    Ok(())
}

/// Which of those in `seats` have no device signed in any more, or signed one out in the
/// last `within`. The media server knows the person and not the device, so that may be the
/// one in the room: with another of theirs, their call ends too.
async fn signed_out(
    conn: &mut PgConnection,
    seats: &[(UserId, ChannelId)],
    within: Duration,
) -> Result<HashSet<UserId>, AppError> {
    let users: Vec<Uuid> = seats.iter().map(|(user, _)| user.as_uuid()).collect();
    let out: Vec<Uuid> = sqlx::query_scalar(
        "SELECT u.id FROM unnest($1::uuid[]) AS u (id) \
         WHERE NOT EXISTS (SELECT 1 FROM sessions s WHERE s.user_id = u.id \
                             AND s.revoked_at IS NULL AND s.expires_at > now()) \
            OR EXISTS (SELECT 1 FROM sessions s WHERE s.user_id = u.id \
                         AND s.revoked_at > now() - make_interval(secs => $2))",
    )
    .bind(users)
    .bind(within.as_secs_f64())
    .fetch_all(conn)
    .await?;
    Ok(out.into_iter().map(UserId::from_uuid).collect())
}
