//! A direct connection beside the call (fast voice slices 7a and 7b,
//! docs/plans/2026-12-20-fast-voice.md "Direct 1:1 calls"): in a call between two people,
//! their devices may also connect straight to each other. The call itself stays where it
//! is: everyone sends their voice both ways, and each listener picks the one they hear.
//!
//! This is the engine's side of it, [`DirectWay`]: it makes the connection, and changes
//! what is heard without a gap. Whether to connect at all, and with whom, isn't its to
//! decide: [`course`] says when, with what the two apps tell each other ([`signal`]) and
//! what you allow ([`choice`]), and the driver carries it out (`driver/direct.rs`).
//!
//! Only in an app that speaks it: `calls.direct.v1` may be switched off
//! (`version::SERVER_ONLY_FEATURES`). Then the driver hears nothing of all this.

mod choice;
pub(super) mod course;
pub(crate) mod signal;

use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::direct_calls::DirectOffer;

pub(crate) use choice::known;
pub(super) use choice::{CallingOff, Leave};
use signal::Signal;

use super::{BoxFuture, CallError};

/// What the driver hears about direct connections, besides from the engine.
pub(crate) enum DirectWord {
    /// The server says whether that conversation's call may go direct.
    Said(ChannelId, DirectOffer),
    /// The answer with a seat in that conversation's call, asked for at that time, says it
    /// may.
    OfferedWithSeat(ChannelId, Instant),
    /// `from` sent this in that conversation's call.
    Signal {
        room: ChannelId,
        from: UserId,
        signal: Signal,
    },
    /// End the one with them (`None`: whoever it's with) now.
    CallOff(Option<UserId>),
}

/// When a seat was asked for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SeatAsked {
    pub(super) at: Instant,
    /// How many offers had come by the gateway.
    pub(super) offers: u64,
}

/// What the answer with a seat means for a direct connection.
/// Without an offer in it there is none any more, unless one came by the gateway since the
/// seat was asked for: the other person took theirs right after.
pub(super) fn said_by_answer(
    answer: Option<DirectOffer>,
    offered_since: bool,
) -> Option<DirectOffer> {
    answer.or((!offered_since).then_some(DirectOffer::Withdrawn))
}

/// One try at a direct connection, counted within a call by client-core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DirectTry(pub u64);

/// What became of a direct connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectNews {
    /// What they send arrives steadily: it can be listened to ([`DirectWay::listen`]).
    Works,
    /// Nothing arrives, or not steadily, or no sound where the media server has some. It may
    /// be the first news of a connection that is there and doesn't work yet. The engine has gone
    /// back to the media server's copy by itself, and stays there until told otherwise.
    /// [`DirectNews::Works`] follows if it comes back.
    Quiet,
    /// It's gone, and won't come back.
    Over,
}

/// Direct connections in a call that is up, one at a time. From the moment one is made,
/// your microphone goes both ways, muted and unmuted as one.
///
/// Whatever happens here, the call goes on: the media server's copy is always there to
/// go back to, playing silently.
pub trait DirectWay: Send + Sync {
    /// Waits until `identity`, the media server's name for someone, is in the room, or for
    /// a while: who takes a seat in the call is still on their way there. Whether they are
    /// is for a try to find out.
    fn arrives(&self, identity: &str) -> BoxFuture<'static, ()>;

    /// Begin `the_try` with `identity`, the media server's name for the other person, in
    /// place of any before it, and give back what to send them. The one before ends then,
    /// with no news of its own: from here on there's only news of this one. If this one
    /// can't begin, the one before goes on as it was. It holds this device's
    /// network addresses: only for someone who may have them. Waits a while for someone who
    /// isn't in the room yet. Dropped before it's done, it comes to nothing once
    /// [`DirectWay::close`] is called.
    fn offer(
        &self,
        the_try: DirectTry,
        identity: &str,
    ) -> BoxFuture<'static, Result<String, CallError>>;

    /// Begin `the_try` with `identity` from what they offered, in place of any before it,
    /// and give back the answer. It holds addresses, as an offer does.
    fn answer(
        &self,
        the_try: DirectTry,
        identity: &str,
        offer: String,
    ) -> BoxFuture<'static, Result<String, CallError>>;

    /// They answered the offer of `the_try`.
    fn accept(
        &self,
        the_try: DirectTry,
        answer: String,
    ) -> BoxFuture<'static, Result<(), CallError>>;

    /// Listen to them directly in `the_try`, or through the media server. The change waits
    /// for a pause in what they say, for a few seconds at most, and the way left is only
    /// silenced once the other one plays.
    fn listen(&self, the_try: DirectTry, directly: bool);

    /// End the direct connection, if there is one: back to the media server's copy first.
    fn close(&self);

    /// End the one with `identity` (`None`: with whoever it is) without a wait: from here on
    /// nothing of you goes to them directly, nor by one that [`DirectWay::close`] is ending.
    fn cut(&self, identity: Option<&str>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_answered_without_an_offer_ends_the_one_before_it_only() {
        let offered = Some(DirectOffer::Offered);
        assert_eq!(said_by_answer(offered, false), offered);
        assert_eq!(said_by_answer(None, false), Some(DirectOffer::Withdrawn));
        // The other person joined right after, and that reached us before the answer.
        assert_eq!(said_by_answer(None, true), None);
    }
}
