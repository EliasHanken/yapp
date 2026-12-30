//! Calls in direct messages and groups (M2a slice 8, ADR-0013): whom starting a call
//! rings, how long it rings, declining, what blocks and lost access do to it, and the
//! record a call leaves in its conversation. A call is its conversation's voice room:
//! seats, passes and removal are voice's ([`crate::voice`]); who is in a call and whom
//! it rings live in the hub ([`crate::hub`]). Whether a one-to-one call may leave the
//! relay for a direct connection is [`crate::direct_calls`]'s to say.

use std::time::Duration;

use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, SessionId, UserId};
use yapp_protocol::gateway::{RingEnd, ServerFrame};
use yapp_protocol::http::{CallRecordDto, MessageDto, RateLimitKind, VoiceStateDto};

use crate::app::AppState;
use crate::blocks;
use crate::error::AppError;
use crate::hub::{Arrival, CallEnded, JoinRefused, RingRefused};
use crate::messaging::{MessageRow, select_messages};
use crate::voice;

/// How long a call rings before it gives up on whoever hasn't answered.
pub const RING_TIMEOUT: Duration = yapp_protocol::calls::RINGS_FOR;

/// How long someone isn't rung again by a call after a ring of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingRests {
    /// Nobody answered the first ring, the second in a row, or any after it: counted from
    /// when the ring ended. The first of these also once they were in the call and left.
    pub unanswered: [Duration; 3],
    /// They declined.
    pub declined: Duration,
}

impl Default for RingRests {
    fn default() -> Self {
        Self {
            unanswered: yapp_protocol::calls::REST_UNANSWERED,
            declined: yapp_protocol::calls::REST_DECLINED,
        }
    }
}

/// For tests: holds a join that would start or answer a call after its checks and
/// before the hub takes it, so a test can make something happen in between.
#[derive(Debug, Default)]
pub struct JoinPause {
    reached: tokio::sync::Notify,
    go: tokio::sync::Notify,
}

impl JoinPause {
    async fn hold(&self) {
        self.reached.notify_one();
        self.go.notified().await;
    }

    /// Wait until a join is held.
    pub async fn reached(&self) {
        self.reached.notified().await;
    }

    /// Let the held join go on.
    pub fn release(&self) {
        self.go.notify_one();
    }
}

/// Join the conversation `channel`'s call from `session`, starting it (and ringing the
/// others) if none is going on. The caller checked that `user` is in the conversation.
/// Nobody can call, or be in a call with, someone they share a one-to-one conversation
/// and a block with; starting calls is rate-limited, joining one isn't.
pub(crate) async fn join(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    arrival: Arrival,
) -> Result<Vec<VoiceStateDto>, AppError> {
    let mut conn = state.pool.acquire().await?;
    if blocks::blocks_direct(&mut conn, user, channel).await? {
        return Err(AppError::Forbidden);
    }
    let ring = ring_targets(&mut conn, user, channel).await?;
    drop(conn);
    if let Some(pause) = &state.config.call_join_pause {
        pause.hold().await;
    }
    // Asked under the hub's lock, only when this join really starts the call.
    let may_start =
        || count(state, user).map_err(|retry_after_s| JoinRefused::Limited { retry_after_s });
    let (states, rang) = state
        .hub
        .join_call(user, session, channel, arrival, &ring, may_start)
        .map_err(voice::refused)?;
    // A block may have landed since the checks above, with the blocking side's cleanup
    // ([`blocked`]) running before the hub had this join. Looking again closes that gap,
    // before anyone is rung: a ring from someone just blocked never sounds.
    if let Err(e) = recheck_blocks(state, user, channel, rang.map(|_| ring.as_slice())).await {
        state.hub.leave_voice_in(user, channel);
        return Err(e);
    }
    if let Some(id) = rang {
        state.hub.announce_rings(channel, id);
        give_up_later(state, channel, id);
    }
    Ok(states)
}

