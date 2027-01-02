//! Direct one-to-one calls (fast voice slice 6, `calls.direct.v1`,
//! docs/plans/2026-12-20-fast-voice.md "Direct 1:1 calls"): who may take a call off the
//! relay, and the signals the two devices send each other to do it.
//!
//! A direct connection shows each side the other's network addresses (public, local,
//! VPN). So everyone chooses who may connect to them that way ([`DirectConnections`]),
//! and one rule decides for every call ([`eligible`]). The server offers a direct call
//! only once both people hold a seat in it ([`offer`]): ringing someone reveals nothing.
//! It then carries the two devices' signals to each other and to nothing else
//! ([`signal`]), reading the rule again each time, so a block, a changed setting or an
//! ended friendship stops them at once. Offers and signals count against one limit per
//! person, so neither rejoining nor signalling can flood the other device. A signal is
//! opaque here: never parsed, stored or logged.
//!
//! An offer stands until one of the two seats goes or the rule stops holding. A change
//! that may end the rule looks again ([`recheck`]): someone's choice, or a friendship that
//! ended. If it did, both seats are told (`withdrawn`) and close their connection. A seat
//! taken again without a new offer ends the one before for the other seat too
//! ([`NewSeat`]), and a device that connects again is told how its offer stands
//! ([`Hub::tell_direct_again`]). A block needs none of that: it ends the call.
//!
//! A refusal is the same `404` whatever the reason, so it never tells one person about
//! the other's blocks, settings or friends.

pub mod http;

use std::sync::Arc;

use sqlx::{PgConnection, PgPool};
use yapp_domain::{ChannelId, DirectConnections, Known, SessionId, UserId};
use yapp_protocol::direct_calls::{CallSignalRequest, DirectOffer, MAX_SIGNAL_BYTES};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Hub;

/// Who `user`'s calls may connect to directly.
pub async fn connections(pool: &PgPool, user: UserId) -> Result<DirectConnections, AppError> {
    let choice: Option<String> =
        sqlx::query_scalar("SELECT direct_connections FROM users WHERE id = $1")
            .bind(user.as_uuid())
            .fetch_one(pool)
            .await?;
    stored(choice.as_deref())
}

/// `user` chooses who their calls may connect to directly. A call going on that may not
/// be direct any more stops being; one that may be now is offered it at the next join, or as
/// a device in it connects again.
pub async fn set_connections(
    state: &AppState,
    user: UserId,
    choice: DirectConnections,
) -> Result<(), AppError> {
    if !choice.is_known() {
        return Err(AppError::InvalidRequest(
            "that choice isn't one this server knows".into(),
        ));
    }
    let pool = state.pool.clone();
    changing(state, user, async move {
        sqlx::query("UPDATE users SET direct_connections = $2 WHERE id = $1")
            .bind(user.as_uuid())
            .bind(choice.as_str())
            .execute(&pool)
            .await?;
        Ok(())
    })
    .await
}

/// Make a `change` to what the rule reads about `user`, then look at their call again
/// ([`recheck`]). Once begun both are done, even if whoever asked hangs up in between.
pub(crate) async fn changing(
    state: &AppState,
    user: UserId,
    change: impl Future<Output = Result<(), AppError>> + Send + 'static,
) -> Result<(), AppError> {
    let state = state.clone();
    let both = tokio::spawn(async move {
        change.await?;
        recheck(&state, user).await;
        Ok(())
    });
    both.await.map_err(|e| AppError::Internal(e.into()))?
}

/// Held while `user` takes a seat in `channel`'s call. However that ends, a request given
/// up midway included, whoever had a direct connection with the seat before hears that it's
/// over, unless a new one was offered.
pub(crate) struct NewSeat {
    hub: Arc<Hub>,
    user: UserId,
    channel: ChannelId,
}

impl NewSeat {
    pub(crate) fn taking(state: &AppState, user: UserId, channel: ChannelId) -> NewSeat {
        NewSeat {
            hub: state.hub.clone(),
            user,
            channel,
        }
    }
}

impl Drop for NewSeat {
    fn drop(&mut self) {
        self.hub.settle_direct(self.user, self.channel);
    }
}

/// Something the rule reads about `user` changed: if they're in a call that was offered a
/// direct connection and may not have one now, both sides are told.
///
/// A call that was offered none hears nothing: that would tell the other person that
/// something changed. One that can't be checked is withdrawn, failing closed.
pub(crate) async fn recheck(state: &AppState, user: UserId) {
    let Some((channel, other)) = state.hub.offered_direct(user) else {
        return;
    };
    match may_connect(state, channel, user, other).await {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "checking whether a call may stay direct failed"),
    }
    state.hub.withdraw_direct(user, channel, other);
}

