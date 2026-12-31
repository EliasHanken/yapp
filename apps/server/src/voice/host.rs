//! Hosting voice (`voice.host.v1`, T84): moving people between a workspace's voice
//! rooms, disconnecting them, and who may. Muting them for everyone is
//! [`super::mutes`]. The seats change in the hub ([`Hub::move_seat`]); each act is in
//! the audit log, for those who can read every room it touched.
//!
//! [`Hub::move_seat`]: crate::hub::Hub::move_seat

use std::collections::HashSet;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, UserId, WorkspaceId};
use yapp_protocol::bot_voice::PlaceEnded;
use yapp_protocol::http::{AuditAction, RateLimitKind};
use yapp_protocol::voice_host::{MAX_MOVED_AT_ONCE, MoveOutcome, MovePeopleRequest, MovedDto};

use crate::app::AppState;
use crate::authz;
use crate::error::AppError;
use crate::hub::{MoveRefused, SENT_OUT_FOR, SeatMove};
use crate::moderation::{record_in_channel, record_move};
use crate::standing::{self, Standing};

/// Someone moving people from one room to another, both of which they may join.
struct Mover {
    me: UserId,
    who: yapp_domain::Standing,
    workspace: WorkspaceId,
    from: Room,
    to: Room,
}

/// A workspace's voice room.
struct Room {
    id: ChannelId,
    workspace: WorkspaceId,
    name: String,
}

impl Room {
    /// The voice room `id`, which `me` can see and may join now: `NotFound` if they
    /// can't, as for a room that doesn't exist.
    async fn open_to(conn: &mut PgConnection, me: UserId, id: ChannelId) -> Result<Room, AppError> {
        match authz::media_rights(&mut *conn, me, id).await?.join {
            true => Room::seen_by(conn, me, id).await,
            false => Err(AppError::NotFound),
        }
    }

    /// The voice room `id`, which `me` can see now, whether or not they may join it.
    async fn seen_by(conn: &mut PgConnection, me: UserId, id: ChannelId) -> Result<Room, AppError> {
        if !authz::can_read(&mut *conn, me, id).await? {
            return Err(AppError::NotFound);
        }
        let room: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT workspace_id, name FROM channels \
             WHERE id = $1 AND medium = 'voice' AND workspace_id IS NOT NULL",
        )
        .bind(id.as_uuid())
        .fetch_optional(conn)
        .await?;
        let (workspace, name) =
            room.ok_or_else(|| AppError::InvalidRequest("that channel has no voice room".into()))?;
        Ok(Room {
            id,
            workspace: WorkspaceId::from_uuid(workspace),
            name,
        })
    }
}

/// Move the people `req` names, in `from` now, to another room of its workspace, as
/// `me`: what became of each, in the order asked.
pub(super) async fn move_people(
    state: &AppState,
    me: UserId,
    from: ChannelId,
    req: MovePeopleRequest,
) -> Result<Vec<MovedDto>, AppError> {
    if !(1..=MAX_MOVED_AT_ONCE).contains(&req.user_ids.len()) {
        return Err(AppError::InvalidRequest(format!(
            "move 1 to {MAX_MOVED_AT_ONCE} people at once"
        )));
    }
    if from == req.to {
        return Err(AppError::InvalidRequest("that's the same room".into()));
    }
    let mover = Mover::of(state, me, from, req.to).await?;
    state.limit(RateLimitKind::VoiceHost, me)?;
    let mut named = HashSet::new();
    let mut people = Vec::new();
    for user_id in req.user_ids {
        if named.insert(user_id) {
            let outcome = mover.move_one(state, user_id).await?;
            people.push(MovedDto { user_id, outcome });
        }
    }
    Ok(people)
}

impl Mover {
    async fn of(
        state: &AppState,
        me: UserId,
        from: ChannelId,
        to: ChannelId,
    ) -> Result<Mover, AppError> {
        let mut conn = state.pool.acquire().await?;
        let from = Room::open_to(&mut conn, me, from).await?;
        let to = Room::open_to(&mut conn, me, to).await?;
        if from.workspace != to.workspace {
            return Err(AppError::InvalidRequest(
                "both rooms must be in one workspace".into(),
            ));
        }
        let standing = Standing::of(&mut conn, me, from.workspace).await?;
        standing.may(Power::MovePeople)?;
        Ok(Mover {
            me,
            who: *standing.who(),
            workspace: from.workspace,
            from,
            to,
        })
    }

