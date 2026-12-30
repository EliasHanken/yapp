//! Calls in direct and group conversations (M2a slice 8, ADR-0013). A conversation's
//! call is its voice room: the seats in it ([`super::voice`]). What a call adds is the
//! ring and the end. Taking the first seat starts the call and rings the people the
//! caller may ring, on every connection of theirs that negotiated `calls.v1`, until each
//! answers (takes a seat there), declines, the ring times out, or the caller leaves.
//! Anyone in the call may then ring one of them again ([`again`]).
//! When the last seat in it ends, the call is reported ([`CallEnded`]) for its record.

mod again;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::gateway::{RingDto, RingEnd, ServerFrame};
use yapp_protocol::http::VoiceStateDto;

use super::voice::{Arrival, Outbox};
use super::{Hub, Inner, JoinRefused, encode};

use again::Last;
pub use again::RingRefused;

/// Someone a call rings now.
struct Ring {
    /// Tells its timeout from a later ring's. All that a call's start rings have one id.
    id: u64,
    /// Whoever started the call, or rang them again ([`Hub::ring_again`]).
    from: UserId,
    since: OffsetDateTime,
    /// They were told ([`Hub::announce_rings`]). Until then nobody hears of the ring, not
    /// even that it stopped.
    announced: bool,
}

impl Ring {
    fn dto(&self, channel: ChannelId) -> RingDto {
        RingDto {
            channel_id: channel,
            from: self.from,
            since: self.since,
        }
    }
}

/// A call going on in a conversation, or one from before the server restarted whose people
/// may still take their seats back ([`Hub::hold_call`]).
struct Call {
    caller: UserId,
    started_at: OffsetDateTime,
    /// Someone besides the caller took a seat.
    answered: bool,
    /// Someone the caller rang picked up, while it rang them.
    picked_up: bool,
    /// When its start was counted against the caller's limit.
    counted_at: Option<Instant>,
    /// Whom it rings now.
    ringing: HashMap<UserId, Ring>,
    /// When it started, for [`Self::last`].
    began: Instant,
    /// What was last between it and each who isn't in it, for how long they're left in
    /// peace. Missing for those it knows nothing of since it began.
    last: HashMap<UserId, Last>,
    /// From before the server restarted, while its people may still take their seats back
    /// (until [`Hub::end_unclaimed_calls`]): it goes on with nobody in it.
    held: bool,
    /// While nobody is in a call that is `held`, when it ended if nobody comes: when the
    /// server stopped, or when the last of those who came back went again.
    stopped_at: Option<OffsetDateTime>,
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
    /// Someone it rang picked up, while it rang them: a wanted call.
    pub picked_up: bool,
    /// When its start was counted against the caller's limit on starting calls.
    pub counted_at: Option<Instant>,
}

impl Outbox {
    /// Queue `frame` for each of `user`'s `calls.v1` connections whose device (session)
    /// `on` picks.
    fn tell_rung(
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

    /// Ring those of ring `id` in `channel` who weren't told of it yet.
    fn announce(&mut self, inner: &mut Inner, channel: ChannelId, id: u64) {
        let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
            return;
        };
        let quiet = (call.ringing.iter_mut()).filter(|(_, ring)| ring.id == id && !ring.announced);
        let rung: Vec<(UserId, RingDto)> = quiet
            .map(|(user, ring)| {
                ring.announced = true;
                (*user, ring.dto(channel))
            })
            .collect();
        for (user, ring) in rung {
            self.tell_rung(inner, user, &ServerFrame::CallRinging(ring), |_| true);
        }
    }

