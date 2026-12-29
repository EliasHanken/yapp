//! Who a call you started is ringing, as the stage shows them (#169, ahead of #60): a
//! faded tile for each person in the conversation who isn't in the call, saying
//! Ringing…, Declined or No answer. The server rings for [`RING_FOR`]; this device only
//! knows when you started the call, so a call you joined shows the others as not in it, until
//! someone in it rings one of them again (`ring_again.rs`): that everyone in it is told.

use std::time::{Duration, Instant};

use yapp_client_core::Elsewhere;
use yapp_domain::{ChannelId, UserId};

use super::signs::Sign;

/// How long the server rings a call (ADR-0013).
pub(crate) const RING_FOR: Duration = yapp_protocol::calls::RINGS_FOR;

/// Why someone in the conversation isn't in its call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ghost {
    /// The call is ringing them.
    Ringing,
    /// They turned it down.
    Declined,
    /// It rang out. They may show to be elsewhere, as they do outside the call.
    NoAnswer(Option<Elsewhere>),
    /// You joined a call someone else started: whether it rang them isn't known here.
    Away(Option<Elsewhere>),
}

impl Ghost {
    /// What their tile says. Where they are is no more than you see of them anyway, and it
    /// never says which call, or with whom.
    pub(crate) fn line(self) -> &'static str {
        match self {
            Ghost::Ringing => "Ringing…",
            Ghost::Declined => "Declined",
            Ghost::NoAnswer(None) => "No answer",
            Ghost::Away(None) => "Not in the call",
            Ghost::NoAnswer(Some(at)) | Ghost::Away(Some(at)) => match at {
                Elsewhere::Offline => "Offline",
                Elsewhere::InAnotherCall => "In another call",
            },
        }
    }

    /// What it says where there's no room for words. Nothing of someone who's only not
    /// there: their faded face says that.
    pub(super) fn sign(self) -> Option<Sign> {
        match self {
            Ghost::Ringing => Some(Sign::ComingIn),
            Ghost::Declined => Some(Sign::Declined),
            Ghost::NoAnswer(_) => Some(Sign::NoAnswer),
            Ghost::Away(_) => None,
        }
    }
}

/// The conversation's `others` who aren't `in_call`, and why. `rung_for` is how long
/// ago you started the call, if you did; `again` how long ago each was rung again who was;
/// and `elsewhere` where someone shows to be. Someone who is still rung isn't said to be
/// anywhere: it rings them whatever they show.
pub(crate) fn ghosts(
    others: &[UserId],
    in_call: &[UserId],
    declined: &[UserId],
    again: &[(UserId, Duration)],
    rung_for: Option<Duration>,
    elsewhere: impl Fn(UserId) -> Option<Elsewhere>,
) -> Vec<(UserId, Ghost)> {
    others
        .iter()
        .filter(|u| !in_call.contains(u))
        .map(|&u| {
            let again = again
                .iter()
                .find(|(who, _)| *who == u)
                .map(|(_, rung)| *rung);
            let ghost = match again.or(rung_for) {
                _ if declined.contains(&u) => Ghost::Declined,
                Some(d) if d < RING_FOR => Ghost::Ringing,
                Some(_) => Ghost::NoAnswer(elsewhere(u)),
                None => Ghost::Away(elsewhere(u)),
            };
            (u, ghost)
        })
        .collect()
}

/// When you started a call, so its ghosts know whether it's still ringing.
#[derive(Debug, Default)]
pub(crate) struct RingClock {
    started: Option<(ChannelId, Instant)>,
}

impl RingClock {
    /// You started the call in `channel` at `now`.
    pub(crate) fn started(&mut self, channel: ChannelId, now: Instant) {
        self.started = Some((channel, now));
    }

    /// How long the call in `channel` has rung, if you started it.
    pub(crate) fn rung_for(&self, channel: ChannelId, now: Instant) -> Option<Duration> {
        let (ringing, since) = self.started?;
        (ringing == channel).then(|| now.saturating_duration_since(since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing is seen of where anyone is.
    fn unseen(_: UserId) -> Option<Elsewhere> {
        None
    }

    #[test]
    fn a_call_you_started_rings_the_others_then_rings_out() {
        let (a, b) = (UserId::new(), UserId::new());
        let soon = Some(Duration::from_secs(5));
        assert_eq!(
            ghosts(&[a, b], &[a], &[], &[], soon, unseen),
            [(b, Ghost::Ringing)]
        );
        let later = Some(RING_FOR);
        assert_eq!(
            ghosts(&[a, b], &[], &[], &[], later, unseen),
            [(a, Ghost::NoAnswer(None)), (b, Ghost::NoAnswer(None))]
        );
    }

    #[test]
    fn someone_who_declined_says_so_whenever() {
        let a = UserId::new();
        for rung in [Some(Duration::ZERO), Some(RING_FOR * 2), None] {
            assert_eq!(
                ghosts(&[a], &[], &[a], &[], rung, unseen),
                [(a, Ghost::Declined)]
            );
        }
    }

    #[test]
    fn a_call_you_joined_shows_the_others_as_not_in_it() {
        let a = UserId::new();
        assert_eq!(
            ghosts(&[a], &[], &[], &[], None, unseen),
            [(a, Ghost::Away(None))]
        );
        assert!(
            ghosts(&[a], &[a], &[], &[], None, unseen).is_empty(),
            "in it: no ghost"
        );
    }

    #[test]
    fn someone_rung_again_rings_from_then_whoever_started_the_call() {
        let (a, b) = (UserId::new(), UserId::new());
        for started in [Some(RING_FOR * 3), None] {
            let rest = started.map_or(Ghost::Away(None), |_| Ghost::NoAnswer(None));
            let shown = |rung| ghosts(&[a, b], &[], &[], &[(b, rung)], started, unseen);
            let soon = Duration::from_secs(5);
            assert_eq!(shown(soon), [(a, rest), (b, Ghost::Ringing)]);
            assert_eq!(shown(RING_FOR), [(a, rest), (b, Ghost::NoAnswer(None))]);
        }
    }

    #[test]
    fn where_someone_is_said_once_it_no_longer_rings_them() {
        let a = UserId::new();
        for (at, words) in [
            (Elsewhere::Offline, "Offline"),
            (Elsewhere::InAnotherCall, "In another call"),
        ] {
            let shown = |declined: &[UserId], rung| {
                let ghosts = ghosts(&[a], &[], declined, &[], rung, |_| Some(at));
                ghosts[0].1.line()
            };
            assert_eq!(shown(&[], Some(RING_FOR)), words);
            assert_eq!(shown(&[], None), words, "a call you joined");
            assert_eq!(shown(&[], Some(Duration::ZERO)), "Ringing…");
            assert_eq!(shown(&[a], Some(RING_FOR)), "Declined");
        }
    }

    #[test]
    fn the_clock_counts_only_for_the_call_you_started() {
        let (here, there) = (ChannelId::new(), ChannelId::new());
        let t0 = Instant::now();
        let mut clock = RingClock::default();
        assert_eq!(clock.rung_for(here, t0), None, unseen);
        clock.started(here, t0);
        assert_eq!(
            clock.rung_for(here, t0 + Duration::from_secs(3)),
            Some(Duration::from_secs(3))
        );
        assert_eq!(clock.rung_for(there, t0), None, unseen);
    }
}