/// Count a call that `user` starts, or someone they ring again: when it was counted, or how
/// many seconds until they may.
fn count(state: &AppState, user: UserId) -> Result<std::time::Instant, u64> {
    (state.limit_at(RateLimitKind::Calls, user)).map_err(|e| match e {
        AppError::RateLimited { retry_after_s, .. } => retry_after_s,
        _ => 1,
    })
}

/// Ring `id` in `channel` stops by itself once it has rung long enough.
fn give_up_later(state: &AppState, channel: ChannelId, id: u64) {
    let (hub, shutdown) = (state.hub.clone(), state.shutdown.clone());
    let wait = state.config.ring_timeout;
    tokio::spawn(async move {
        tokio::select! {
            () = shutdown.cancelled() => {}
            () = tokio::time::sleep(wait) => hub.ring_timed_out(channel, id),
        }
    });
}

/// `by` rings `user` again in the call in `channel` that `by` is in (`calls.again.v1`): only
/// them, as the call's start did, on all their devices. Someone it may not ring isn't rung,
/// and `by` is answered, limited and told just as if they were; how long someone is left in
/// peace is the call's to say ([`RingRests`]).
pub async fn ring_again(
    state: &AppState,
    by: UserId,
    user: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    if !voice::can_read(state, by, channel).await? {
        return Err(AppError::NotFound);
    }
    state.limit_change(by)?;
    let mut conn = state.pool.acquire().await?;
    let may_ring = may_ring(&mut conn, by, user, channel).await?;
    let may_ring = may_ring.ok_or(AppError::NotFound)?;
    drop(conn);
    if let Some(pause) = &state.config.call_join_pause {
        pause.hold().await;
    }
    let counted = || match count(state, by) {
        Ok(_) => Ok(()),
        Err(retry_after_s) => Err(RingRefused::Limited { retry_after_s }),
    };
    let (ring, rests) = (state.config.ring_timeout, state.config.ring_rests);
    let rung = (state.hub).ring_again(by, user, channel, may_ring, ring, rests, counted);
    let limited = |retry_after_s, limit| AppError::RateLimited {
        retry_after_s,
        limit: Some(limit),
    };
    let id = match rung {
        Ok(Some(id)) => id,
        Ok(None) => return Ok(()),
        Err(RingRefused::NotInCall) => return Err(AppError::NotFound),
        Err(RingRefused::Resting { retry_after_s }) => {
            return Err(limited(retry_after_s, RateLimitKind::Rings));
        }
        Err(RingRefused::Limited { retry_after_s }) => {
            return Err(limited(retry_after_s, RateLimitKind::Calls));
        }
    };
    // As in [`join`]: a block that landed since, before the hub had this ring, is looked for
    // before it sounds. Failing closed: one we can't vouch for never does.
    let still = async {
        let mut conn = state.pool.acquire().await?;
        self::may_ring(&mut conn, by, user, channel).await
    };
    if !matches!(still.await, Ok(Some(true))) {
        state.hub.ring_timed_out(channel, id);
    }
    state.hub.announce_ring_again(by, user, channel, id, rests);
    give_up_later(state, channel, id);
    Ok(())
}

/// After `user` joined `channel`'s call: refused if a block now stands between them and
/// the other person of a one-to-one conversation; and if the join started the call,
/// those of `rang` with a block between them and `user` now stop being rung.
async fn recheck_blocks(
    state: &AppState,
    user: UserId,
    channel: ChannelId,
    rang: Option<&[UserId]>,
) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    if blocks::blocks_direct(&mut conn, user, channel).await? {
        return Err(AppError::Forbidden);
    }
    let Some(rang) = rang else { return Ok(()) };
    let still = ring_targets(&mut conn, user, channel).await?;
    for gone in rang.iter().filter(|u| !still.contains(u)) {
        state.hub.stop_ring(*gone, channel, RingEnd::Ended);
    }
    Ok(())
}

/// Whom `caller` starting a call in `channel` rings: the conversation's others, less those
/// they may not ring ([`others`]).
async fn ring_targets(
    db: &mut PgConnection,
    caller: UserId,
    channel: ChannelId,
) -> Result<Vec<UserId>, AppError> {
    let others = others(db, caller, channel).await?;
    let rung = others.into_iter().filter(|(_, may_ring)| *may_ring);
    Ok(rung.map(|(user, _)| user).collect())
}