    /// Stop those of `channel`'s rings that `which` picks, for `reason`, on all devices of
    /// each who was told of theirs. Returns them.
    fn stop_rings(
        &mut self,
        inner: &mut Inner,
        channel: ChannelId,
        reason: RingEnd,
        which: impl Fn(UserId, &Ring) -> bool,
    ) -> Vec<(UserId, Ring)> {
        let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
            return Vec::new();
        };
        let picked = call.ringing.extract_if(|user, ring| which(*user, ring));
        let stopped: Vec<(UserId, Ring)> = picked.collect();
        let frame = ServerFrame::CallRingEnded {
            channel_id: channel,
            reason,
        };
        for (user, _) in stopped.iter().filter(|(_, ring)| ring.announced) {
            self.tell_rung(inner, *user, &frame, |_| true);
        }
        stopped
    }

    /// `user`'s seat in `channel` ended: whomever they ring there stops being rung, and the
    /// last one out ends the call, unless others may still be on their way back into it.
    pub(super) fn left_call(&mut self, inner: &mut Inner, user: UserId, channel: ChannelId) {
        let still_on = inner.seats.anyone_in(channel);
        let theirs = |_, ring: &Ring| ring.from == user;
        self.stop_rings(inner, channel, RingEnd::CallerLeft, theirs);
        let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
            return;
        };
        call.last.insert(user, Last::Left(Instant::now()));
        if !still_on && call.held {
            call.stopped_at = Some(OffsetDateTime::now_utc());
        } else if !still_on {
            self.end_call(inner, channel, RingEnd::Ended);
        }
    }

    /// `user` took a seat with `session` in the call going on in `channel`, if there's one:
    /// they're not rung any more.
    fn came_in(&mut self, inner: &mut Inner, user: UserId, session: SessionId, channel: ChannelId) {
        let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
            return;
        };
        call.stopped_at = None;
        call.answered |= user != call.caller;
        call.last.remove(&user);
        let ring = call.ringing.remove(&user);
        call.picked_up |= ring.as_ref().is_some_and(|r| r.from == call.caller);
        if ring.is_some_and(|r| r.announced) {
            let here = |s| s == Some(session);
            let answered = |reason| ServerFrame::CallRingEnded {
                channel_id: channel,
                reason,
            };
            self.tell_rung(inner, user, &answered(RingEnd::AnsweredHere), here);
            let elsewhere = |s| !here(s);
            self.tell_rung(
                inner,
                user,
                &answered(RingEnd::AnsweredElsewhere),
                elsewhere,
            );
        }
    }

    /// `channel`'s call is over: whomever it still rings stops being rung, for `reason`,
    /// and it's reported for its record, ending now.
    fn end_call(&mut self, inner: &mut Inner, channel: ChannelId, reason: RingEnd) {
        self.stop_rings(inner, channel, reason, |_, _| true);
        if let Some(call) = inner.calls.by_channel.remove(&channel) {
            self.calls_ended.push(CallEnded {
                channel,
                caller: call.caller,
                started_at: call.started_at,
                ended_at: call.stopped_at.unwrap_or_else(OffsetDateTime::now_utc),
                answered: call.answered,
                picked_up: call.picked_up,
                counted_at: call.counted_at,
            });
        }
    }
}

impl Inner {
    /// Whether `session` may take `user`'s seat in `channel` back, asked for in `turn`
    /// ([`Hub::reclaim_seat`]).
    fn reclaimable(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        call: bool,
    ) -> bool {
        let here = |at| at == (channel, session);
        self.seats.holder(user).is_none_or(here)
            && self.seats.in_time(user, turn).is_ok()
            && (!call || self.calls.by_channel.contains_key(&channel))
    }
}

impl Hub {
    /// Seat `user` in the conversation `channel`'s call from `session`, leaving any other
    /// voice room: answering it if one is going on, or starting it, if `may_start`
    /// allows (a rate limit, asked only for a real start), to ring `ring` (those of the
    /// conversation's others the caller may ring; the caller checked `user` may join).
    /// `may_start` returns when the start was counted, which the call keeps.
    /// A start's rings are kept quiet until [`Hub::announce_rings`] with the id this
    /// returns. Returns everyone in the call too.
    pub fn join_call(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        arrival: Arrival,
        ring: &[UserId],
        may_start: impl FnOnce() -> Result<Instant, JoinRefused>,
    ) -> Result<(Vec<VoiceStateDto>, Option<u64>), JoinRefused> {
        let counted_at = Cell::new(None);
        let turn = arrival.turn;
        let allow = |inner: &Inner| {
            inner.seats.in_time(user, turn)?;
            // One from before a restart that nobody is back in is over: its people hung up,
            // or their apps are about to say otherwise, and then they're in this one.
            let going = inner.calls.by_channel.contains_key(&channel);
            if !going || !inner.seats.anyone_in(channel) {
                counted_at.set(Some(may_start()?));
            }
            Ok(())
        };
        self.take_seat(
            user,
            session,
            channel,
            arrival,
            allow,
            |inner, out| match counted_at.get() {
                Some(counted_at) => {
                    out.end_call(inner, channel, RingEnd::Ended);
                    Some(start(inner, user, channel, ring, Some(counted_at)))
                }
                None => {
                    out.came_in(inner, user, session, channel);
                    None
                }
            },
        )
    }