    /// Move `user`, if they are in `from` now, may join `to` and aren't above the mover.
    async fn move_one(&self, state: &AppState, user: UserId) -> Result<MoveOutcome, AppError> {
        // The same answer for someone in another room, in a call in a conversation, in
        // no call, or nobody at all.
        if state.hub.voice_channel_of(user) != Some(self.from.id) {
            return Ok(MoveOutcome::NotThere);
        }
        let by = (user != self.me).then_some(self.me);
        let mut tx = state.pool.begin().await?;
        let level = standing::level_of(&mut tx, user, self.workspace).await?;
        if by.is_some() && !self.who.level().reaches_in_voice(level) {
            return Ok(MoveOutcome::AboveYou);
        }
        let turn = state.hub.rights_turn();
        let rights = authz::media_rights(&mut tx, user, self.to.id).await?;
        if !rights.join {
            return Ok(MoveOutcome::CannotJoin);
        }
        // By members, where everyone may: hosts aren't held by it, nor use it up, and
        // moving yourself is a join.
        let key = format!("voice_moved:{user}");
        let counted = match by.filter(|_| self.who.may_as_anyone(Power::MovePeople)) {
            Some(_) => match state.voice_moved_limiter.check_at(&key) {
                Ok(at) => Some(at),
                Err(_) => return Ok(MoveOutcome::TooOften),
            },
            None => None,
        };
        // Written first and kept only if they move: no move goes unrecorded because the
        // database couldn't write it.
        if by.is_some() {
            self.record(&mut tx, user).await?;
        }
        let moved = state.hub.move_seat(SeatMove {
            user,
            from: self.from.id,
            to: self.to.id,
            by,
            turn,
            rights,
        });
        if let Err(refused) = moved {
            if let Some(at) = counted {
                state.voice_moved_limiter.forgive(&key, at);
            }
            return Ok(match refused {
                MoveRefused::NotThere => MoveOutcome::NotThere,
                MoveRefused::Reconnecting => MoveOutcome::Reconnecting,
                MoveRefused::AppTooOld => MoveOutcome::AppTooOld,
                MoveRefused::Full => MoveOutcome::RoomFull,
            });
        }
        let kept = tx.commit().await;
        // They may have lost the room, or been timed out, since their rights were read;
        // the recheck after that looked at the room they were still in.
        super::recheck(state, &[user]).await;
        kept?;
        Ok(MoveOutcome::Moved)
    }

    /// The move of `user`, for those who can read both rooms.
    async fn record(&self, tx: &mut PgConnection, user: UserId) -> Result<(), AppError> {
        let (from, to) = (&self.from, &self.to);
        let detail = format!("from {} to {}", from.name, to.name);
        record_move(tx, self.workspace, self.me, user, &detail, (from.id, to.id)).await
    }
}

/// End `user`'s seat in the voice room `room`, as `me`, who needn't be let into its calls to
/// keep order there. They may come back. A bot that plays there, or just did, stays out for a
/// while.
pub(super) async fn disconnect(
    state: &AppState,
    me: UserId,
    room: ChannelId,
    user: UserId,
) -> Result<(), AppError> {
    if user == me {
        return Err(AppError::InvalidRequest("leave the call instead".into()));
    }
    let mut tx = state.pool.begin().await?;
    let room = Room::seen_by(&mut tx, me, room).await?;
    let standing = Standing::of(&mut tx, me, room.workspace).await?;
    standing.may(Power::DisconnectFromVoice)?;
    state.limit(RateLimitKind::VoiceHost, me)?;
    let plays = state.hub.played_lately(user, room.id);
    if !plays && state.hub.voice_channel_of(user) != Some(room.id) {
        return Err(AppError::NotFound);
    }
    let level = standing::level_of(&mut tx, user, room.workspace).await?;
    standing.may_on(Power::DisconnectFromVoice, level)?;
    record_in_channel(
        &mut tx,
        room.workspace,
        me,
        AuditAction::VoiceDisconnected,
        Some(user),
        &room.name,
        room.id,
    )
    .await?;
    let out = match plays {
        true => (state.hub).send_out(user, room.id, PlaceEnded::SentOut, SENT_OUT_FOR),
        false => state.hub.disconnect(user, room.id, me),
    };
    if !out {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    Ok(())
}