/// Whether `caller` may ring `user` in `channel` ([`others`]). None if they aren't another
/// person of that conversation.
async fn may_ring(
    db: &mut PgConnection,
    caller: UserId,
    user: UserId,
    channel: ChannelId,
) -> Result<Option<bool>, AppError> {
    let others = others(db, caller, channel).await?;
    let found = others.into_iter().find(|(other, _)| *other == user);
    Ok(found.map(|(_, may_ring)| may_ring))
}

/// The other people of the conversation `channel`, and whether `caller` may ring each: not
/// with a block between the two, either way, nor when the conversation waits on them
/// (a message request: nothing of it reaches them until they accept).
async fn others(
    db: &mut PgConnection,
    caller: UserId,
    channel: ChannelId,
) -> Result<Vec<(UserId, bool)>, AppError> {
    let others: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT cm.user_id, cm.request IS NULL AND NOT EXISTS ( \
             SELECT 1 FROM user_blocks b WHERE \
             (b.blocker_id = $2 AND b.blocked_id = cm.user_id) \
             OR (b.blocker_id = cm.user_id AND b.blocked_id = $2)) \
         FROM channel_members cm \
         JOIN channels c ON c.id = cm.channel_id AND c.kind = 'direct' \
         WHERE cm.channel_id = $1 AND cm.user_id <> $2",
    )
    .bind(channel.as_uuid())
    .bind(caller.as_uuid())
    .fetch_all(db)
    .await?;
    let id = |(user, may_ring)| (UserId::from_uuid(user), may_ring);
    Ok(others.into_iter().map(id).collect())
}

/// Decline the call ringing `user` in `channel`: it stops ringing on all their devices,
/// and the people in the call are told who declined. Declining a call that doesn't ring
/// you changes nothing and tells nobody; a conversation you aren't in is not found.
pub async fn decline(state: &AppState, user: UserId, channel: ChannelId) -> Result<(), AppError> {
    if !voice::can_read(state, user, channel).await? {
        return Err(AppError::NotFound);
    }
    state.hub.decline_ring(user, channel);
    Ok(())
}

/// `blocker` blocked `blocked`: no call between them rings any more, and a call in
/// their one-to-one conversation ends.
pub async fn blocked(state: &AppState, blocker: UserId, blocked: UserId) -> Result<(), AppError> {
    for (rung, by) in [(blocked, blocker), (blocker, blocked)] {
        for ring in state.hub.rings_of(rung) {
            if ring.from == by {
                state.hub.stop_ring(rung, ring.channel_id, RingEnd::Ended);
            }
        }
    }
    let together = state.hub.voice_channel_of(blocked);
    let together = together.filter(|ch| state.hub.voice_channel_of(blocker) == Some(*ch));
    let ended = end_one_to_one(state, [blocked, blocker]).await;
    if ended.is_err()
        && let Some(channel) = together
    {
        // Failing closed: a call they share may be their one-to-one; it ends anyway.
        state.hub.leave_voice_in(blocked, channel);
        state.hub.leave_voice_in(blocker, channel);
    }
    ended
}

/// Take each of `people` out of a call in a one-to-one conversation with a block. Since
/// the block, any of theirs that [`blocks::blocks_direct`] names is the pair's.
async fn end_one_to_one(state: &AppState, people: [UserId; 2]) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    for person in people {
        if let Some(channel) = state.hub.voice_channel_of(person)
            && blocks::blocks_direct(&mut conn, person, channel).await?
        {
            state.hub.leave_voice_in(person, channel);
        }
    }
    Ok(())
}

