//! Direct one-to-one calls (fast voice slice 6, `calls.direct.v1`): between which two
//! devices a call's offer and signals travel. The hub knows who holds which seat
//! ([`super::voice`]) and which connections speak the feature; whether the two people
//! may connect directly at all is for the database to say ([`crate::direct_calls`]).
//!
//! Nothing here reaches anyone but the device holding the other seat of a call with
//! exactly two people in it: not their other devices, not a connection that didn't
//! name the feature, and nobody while one of the two is only being rung.

use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::direct_calls::DirectOffer;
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

    /// Queue `frame` for `user`'s device `session`, on its connections that speak
    /// `calls.direct.v1`.
    fn tell_direct(
        &self,
        out: &mut Outbox,
        (user, session): (UserId, SessionId),
        frame: &ServerFrame,
    ) {
        let (Some(conns), Some(text)) = (self.by_user.get(&user), encode(frame)) else {
            return;
        };
        let on_device = |id| self.conns.get(id).is_some_and(|e| e.session == session);
        out.deliver(
            conns
                .iter()
                .filter(|(id, c)| c.direct_calls && on_device(id)),
            &text,
        );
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

    /// The call in `channel` may go direct: tell the device holding `to`'s seat there, with
    /// `session` the device holding `user`'s, which hears it in its join's answer. The offer
    /// stands from then on ([`Hub::offered_direct`]). Decided again under one lock: None,
    /// with nothing sent, unless `to` is still [`Hub::direct_peer`] of that seat. One that
    /// stands between these two seats isn't made again, or their apps would start anew: as
    /// one connects while the other joins, both ask, and the second is told it still stands.
    ///
    /// Without an answer to say it in (`by_gateway`), `session` is told of a new offer here as
    /// well, before the other device can send it a signal.
    pub fn offer_direct(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        to: UserId,
        by_gateway: bool,
    ) -> Option<DirectOffer> {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let peer = inner.direct_peer(user, session, channel);
            let peer = peer.filter(|(peer, _)| *peer == to)?;
            // A seat taken again starts without one, also from the same device.
            if inner.seats.offered_direct(user) == Some((channel, session, peer)) {
                return Some(DirectOffer::StillOffered);
            }
            inner.seats.offer_direct((user, session), peer);
            let offered = ServerFrame::CallDirect {
                channel_id: channel,
                direct: DirectOffer::Offered,
            };
            if by_gateway {
                inner.tell_direct(&mut out, (user, session), &offered);
            }
            inner.tell_direct(&mut out, peer, &offered);
        }
        self.finish_voice(out);
        Some(DirectOffer::Offered)
    }

    /// The call `user` is in and the other person in it, if they were offered a direct
    /// connection and that still stands.
    pub fn offered_direct(&self, user: UserId) -> Option<(ChannelId, UserId)> {
        let offered = self.read().seats.offered_direct(user);
        offered.map(|(channel, _, (other, _))| (channel, other))
    }

    /// The call in `channel` between `user` and `other` may not be direct any more: the
    /// devices holding the two seats are told, once, if they were offered it.
    pub fn withdraw_direct(&self, user: UserId, channel: ChannelId, other: UserId) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let Some((at, session, peer)) = inner.seats.offered_direct(user) else {
                return;
            };
            if at != channel || peer.0 != other {
                return;
            }
            inner.seats.withdraw_direct(user);
            let withdrawn = ServerFrame::CallDirect {
                channel_id: channel,
                direct: DirectOffer::Withdrawn,
            };
            for seat in [(user, session), peer] {
                inner.tell_direct(&mut out, seat, &withdrawn);
            }
        }
        self.finish_voice(out);
    }

    /// `user` has a new seat in `channel`'s call: whoever was offered a direct connection
    /// with the one before, and none with this one, is told it's over.
    pub fn settle_direct(&self, user: UserId, channel: ChannelId) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let Some(peer) = inner.seats.settle_direct(user, channel) else {
                return;
            };
            let withdrawn = ServerFrame::CallDirect {
                channel_id: channel,
                direct: DirectOffer::Withdrawn,
            };
            inner.tell_direct(&mut out, peer, &withdrawn);
        }
        self.finish_voice(out);
    }

    /// `user`'s device `session` just connected: what it was told of a direct connection
    /// may have been lost, so it's told how that stands. One that was offered none hears
    /// nothing. Returns the call it's in if no offer stands there.
    pub fn tell_direct_again(&self, user: UserId, session: SessionId) -> Option<ChannelId> {
        let mut out = Outbox::default();
        let without = {
            let inner = self.read();
            let Some((channel_id, stands)) = inner.seats.direct_word(user, session) else {
                let seat = inner.seats.holder(user)?;
                return (seat.1 == session).then_some(seat.0);
            };
            let direct = match stands {
                true => DirectOffer::StillOffered,
                false => DirectOffer::Withdrawn,
            };
            let frame = ServerFrame::CallDirect { channel_id, direct };
            inner.tell_direct(&mut out, (user, session), &frame);
            (!stands).then_some(channel_id)
        };
        self.finish_voice(out);
        without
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
        let mut out = Outbox::default();
        {
            let inner = self.read();
            let peer = inner.direct_peer(user, session, channel);
            let Some(peer) = peer.filter(|(peer, _)| *peer == to) else {
                return false;
            };
            inner.tell_direct(&mut out, peer, frame);
        }
        self.finish_voice(out);
        true
    }
}
