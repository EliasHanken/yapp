//! Ringing one person of a call again (`calls.again.v1`, ADR-0013), and how long each is left
//! in peace before that. What keeps them in peace is the call's, not the ringer's: whoever
//! asks, they're rung no more often. A call keeps it for people it may not ring as well, so
//! that asking for one of them is answered just the same.

use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::{RingEnd, ServerFrame};

use super::{Hub, Outbox, Ring};
use crate::calls::RingRests;

/// What was last between a call and someone who isn't in it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Last {
    /// It rang them again, or was asked to and may not.
    Rung(Instant),
    /// They declined.
    Declined(Instant),
    /// They were in it, and left.
    Left(Instant),
}

/// Why someone wasn't rung again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingRefused {
    /// Whoever asked isn't in that call, or there is none.
    NotInCall,
    /// They're left in peace for so much longer.
    Resting { retry_after_s: u64 },
    /// Whoever asked has started, and rung, too many lately.
    Limited { retry_after_s: u64 },
}

/// Until when someone is left in peace by a call that `began` then and rings for `ring`:
/// without a `last`, they're taken for rung as it started, also when it couldn't ring them.
fn in_peace_until(last: Option<Last>, began: Instant, ring: Duration, rests: RingRests) -> Instant {
    match last {
        None => began + ring + rests.unanswered,
        Some(Last::Rung(at)) => at + ring + rests.unanswered,
        Some(Last::Declined(at)) => at + rests.declined,
        Some(Last::Left(at)) => at + rests.unanswered,
    }
}

impl Hub {
    /// `by`, who must be in `channel`'s call, rings `user` there again for `ring`. The caller
    /// checked that `user` is in the conversation, and says in `may_ring` whether `by` may ring
    /// them: if not, nothing rings, and everything else is as if it did. `count` counts it
    /// against `by`'s limit, and is asked only once nothing else speaks against it.
    ///
    /// The ring is kept quiet until [`Self::announce_ring_again`] with the id this returns.
    /// None if they're in the call already.
    #[allow(clippy::too_many_arguments)]
    pub fn ring_again(
        &self,
        by: UserId,
        user: UserId,
        channel: ChannelId,
        may_ring: bool,
        ring: Duration,
        rests: RingRests,
        count: impl FnOnce() -> Result<(), RingRefused>,
    ) -> Result<Option<u64>, RingRefused> {
        let mut out = Outbox::default();
        let id = {
            let mut inner = self.write();
            let inner = &mut *inner;
            if inner.seats.channel_of(by) != Some(channel) {
                return Err(RingRefused::NotInCall);
            }
            let there = inner.seats.channel_of(user) == Some(channel);
            let id = inner.calls.next_id;
            let Some(call) = inner.calls.by_channel.get_mut(&channel) else {
                return Err(RingRefused::NotInCall);
            };
            if there {
                return Ok(None);
            }
            let now = Instant::now();
            let until = in_peace_until(call.last.get(&user).copied(), call.began, ring, rests);
            let wait = until.saturating_duration_since(now);
            if !wait.is_zero() {
                let retry_after_s = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
                return Err(RingRefused::Resting { retry_after_s });
            }
            count()?;
            inner.calls.next_id += 1;
            call.last.insert(user, Last::Rung(now));
            // One whose time is up, but whose timer hasn't come round to it.
            out.stop_rings(inner, channel, RingEnd::TimedOut, |rung, _| rung == user);
            if may_ring && let Some(call) = inner.calls.by_channel.get_mut(&channel) {
                let ring = Ring {
                    id,
                    from: by,
                    since: OffsetDateTime::now_utc(),
                    announced: false,
                };
                call.ringing.insert(user, ring);
            }
            id
        };
        self.finish_voice(out);
        Ok(Some(id))
    }

    /// Ring `id` ([`Self::ring_again`]) stands: it sounds, unless there is none because `by`
    /// may not ring `user`, and either way everyone in the call hears that `user` is rung.
    pub fn announce_ring_again(&self, by: UserId, user: UserId, channel: ChannelId, id: u64) {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let inner = &mut *inner;
            let at = |who| inner.seats.channel_of(who) == Some(channel);
            if !at(by) || at(user) {
                // They left meanwhile, which took the ring along, or it was answered.
                return;
            }
            out.announce(inner, channel, id);
            let frame = ServerFrame::CallRung {
                channel_id: channel,
                user_id: user,
            };
            for person in inner.seats.users_in(channel) {
                out.tell_rung(inner, person, &frame, |_| true);
            }
        }
        self.finish_voice(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decline_leaves_someone_in_peace_much_longer_than_no_answer() {
        let ring = Duration::from_secs(30);
        let rests = RingRests::default();
        let began = Instant::now();
        let later = began + Duration::from_secs(600);
        let rest = |last| in_peace_until(last, began, ring, rests);
        assert_eq!(rest(None), began + Duration::from_secs(40), "the first");
        assert_eq!(
            rest(Some(Last::Rung(later))),
            later + Duration::from_secs(40),
            "it rings, and then a moment"
        );
        assert_eq!(
            rest(Some(Last::Declined(later))),
            later + Duration::from_secs(300)
        );
        assert_eq!(
            rest(Some(Last::Left(later))),
            later + Duration::from_secs(10)
        );
    }
}