/// What `users` can read changed: calls in conversations they can't read any more
/// stop ringing them.
pub(crate) async fn recheck_rings(state: &AppState, users: &[UserId]) {
    for user in users {
        for ring in state.hub.rings_of(*user) {
            let channel = ring.channel_id;
            let keep = match voice::can_read(state, *user, channel).await {
                Ok(readable) => readable,
                Err(e) => {
                    // Failing closed: a ring we can't vouch for stops.
                    tracing::warn!(error = %e, "ring access recheck failed");
                    false
                }
            };
            if !keep {
                state.hub.stop_ring(*user, channel, RingEnd::Ended);
            }
        }
    }
}

/// Write each call that ends into its conversation, as the caller's message carrying
/// the record, and send it to the conversation's people. When `stop` is cancelled (the
/// server is shutting down and has drained its requests, so none can start or answer a
/// call any more), every call still going is dealt with before the task finishes
/// ([`crate::app::RunningServer::shutdown`] waits for it, a while): one that was answered
/// is kept, for its people to go on with after the restart ([`take_up`]), and any other
/// ends then and is written. A crash still loses the calls going on, and their records.
pub fn spawn_recorder(
    state: AppState,
    stop: tokio_util::sync::CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let (tx, mut ended) = tokio::sync::mpsc::unbounded_channel();
    state.hub.on_call_end(tx);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                next = ended.recv() => match next {
                    Some(call) => write(&state, &call).await,
                    None => return,
                },
            }
        }
        while let Ok(call) = ended.try_recv() {
            write(&state, &call).await;
        }
        // Ended under the hub's lock, so each call is reported once: either it ended
        // before (and was written) or it ends now.
        state.hub.end_all_calls();
        while let Ok(call) = ended.try_recv() {
            // Without a media service nothing goes on without this server.
            if !call.answered || state.media.is_none() {
                write(&state, &call).await;
            } else if let Err(e) = keep(&state, &call).await {
                tracing::warn!(error = %e, channel = %call.channel, "keeping a call failed");
                write(&state, &call).await;
            }
        }
    })
}

/// Keep `call`, which goes on on the media server, for after the restart.
async fn keep(state: &AppState, call: &CallEnded) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO calls_kept (channel_id, caller_id, started_at, stopped_at) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (channel_id) DO UPDATE SET caller_id = EXCLUDED.caller_id, \
             started_at = EXCLUDED.started_at, stopped_at = EXCLUDED.stopped_at",
    )
    .bind(call.channel.as_uuid())
    .bind(call.caller.as_uuid())
    .bind(call.started_at)
    .bind(call.ended_at)
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// How old a kept call may be to be waited for: an older one comes from a restored backup, or
/// from a server that was away so long that nobody is in it.
const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// Take up the calls kept when the server stopped: their people may take their seats back
/// for a moment ([`voice::restart`]), and one nobody comes back to is recorded as ending
/// when the server stopped. They're forgotten once recorded, or once they go on past that moment
/// ([`forget_kept`]), so a crash meanwhile only has them taken up again. One kept longer than
/// [`KEPT_FOR`] ago is recorded at once.
pub(crate) async fn take_up(state: &AppState) -> Result<(), AppError> {
    let kept: Vec<(Uuid, Uuid, OffsetDateTime, OffsetDateTime)> =
        sqlx::query_as("SELECT channel_id, caller_id, started_at, stopped_at FROM calls_kept")
            .fetch_all(&state.pool)
            .await?;
    for (channel, caller, started_at, stopped_at) in kept {
        let (channel, caller) = (ChannelId::from_uuid(channel), UserId::from_uuid(caller));
        if OffsetDateTime::now_utc() - stopped_at > KEPT_FOR {
            let over = CallEnded {
                channel,
                caller,
                started_at,
                ended_at: stopped_at,
                answered: true,
                picked_up: false,
                counted_at: None,
            };
            write(state, &over).await;
            continue;
        }
        (state.hub).hold_call(channel, caller, started_at, stopped_at);
    }
    if state.media.is_none() {
        state.hub.end_unclaimed_calls();
    }
    Ok(())
}

