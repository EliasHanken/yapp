//! Calls in direct and group conversations (M2a slice 8, ADR-0013). A conversation's
//! call is its voice room: the seats in it ([`super::voice`]). What a call adds is the
//! ring and the end. Taking the first seat starts the call and rings the people the
//! caller may ring, on every connection of theirs that negotiated `calls.v1`, until each
//! answers (takes a seat there), declines, the ring times out, or the caller leaves.
//! When the last seat in it ends, the call is reported ([`CallEnded`]) for its record.

use std::collections::{HashMap, HashSet};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::gateway::{RingDto, RingEnd, ServerFrame};
use yapp_protocol::http::VoiceStateDto;

use super::voice::Outbox;
use super::{Hub, Inner, JoinRefused, encode};

/// A call going on in a conversation.
struct Call {
    /// Tells this call's ring timeout from a later call's in the same conversation.
    id: u64,
    caller: UserId,
    started_at: OffsetDateTime,
    /// Someone besides the caller took a seat.
    answered: bool,
    /// Whom it rings now (since `started_at`).
    ringing: HashSet<UserId>,
}

#[derive(Default)]
pub(super) struct Calls {
    by_channel: HashMap<ChannelId, Call>,
    next_id: u64,
}

/// A call in a conversation that ended: what its record says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallEnded {
    pub channel: ChannelId,
    /// Whoever started it.
    pub caller: UserId,
    pub started_at: OffsetDateTime,
    /// When the last person left.
    pub ended_at: OffsetDateTime,
    /// Someone besides the caller joined.
    pub answered: bool,
}

impl Outbox {
    /// Queue `frame` for each of `user`'s `calls.v1` connections whose device (session)
    /// `on` picks.
    fn to_ringed(
        &mut self,
        inner: &Inner,
        user: UserId,
        frame: &ServerFrame,
        on: impl Fn(Option<SessionId>) -> bool,
    ) {
        let Some(text) = encode(frame) else { return };
        let Some(conns) = inner.by_user.get(&user) else {
            return;
        };
        let session = |id| inner.conns.get(id).map(|e| e.session);
        let chosen = conns.iter().filter(|(id, c)| c.calls && on(session(id)));
        self.deliver(chosen, &text);
    }

    /// Stop `user`'s ring in `channel` on all their devices.
    fn ring_ended(&mut self, inner: &Inner, user: UserId, channel: ChannelId, reason: RingEnd) {
        let frame = ServerFrame::CallRingEnded {
            channel_id: channel,
            reason,
        };
        self.to_ringed(inner, user, &frame, |_| true);
    }

    /// `user`'s seat in `channel` ended: a caller who leaves stops their rings, and the
    /// last one out ends the call.
    pub(super) fn left_call(&mut self, inner: &mut Inner, user: UserId, channel: ChannelId) {
        let still_on = inner.seats.anyone_in(channel);
        let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
            return;
        };
        let stopped: Vec<UserId> = if user == call.caller || !still_on {
            call.ringing.drain().collect()
        } else {
            Vec::new()
        };
        let reason = if user == call.caller {
            RingEnd::CallerLeft
        } else {
            RingEnd::Ended
        };
        if !still_on && let Some(call) = inner.calls.by_channel.remove(&channel) {
            self.calls_ended.push(CallEnded {
                channel,
                caller: call.caller,
                started_at: call.started_at,
                ended_at: OffsetDateTime::now_utc(),
                answered: call.answered,
            });
        }
        for rung in stopped {
            self.ring_ended(inner, rung, channel, reason);
        }
    }
}