    /// Give `user` back the seat in `channel`'s room that this server forgot when it
    /// restarted ([`crate::voice::restart`]; the caller checked that they were in it, and
    /// may be). In a conversation (`call`) only while its call goes on: this never starts
    /// one. Whoever sat down since, on another device or elsewhere, is where they said
    /// last: that isn't undone. Nor is anything else settled about their seat since they asked
    /// ([`Arrival`]).
    pub fn reclaim_seat(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        arrival: Arrival,
        call: bool,
    ) -> Result<(), JoinRefused> {
        let turn = arrival.turn;
        let allow = |inner: &Inner| match inner.reclaimable(user, session, channel, turn, call) {
            true => Ok(()),
            false => Err(JoinRefused::NothingToReclaim),
        };
        self.take_seat(user, session, channel, arrival, allow, |inner, out| {
            inner.seats.taken_back(user);
            out.came_in(inner, user, session, channel);
        })
        .map(|_| ())
    }

    /// Whether [`Self::reclaim_seat`] would give them that seat now.
    pub fn may_reclaim(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        call: bool,
    ) -> bool {
        self.read().reclaimable(user, session, channel, turn, call)
    }

    /// A call from before the server restarted, started by `caller`, and answered: until
    /// [`Self::end_unclaimed_calls`], its people may take their seats back.
    pub fn hold_call(
        &self,
        channel: ChannelId,
        caller: UserId,
        started_at: OffsetDateTime,
        stopped_at: OffsetDateTime,
    ) {
        let mut inner = self.write();
        let call = Call {
            caller,
            started_at,
            answered: true,
            picked_up: false,
            counted_at: None,
            ringing: HashMap::new(),
            began: Instant::now(),
            last: HashMap::new(),
            held: true,
            stopped_at: Some(stopped_at),
        };
        inner.calls.by_channel.entry(channel).or_insert(call);
    }

    /// Nobody can take a seat back any more: calls from before the restart that nobody is
    /// in ended when the server stopped, or when the last one back in them went. The others
    /// are calls like any other from now on. Returns where those that go on are.
    pub fn end_unclaimed_calls(&self) -> Vec<ChannelId> {
        let mut out = Outbox::default();
        let going_on = {
            let mut inner = self.write();
            let inner = &mut *inner;
            let empty: Vec<ChannelId> = (inner.calls.by_channel.keys().copied())
                .filter(|channel| !inner.seats.anyone_in(*channel))
                .collect();
            for channel in empty {
                out.end_call(inner, channel, RingEnd::Ended);
            }
            for call in inner.calls.by_channel.values_mut() {
                call.held = false;
            }
            inner.calls.by_channel.keys().copied().collect()
        };
        self.finish_voice(out);
        going_on
    }