/// A stored choice, or what counts without one; a CHECK keeps out anything else.
fn stored(choice: Option<&str>) -> Result<DirectConnections, AppError> {
    let Some(choice) = choice else {
        return Ok(DirectConnections::DEFAULT);
    };
    DirectConnections::parse(choice).ok_or_else(|| {
        AppError::Internal(anyhow::anyhow!(
            "unknown direct_connections stored: {choice}"
        ))
    })
}

/// What the rule reads about two people and a conversation.
#[derive(Debug, Clone, Copy)]
struct Facts {
    /// The conversation has exactly these two in it, neither waiting on it as a
    /// message request (pending or ignored).
    one_to_one: bool,
    /// A block stands between them, either way.
    blocked: bool,
    friends: bool,
    /// Each of them has a message of their own standing in the conversation.
    both_wrote: bool,
    /// What each chose.
    choices: [DirectConnections; 2],
}

impl Facts {
    /// The rule (the plan's "Who may go direct"): a one-to-one conversation with both
    /// in it and no request, no block, neither on "never", and they are friends or,
    /// unless one of them connects to friends only, they already talk.
    fn allow(&self) -> bool {
        use DirectConnections::{Friends, Never, Talk, Unknown};
        if !self.one_to_one || self.blocked {
            return false;
        }
        match self.choices {
            // `Unknown` is never stored; reading it as never is the careful reading.
            [Never | Unknown, _] | [_, Never | Unknown] => false,
            [Talk, Talk] => self.friends || self.both_wrote,
            [Friends, _] | [_, Friends] => self.friends,
        }
    }
}

/// Whether `a` and `b` may connect directly in the conversation `channel`'s call, as
/// things stand now. The one place the rule is decided; that both hold a seat in the
/// call is the hub's to say ([`crate::hub::Hub::direct_peer`]).
///
/// "They already talk" means each has written in this conversation: a message of their
/// own that still stands. A call's record (written under the caller's name) and a
/// message taken back don't count, and neither does sharing a workspace: that is all
/// DM safety's "accepted" asks, and here it isn't enough.
pub(crate) async fn eligible(
    db: &mut PgConnection,
    channel: ChannelId,
    a: UserId,
    b: UserId,
) -> Result<bool, AppError> {
    /// `$u` has a message of their own standing in conversation `c`.
    macro_rules! wrote {
        ($u:literal) => {
            concat!(
                "EXISTS (SELECT 1 FROM messages m WHERE m.channel_id = c.id AND m.author_id = ",
                $u,
                " AND m.call IS NULL AND m.deleted_at IS NULL)"
            )
        };
    }
    type Row = (i64, i64, bool, bool, bool, Option<String>, Option<String>);
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT \
             (SELECT count(*) FROM channel_members cm WHERE cm.channel_id = c.id), \
             (SELECT count(*) FROM channel_members cm WHERE cm.channel_id = c.id \
                  AND cm.user_id IN ($2, $3) AND cm.request IS NULL), \
             EXISTS (SELECT 1 FROM user_blocks bl WHERE \
                  (bl.blocker_id = $2 AND bl.blocked_id = $3) \
                  OR (bl.blocker_id = $3 AND bl.blocked_id = $2)), ",
        crate::friends::friends!("$2", "$3"),
        ", ",
        wrote!("$2"),
        " AND ",
        wrote!("$3"),
        ", pa.direct_connections, pb.direct_connections \
         FROM channels c JOIN users pa ON pa.id = $2 JOIN users pb ON pb.id = $3 \
         WHERE c.id = $1 AND c.kind = 'direct'"
    ))
    .bind(channel.as_uuid())
    .bind(a.as_uuid())
    .bind(b.as_uuid())
    .fetch_optional(db)
    .await?;
    let Some((members, accepted, blocked, friends, both_wrote, a_choice, b_choice)) = row else {
        return Ok(false);
    };
    let facts = Facts {
        one_to_one: a != b && members == 2 && accepted == 2,
        blocked,
        friends,
        both_wrote,
        choices: [stored(a_choice.as_deref())?, stored(b_choice.as_deref())?],
    };
    Ok(facts.allow())
}

/// [`eligible`], on a connection from the pool.
async fn may_connect(
    state: &AppState,
    channel: ChannelId,
    a: UserId,
    b: UserId,
) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    eligible(&mut conn, channel, a, b).await
}

