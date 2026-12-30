//! Reactions thrown at a spot in a call (`voice.react.v1`): passed on to the devices there, and
//! kept nowhere. A connection whose queue is full misses one instead of being closed as a slow
//! consumer.

use yapp_domain::SessionId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::share::ShareSlot;
use yapp_protocol::thrown::{ReactionThrownDto, ThrownAt};

use super::{Hub, encode};

/// Why a reaction wasn't thrown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrowRefused {
    /// The device doesn't hold a seat there, they don't, or they don't share that screen.
    NotThere,
    /// Whoever throws may not speak there.
    MayNotSpeak,
}

impl Hub {
    /// Tell the devices in its call that speak `voice.react.v1` of `thrown`, from `session`:
    /// whoever threw it too, and nobody with a block between them. With one between them and
    /// whom it's thrown at, only they are told: others would see it land on someone who
    /// doesn't.
    pub fn throw_reaction(
        &self,
        session: SessionId,
        thrown: ReactionThrownDto,
    ) -> Result<(), ThrowRefused> {
        let (by, at, room) = (thrown.by, thrown.user_id, thrown.channel_id);
        let inner = self.read();
        match inner.seats.may_speak(by, session, room) {
            None => return Err(ThrowRefused::NotThere),
            Some(false) => return Err(ThrowRefused::MayNotSpeak),
            Some(true) => {}
        }
        let there = match thrown.at {
            ThrownAt::Person => inner.seats.holder(at).is_some_and(|(c, _)| c == room),
            ThrownAt::Screen => inner.seats.shares_screen(at, room, ShareSlot::First),
            ThrownAt::SecondScreen => inner.seats.shares_screen(at, room, ShareSlot::Second),
            ThrownAt::Unknown => false,
        };
        if !there {
            return Err(ThrowRefused::NotThere);
        }
        let apart = |a, b| a != b && inner.blocks.hidden(a, b);
        let only_you = apart(by, at);
        let Some(text) = encode(&ServerFrame::VoiceReaction(thrown)) else {
            return Ok(());
        };
        for (user, device) in inner.seats.devices_in(room) {
            if user == by || !(only_you || apart(by, user)) {
                for (_, conn) in inner.conns_of(user, device, |c| c.thrown) {
                    // Full: it misses this one; closed: the gateway unregisters it.
                    let _ = conn.tx.try_send(text.clone());
                }
            }
        }
        Ok(())
    }
}