    /// Ring those whom the start of `channel`'s call `id` still rings, now that it stands.
    /// Does nothing if that call is over.
    pub fn announce_rings(&self, channel: ChannelId, id: u64) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            out.announce(&mut inner, channel, id);
        }
        self.finish_voice(out);
    }

    /// Whether a call is going on in `channel`.
    pub fn call_going(&self, channel: ChannelId) -> bool {
        self.read().calls.by_channel.contains_key(&channel)
    }

    /// Ring `id` in `channel` has gone on long enough: stop it for everyone it still rings.
    /// Later ones, of this call or the next in the same conversation, keep ringing.
    pub fn ring_timed_out(&self, channel: ChannelId, id: u64) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let this = |_, ring: &Ring| ring.id == id;
            out.stop_rings(&mut inner, channel, RingEnd::TimedOut, this);
        }
        self.finish_voice(out);
    }

    /// Stop `user`'s ring in `channel`, on all their devices, for `reason`. False if it
    /// wasn't ringing them.
    pub fn stop_ring(&self, user: UserId, channel: ChannelId, reason: RingEnd) -> bool {
        let mut out = Outbox::default();
        let stopped = {
            let mut inner = self.write();
            out.stop_rings(&mut inner, channel, reason, |rung, _| rung == user)
        };
        self.finish_voice(out);
        !stopped.is_empty()
    }

    /// `user` declined the call ringing them in `channel`: it stops ringing them on all
    /// their devices, and the people in the call hear who declined, if the ring was
    /// announced (`calls.v1`). False if it wasn't ringing them: then nobody hears a
    /// thing, so declining a call that never rang you (you and the caller have a block
    /// between you) looks like not answering it.
    pub fn decline_ring(&self, user: UserId, channel: ChannelId) -> bool {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let theirs = |rung, _: &Ring| rung == user;
            let stopped = out.stop_rings(&mut inner, channel, RingEnd::Declined, theirs);
            let Some((_, ring)) = stopped.first() else {
                return false;
            };
            if ring.announced {
                if let Some(call) = inner.calls.by_channel.get_mut(&channel) {
                    let rings = again::rings_so_far(call.last.get(&user).copied());
                    let at = Instant::now();
                    call.last.insert(user, Last::Declined { at, rings });
                }
                let frame = ServerFrame::CallDeclined {
                    channel_id: channel,
                    user_id: user,
                };
                for person in inner.seats.users_in(channel) {
                    out.tell_rung(&inner, person, &frame, |_| true);
                }
            }
        }
        self.finish_voice(out);
        true
    }

    /// Those of `users` who sit in a room or whom a call rings now: whoever a change of
    /// access or rights can reach in a call. One look for all of them, as a change may
    /// touch a whole workspace.
    pub fn in_or_rung(&self, users: &[UserId]) -> Vec<UserId> {
        let inner = self.read();
        let calls = inner.calls.by_channel.values();
        let rung: HashSet<UserId> = calls.flat_map(|c| c.ringing.keys().copied()).collect();
        let reached = |u: &&UserId| inner.seats.channel_of(**u).is_some() || rung.contains(*u);
        users.iter().filter(reached).copied().collect()
    }

    /// The calls ringing `user` now, oldest first.
    pub fn rings_of(&self, user: UserId) -> Vec<RingDto> {
        let inner = self.read();
        let mut rings: Vec<RingDto> = inner
            .calls
            .by_channel
            .iter()
            .filter_map(|(channel, call)| Some((channel, call.ringing.get(&user)?)))
            .filter(|(_, ring)| ring.announced)
            .map(|(channel, ring)| ring.dto(*channel))
            .collect();
        rings.sort_by_key(|r| (r.since, r.channel_id));
        rings
    }

    /// The server is stopping: every call going on ends now, as if everyone had just
    /// left, and is reported for its record like any other. Seats stay as they are; a
    /// seat that ends later finds no call, so nothing is recorded twice.
    pub fn end_all_calls(&self) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let going: Vec<ChannelId> = inner.calls.by_channel.keys().copied().collect();
            for channel in going {
                out.end_call(&mut inner, channel, RingEnd::Ended);
            }
        }
        self.finish_voice(out);
    }

    /// Tell `ended` of every call in a conversation that ends from now on.
    pub fn on_call_end(&self, ended: tokio::sync::mpsc::UnboundedSender<CallEnded>) {
        *self.call_ends.lock().unwrap_or_else(|p| p.into_inner()) = Some(ended);
    }
}

/// `caller` took the first seat in `channel`: the call starts, to ring those of `ring`
/// who aren't in it already once announced. Returns the id of its rings.
fn start(
    inner: &mut Inner,
    caller: UserId,
    channel: ChannelId,
    ring: &[UserId],
    counted_at: Option<Instant>,
) -> u64 {
    let id = inner.calls.next_id;
    inner.calls.next_id += 1;
    let started_at = OffsetDateTime::now_utc();
    let away = |u: &UserId| *u != caller && inner.seats.channel_of(*u) != Some(channel);
    let rung = |u| {
        let ring = Ring {
            id,
            from: caller,
            since: started_at,
            announced: false,
        };
        (u, ring)
    };
    let ringing = ring.iter().copied().filter(away).map(rung).collect();
    inner.calls.by_channel.insert(
        channel,
        Call {
            caller,
            started_at,
            answered: false,
            picked_up: false,
            counted_at,
            ringing,
            began: Instant::now(),
            last: HashMap::new(),
            held: false,
            stopped_at: None,
        },
    );
    id
}