/// `user` just took a seat in the conversation `channel`'s call from `session`, with an
/// app that speaks direct calls: if the other person is in the call too and the rule
/// holds, the device holding their seat is told (`call.direct`) and this returns the
/// offer for the join's answer. Whoever joins first gets nothing, and neither does
/// anyone while the other only rings.
///
/// An offer tells the other app to start its direct connection again, and joining a
/// call going on isn't limited: so each offer counts against the joiner's signal limit,
/// and someone over it is offered nothing (nor is the other seat told), however often
/// they rejoin. Only a join that would be offered counts.
///
/// The call is on the relay either way, so a failure here is logged and offers nothing.
/// Asked for without a join (`by_gateway`), a new offer is told to `session` too.
pub(crate) async fn offer(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    by_gateway: bool,
) -> Option<DirectOffer> {
    let peer = state.hub.direct_peer(user, session, channel)?;
    match may_connect(state, channel, user, peer).await {
        Ok(true) => {}
        Ok(false) => return None,
        Err(e) => {
            tracing::warn!(error = %e, "checking whether a call may go direct failed");
            return None;
        }
    }
    // Over the limit: the join stands, on the relay.
    state.limit(RateLimitKind::CallSignals, user).ok()?;
    // The seats may have changed while the rule was read: the hub looks again.
    let offered = (state.hub).offer_direct(user, session, channel, peer, by_gateway)?;
    // And so may the rule, with nothing standing yet to withdraw.
    recheck(state, user).await;
    let stands = state.hub.offered_direct(user) == Some((channel, peer));
    stands.then_some(offered)
}

/// `user`'s device `session` just connected. It's told how the offer stands that it had
/// ([`Hub::tell_direct_again`]). In a call without one, or with one that's over, it may have
/// had no connection when the other took their seat, which offers nothing: they joined again
/// meanwhile, or a restart of the server brings both back at once, each at their own pace. So
/// the rule is asked now, within the limit of any other offer ([`offer`]). An offer that comes
/// of it is new to both, and this device is told so too: it may still have the connection of a
/// seat before, which the other has given up.
pub(crate) fn connected(state: &AppState, user: UserId, session: SessionId) {
    let Some(channel) = state.hub.tell_direct_again(user, session) else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        let offered = offer(&state, user, session, channel, true).await;
        if offered == Some(DirectOffer::StillOffered) {
            state.hub.tell_direct_again(user, session);
        }
    });
}

/// Relay a signal from `session`, the device holding `user`'s seat in the conversation
/// `channel`'s call, to the device holding the other seat (`call.signal`), and to
/// nothing else.
///
/// Counted against the sender's limit before anything is looked up, and refused when
/// longer than [`MAX_SIGNAL_BYTES`]. Not found, whatever the reason, unless both hold a
/// seat in that call on devices that speak direct calls and the rule holds right now.
pub async fn signal(
    state: &AppState,
    user: UserId,
    session: SessionId,
    channel: ChannelId,
    req: CallSignalRequest,
) -> Result<(), AppError> {
    state.limit(RateLimitKind::CallSignals, user)?;
    if req.signal.0.len() > MAX_SIGNAL_BYTES {
        return Err(AppError::PayloadTooLarge);
    }
    let peer = state
        .hub
        .direct_peer(user, session, channel)
        .ok_or(AppError::NotFound)?;
    if !may_connect(state, channel, user, peer).await? {
        return Err(AppError::NotFound);
    }
    let frame = ServerFrame::CallSignal {
        channel_id: channel,
        from: user,
        signal: req.signal,
    };
    // The seats may have changed while the rule was read: the hub looks again.
    if state.hub.send_direct(user, session, channel, peer, &frame) {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DirectConnections::{Friends, Never, Talk, Unknown};

    /// Two people who talk in a one-to-one conversation, both on "talk".
    fn talking() -> Facts {
        Facts {
            one_to_one: true,
            blocked: false,
            friends: false,
            both_wrote: true,
            choices: [Talk, Talk],
        }
    }

    #[test]
    fn people_who_talk_or_are_friends_may_connect_on_the_default() {
        assert!(talking().allow());
        let strangers = Facts {
            both_wrote: false,
            ..talking()
        };
        assert!(!strangers.allow(), "neither friends nor talking");
        let friends = Facts {
            friends: true,
            ..strangers
        };
        assert!(friends.allow(), "friends needn't have written");
    }

    #[test]
    fn never_a_block_a_request_or_a_group_always_refuse() {
        let friends = Facts {
            friends: true,
            ..talking()
        };
        assert!(friends.allow());
        for refused in [
            Facts {
                one_to_one: false,
                ..friends
            },
            Facts {
                blocked: true,
                ..friends
            },
            Facts {
                choices: [Never, Talk],
                ..friends
            },
            Facts {
                choices: [Talk, Never],
                ..friends
            },
            Facts {
                choices: [Friends, Never],
                ..friends
            },
            Facts {
                choices: [Unknown, Talk],
                ..friends
            },
            Facts {
                choices: [Friends, Unknown],
                ..friends
            },
        ] {
            assert!(!refused.allow(), "{refused:?}");
        }
    }

    #[test]
    fn friends_only_on_either_side_asks_for_friendship() {
        for choices in [[Friends, Talk], [Talk, Friends], [Friends, Friends]] {
            let talk = Facts {
                choices,
                ..talking()
            };
            assert!(!talk.allow(), "{choices:?}: talking isn't enough");
            let friends = Facts {
                friends: true,
                ..talk
            };
            assert!(friends.allow(), "{choices:?}: friends may");
        }
    }
}