/// The calls in `going_on` go on past the moment for coming back: they end when they end,
/// and no longer when the server stopped, should it crash later.
pub(crate) async fn forget_kept(state: &AppState, going_on: &[ChannelId]) -> Result<(), AppError> {
    let going_on: Vec<Uuid> = going_on.iter().map(|c| c.as_uuid()).collect();
    sqlx::query("DELETE FROM calls_kept WHERE channel_id = ANY($1)")
        .bind(going_on)
        .execute(&state.pool)
        .await?;
    Ok(())
}

/// Record `call` and announce the record; a failure is logged. A call someone it rang
/// picked up was wanted, so its start no longer counts toward the caller's limit: the
/// limit is there to stop ringing people over and over who don't pick up.
async fn write(state: &AppState, call: &CallEnded) {
    if call.picked_up
        && let Some(at) = call.counted_at
    {
        state.forgive(RateLimitKind::Calls, call.caller, at);
    }
    match record(state, call).await {
        Ok(None) => {}
        Ok(Some(message)) => {
            state
                .hub
                .publish(call.channel, &ServerFrame::MessageCreated { message });
        }
        Err(e) => tracing::warn!(error = %e, channel = %call.channel, "recording a call failed"),
    }
}

/// Append `call`'s record to its conversation, authored by whoever started it.
async fn record(state: &AppState, call: &CallEnded) -> Result<Option<MessageDto>, AppError> {
    let record = CallRecordDto {
        started_at: call.started_at,
        ended_at: call.ended_at.max(call.started_at),
        missed: !call.answered,
    };
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM calls_kept WHERE channel_id = $1")
        .bind(call.channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    // A one-to-one conversation with a block takes no new messages, records included
    // (its call ended because of the block, or raced it).
    if blocks::blocks_direct(&mut tx, call.caller, call.channel).await? {
        tx.commit().await?;
        return Ok(None);
    }
    // Serializes with posts, as they do among themselves: seq order is commit order.
    let last_seq: i64 = sqlx::query_scalar(
        "SELECT last_seq FROM channels WHERE id = $1 AND kind = 'direct' FOR UPDATE",
    )
    .bind(call.channel.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let (id, seq) = (MessageId::new(), last_seq + 1);
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body, call) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id.as_uuid())
    .bind(call.channel.as_uuid())
    .bind(seq)
    .bind(call.caller.as_uuid())
    .bind(ClientMessageId::new().as_uuid())
    .bind(summary(&record))
    .bind(sqlx::types::Json(record))
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE channels SET last_seq = $1 WHERE id = $2")
        .bind(seq)
        .bind(call.channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    let row: MessageRow = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = $1"))
        .bind(id.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    row.into_dto().map(Some)
}

/// The record in plain words, for apps that don't know call records: "Missed call",
/// "Call, 45 s", "Call, 12 min", "Call, 1 h 5 min". Never mentions anyone.
fn summary(record: &CallRecordDto) -> String {
    if record.missed {
        return "Missed call".to_owned();
    }
    let secs = record.duration().whole_seconds().max(0);
    match (secs / 3600, (secs % 3600) / 60) {
        (0, 0) => format!("Call, {secs} s"),
        (0, min) => format!("Call, {min} min"),
        (h, 0) => format!("Call, {h} h"),
        (h, min) => format!("Call, {h} h {min} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answered call that lasted `secs`.
    fn answered(secs: i64, now: OffsetDateTime) -> CallRecordDto {
        CallRecordDto {
            started_at: now - time::Duration::seconds(secs),
            ended_at: now,
            missed: false,
        }
    }

    #[test]
    fn a_record_reads_plainly() {
        let now = OffsetDateTime::UNIX_EPOCH;
        assert_eq!(summary(&answered(45, now)), "Call, 45 s");
        assert_eq!(summary(&answered(12 * 60 + 30, now)), "Call, 12 min");
        assert_eq!(summary(&answered(3600, now)), "Call, 1 h");
        assert_eq!(summary(&answered(3900, now)), "Call, 1 h 5 min");
        let missed = CallRecordDto {
            missed: true,
            ..answered(10, now)
        };
        assert_eq!(summary(&missed), "Missed call");
    }
}
