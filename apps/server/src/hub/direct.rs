//! Direct one-to-one calls (fast voice slice 6, `calls.direct.v1`): between which two
//! devices a call's offer and signals travel. The hub knows who holds which seat
//! ([`super::voice`]) and which connections speak the feature; whether the two people
//! may connect directly at all is for the database to say ([`crate::direct_calls`]).
//!
//! Nothing here reaches anyone but the device holding the other seat of a call with
//! exactly two people in it: not their other devices, not a connection that didn't
//! name the feature, and nobody while one of the two is only being rung.

use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::voice::Outbox;
use super::{Hub, Inner, encode};

impl Inner {
    /// Whether `session` is a device of `user`'s with a connection that speaks
    /// `calls.direct.v1`.
    fn speaks_direct(&self, user: UserId, session: SessionId) -> bool {
        let on_device = |id| self.conns.get(id).is_some_and(|e| e.session == session);
        self.by_user
            .get(&user)
            .is_some_and(|conns| conns.iter().any(|(id, c)| c.direct_calls && on_device(id)))
    }

    /// The other seat in `channel`'s call, if the call could go direct from `session`:
    /// that device holds `user`'s seat there, exactly one other person is in it, and
    /// both seats' devices speak `calls.direct.v1`.
    fn direct_peer(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
    ) -> Option<(UserId, SessionId)> {
        let seated = self.seats.devices_in(channel);
        let [a, b] = seated.as_slice() else {
            return None;
        };
        let peer = match (user, session) {
            me if me == *a => *b,
            me if me == *b => *a,
            _ => return None,
        };
        (self.speaks_direct(user, session) && self.speaks_direct(peer.0, peer.1)).then_some(peer)
    }
}

impl Hub {
    /// The other person in `channel`'s call, if it could go direct from `session`:
    /// that device holds `user`'s seat there, exactly one other person is in the call,
    /// and both seats' devices have a connection that speaks `calls.direct.v1`. None
    /// while the other is only being rung: they have no seat yet.
    pub fn direct_peer(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
    ) -> Option<UserId> {
        let inner = self.read();
        inner.direct_peer(user, session, channel).map(|(u, _)| u)
    }

    /// Send `frame` from `session`, the device holding `user`'s seat in `channel`'s
    /// call, to the device holding `to`'s seat there, on its connections that speak
    /// `calls.direct.v1`, and to nothing else. Decided again and queued under one lock:
    /// false, with nothing sent, unless `to` is still [`Hub::direct_peer`] of that seat.
    pub fn send_direct(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        to: UserId,
        frame: &ServerFrame,
    ) -> bool {
        let Some(text) = encode(frame) else {
            return false;
        };
        let mut out = Outbox::default();
        {
            let inner = self.read();
            let Some((peer, device)) = inner.direct_peer(user, session, channel) else {
                return false;
            };
            if peer != to {
                return false;
            }
            let Some(conns) = inner.by_user.get(&peer) else {
                return false;
            };
            let on_device = |id| inner.conns.get(id).is_some_and(|e| e.session == device);
            out.deliver(
                conns
                    .iter()
                    .filter(|(id, c)| c.direct_calls && on_device(id)),
                &text,
            );
        }
        self.finish_voice(out);
        true
    }
}
