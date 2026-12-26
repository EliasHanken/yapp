//! Whom someone in a call talks aside to (`voice.aside.v1`, T99). It lives on the speaker's
//! seat and ends with it. Whatever changes under the hub's lock (a seat, a connection, a
//! block) is followed by [`Inner::hold_asides`] under the same lock, so someone who can't be
//! talked to any more is off the list before anything else happens. The media server
//! doesn't hear of any of it: the speaker's app tells it who may have that track.

use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::aside::{AsideDto, AsideTo};
use yapp_protocol::gateway::ServerFrame;

use super::voice::Outbox;
use super::{Hub, Inner};

/// The turns ([`Hub::request_turn`]) of the last requests that had their way on a seat. One
/// from before changes nothing any more: it was overtaken.
#[derive(Debug, Clone, Copy)]
pub(super) struct AsideTurns {
    /// Whom to talk to, or that it's over.
    chosen: u64,
    /// Talking to them, or not.
    talking: u64,
}

impl AsideTurns {
    /// As if everything was asked for in `turn`: nothing from before it counts.
    pub(super) fn since(turn: u64) -> Self {
        AsideTurns {
            chosen: turn,
            talking: turn,
        }
    }
}

/// Why someone didn't get to talk aside ([`Hub::choose_aside`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsideRefused {
    /// The device doesn't hold the seat there, or its person may not speak.
    NotSeated,
    /// This one of those chosen can't be reached.
    Unreachable(UserId),
    /// Something asked for later stands.
    Overtaken,
}

/// Why someone isn't shown talking aside ([`Hub::talk_aside`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkRefused {
    /// The device doesn't hold a seat with someone chosen.
    NobodyChosen,
    /// They hear nothing themselves.
    Deafened,
    /// Something asked for later stands.
    Overtaken,
}

impl Inner {
    /// Whether `speaker`, in `channel`, may talk aside to `user`: they sit there with an
    /// app that knows side talk, and no block is between the two. While their device has no
    /// connection nobody can say what its app knows: then it's `unknown`.
    fn hears_aside(
        &self,
        speaker: UserId,
        channel: ChannelId,
        user: UserId,
        unknown: bool,
    ) -> bool {
        let seat = self.seats.by_user.get(&user);
        let Some(seat) = seat.filter(|s| s.channel == channel) else {
            return false;
        };
        let knows = match self.session_connected(user, seat.session) {
            true => (self.conns_of(user, seat.session, |c| c.asides).next()).is_some(),
            false => unknown,
        };
        knows && !self.blocks.hidden(speaker, user)
    }

    /// Take whoever can't be talked to aside any more off every list. To be called after
    /// each change of a seat, a connection or a block, under the same lock.
    pub(super) fn hold_asides(&mut self, out: &mut Outbox) {
        self.keep_in_asides(out, |inner, speaker, channel, user| {
            // Someone whose connection breaks for a moment stays.
            inner.hears_aside(speaker, channel, user, true)
        });
    }

    /// Leave on everyone's list only those `stays` says, given the speaker and their room.
    /// A list that ends up empty is over.
    fn keep_in_asides(
        &mut self,
        out: &mut Outbox,
        stays: impl Fn(&Inner, UserId, ChannelId, UserId) -> bool,
    ) {
        let seats = self.seats.by_user.iter();
        let asides: Vec<(UserId, ChannelId, AsideDto)> = seats
            .filter_map(|(speaker, seat)| Some((*speaker, seat.channel, seat.aside?)))
            .collect();
        for (speaker, channel, aside) in asides {
            let people = aside.to.people();
            let to: AsideTo = people
                .filter(|user| stays(self, speaker, channel, *user))
                .collect();
            if to == aside.to {
                continue;
            }
            let Some(seat) = self.seats.by_user.get_mut(&speaker) else {
                continue;
            };
            seat.aside = (!to.is_empty()).then_some(AsideDto { to, ..aside });
            let now = seat.state(speaker);
            out.tell(self, channel, &ServerFrame::VoiceJoined(now));
        }
    }
}