impl Hub {
    /// Seat `user` in the conversation `channel`'s call from `session`, leaving any other
    /// voice room: answering it if one is going on, or starting it and ringing `ring`
    /// (those of the conversation's others the caller may ring; the caller checked
    /// `user` may join). Returns everyone in the call and, for a call this started that
    /// rings anyone, the id to time its ring out with ([`Hub::ring_timed_out`]).
    pub fn join_call(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        (self_mute, self_deaf): (bool, bool),
        ring: &[UserId],
    ) -> Result<(Vec<VoiceStateDto>, Option<u64>), JoinRefused> {
        self.take_seat(
            user,
            session,
            channel,
            (self_mute, self_deaf),
            |inner, out| match inner.calls.by_channel.get_mut(&channel) {
                Some(call) => {
                    call.answered |= user != call.caller;
                    if call.ringing.remove(&user) {
                        let here = |s| s == Some(session);
                        let answered = |reason| ServerFrame::CallRingEnded {
                            channel_id: channel,
                            reason,
                        };
                        out.to_ringed(inner, user, &answered(RingEnd::AnsweredHere), here);
                        let elsewhere = |s| !here(s);
                        out.to_ringed(
                            inner,
                            user,
                            &answered(RingEnd::AnsweredElsewhere),
                            elsewhere,
                        );
                    }
                    None
                }
                None => start(inner, out, user, channel, ring),
            },
        )
    }

    /// Whether a call is going on in `channel`.
    pub fn call_going(&self, channel: ChannelId) -> bool {
        self.read().calls.by_channel.contains_key(&channel)
    }

    /// The ring of call `id` in `channel` has gone on long enough: stop it for everyone
    /// it still rings. A later call in the same conversation keeps ringing.
    pub fn ring_timed_out(&self, channel: ChannelId, id: u64) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
                return;
            };
            if call.id != id {
                return;
            }
            let stopped: Vec<UserId> = call.ringing.drain().collect();
            for user in stopped {
                out.ring_ended(&inner, user, channel, RingEnd::TimedOut);
            }
        }
        self.finish_voice(out);
    }

    /// Stop `user`'s ring in `channel`, on all their devices, for `reason`. False if it
    /// wasn't ringing them.
    pub fn stop_ring(&self, user: UserId, channel: ChannelId, reason: RingEnd) -> bool {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
                return false;
            };
            if !call.ringing.remove(&user) {
                return false;
            }
            out.ring_ended(&inner, user, channel, reason);
        }
        self.finish_voice(out);
        true
    }

    /// The calls ringing `user` now, oldest first.
    pub fn rings_of(&self, user: UserId) -> Vec<RingDto> {
        let inner = self.read();
        let mut rings: Vec<RingDto> = inner
            .calls
            .by_channel
            .iter()
            .filter(|(_, call)| call.ringing.contains(&user))
            .map(|(channel, call)| RingDto {
                channel_id: *channel,
                from: call.caller,
                since: call.started_at,
            })
            .collect();
        rings.sort_by_key(|r| (r.since, r.channel_id));
        rings
    }

    /// Tell `ended` of every call in a conversation that ends from now on.
    pub fn on_call_end(&self, ended: tokio::sync::mpsc::UnboundedSender<CallEnded>) {
        *self.call_ends.lock().unwrap_or_else(|p| p.into_inner()) = Some(ended);
    }
}

/// `caller` took the first seat in `channel`: the call starts and rings those of `ring`
/// who aren't in it already. Returns the call's id if it rings anyone.
fn start(
    inner: &mut Inner,
    out: &mut Outbox,
    caller: UserId,
    channel: ChannelId,
    ring: &[UserId],
) -> Option<u64> {
    let id = inner.calls.next_id;
    inner.calls.next_id += 1;
    let started_at = OffsetDateTime::now_utc();
    let ringing: HashSet<UserId> = ring
        .iter()
        .copied()
        .filter(|u| *u != caller && inner.seats.channel_of(*u) != Some(channel))
        .collect();
    let frame = ServerFrame::CallRinging(RingDto {
        channel_id: channel,
        from: caller,
        since: started_at,
    });
    for user in &ringing {
        out.to_ringed(inner, *user, &frame, |_| true);
    }
    let rings = !ringing.is_empty();
    inner.calls.by_channel.insert(
        channel,
        Call {
            id,
            caller,
            started_at,
            answered: false,
            ringing,
        },
    );
    rings.then_some(id)
}