impl Hub {
    /// A turn for asking what others then see of a seat, taken as the request comes in,
    /// before anything is read for it: of two that cross, the later one decides.
    pub fn request_turn(&self) -> u64 {
        self.next_turn_of_requests.fetch_add(1, Ordering::Relaxed)
    }

    /// `user`'s device `session`, in `channel`, talks aside to `to` from now on, in place of
    /// whomever it did before, asked for in `turn`. `closed` are those of them who turned
    /// side talk off.
    pub fn choose_aside(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        to: AsideTo,
        closed: &[UserId],
    ) -> Result<(), AsideRefused> {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let seat = inner.seats.by_user.get(&user);
            let seat = seat
                .filter(|s| s.session == session && s.channel == channel && s.may(|r| r.speak))
                .ok_or(AsideRefused::NotSeated)?;
            if turn < seat.aside_turns.chosen {
                return Err(AsideRefused::Overtaken);
            }
            let reached = |who: &UserId| {
                !closed.contains(who) && inner.hears_aside(user, channel, *who, false)
            };
            if let Some(who) = to.people().find(|who| !reached(who)) {
                return Err(AsideRefused::Unreachable(who));
            }
            let seat = inner.seats.by_user.get_mut(&user);
            let seat = seat.ok_or(AsideRefused::NotSeated)?;
            let before = seat.aside;
            let talking = before.is_some_and(|a| a.talking);
            seat.aside = Some(AsideDto { to, talking });
            seat.aside_turns.chosen = turn;
            if seat.aside != before {
                let now = seat.state(user);
                out.tell(&inner, channel, &ServerFrame::VoiceJoined(now));
            }
        }
        self.finish_voice(out);
        Ok(())
    }

    /// `user`'s device `session` began (`on`) or stopped talking to those chosen, as it said
    /// in `turn`.
    pub fn talk_aside(
        &self,
        user: UserId,
        session: SessionId,
        turn: u64,
        on: bool,
    ) -> Result<(), TalkRefused> {
        let mut refused = TalkRefused::NobodyChosen;
        let done = self.change_seat(user, session, |_, seat| {
            if turn < seat.aside_turns.talking {
                refused = TalkRefused::Overtaken;
                return false;
            }
            match &mut seat.aside {
                Some(_) if on && seat.self_deaf => {
                    refused = TalkRefused::Deafened;
                    return false;
                }
                Some(aside) => aside.talking = on,
                None if on => return false,
                None => {}
            }
            seat.aside_turns.talking = turn;
            true
        });
        match done {
            true => Ok(()),
            false => Err(refused),
        }
    }

    /// `user`'s device `session` is done talking aside, as it said in `turn`. Nothing happens
    /// unless it holds their seat, nor to someone chosen later.
    pub fn end_aside(&self, user: UserId, session: SessionId, turn: u64) {
        self.change_seat(user, session, |_, seat| {
            if turn < seat.aside_turns.chosen {
                return false;
            }
            seat.aside = None;
            seat.aside_turns.chosen = turn;
            seat.aside_turns.talking = seat.aside_turns.talking.max(turn);
            true
        });
    }

    /// Nobody talks aside to `closed` any more: they turned it off.
    pub fn out_of_asides(&self, closed: &[UserId]) {
        let mut out = Outbox::default();
        self.write()
            .keep_in_asides(&mut out, |_, _, _, user| !closed.contains(&user));
        self.finish_voice(out);
    }

    /// Whether `user` sits in `channel` and has chosen someone to talk aside to.
    pub fn talks_aside(&self, user: UserId, channel: ChannelId) -> bool {
        let inner = self.read();
        let seat = inner.seats.by_user.get(&user);
        seat.is_some_and(|s| s.channel == channel && s.aside.is_some())
    }
}
