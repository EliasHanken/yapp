//! What the server shows others of your share, and of your camera, follows what this
//! device sends (M2b slice 2; camera slice 3). The engine carries the share itself; the server only says who shares
//! (`share.v1`), and it can forget: it ends a share when the seat moves or the
//! connection drops and comes back (slice 1). So this compares what we share with what
//! the server shows of us, each time either changes, and tells it when they differ:
//! `PUT /v1/voice/share` while sharing, `DELETE` once not.
//!
//! The server's own word on our share comes back over the gateway a moment after it
//! answers, so a share just told isn't told again until [`ECHO_WAIT`] has passed without
//! that word. Failures are tried again later, waiting longer each time; a refusal to let
//! you share ends the share.
//!
//! The same keeps your camera in step (`PUT`/`DELETE /v1/voice/camera`), with one
//! difference the driver makes: a camera is said to be on *before* it is published,
//! since the server counts the room's cameras then, so this only follows it once it is
//! on ([`Announcer::accepted`]), and says it's off once it's unpublished.
//!
//! Pure: the driver passes the time in, which keeps the tests free of real clocks.

use std::time::Duration;

use tokio::time::Instant;
use yapp_protocol::share::ShareKind;

/// How long the server's word on a share it accepted may take to arrive before it is
/// told again.
pub(crate) const ECHO_WAIT: Duration = Duration::from_secs(5);
/// Waits after failing to tell it, doubling up to the cap.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_CAP: Duration = Duration::from_secs(30);

/// What the server is told about your share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claim {
    NotSharing,
    Sharing(Option<ShareKind>),
}

/// Something the server is told about you: a share, or whether your camera is on
/// (`bool`).
pub(crate) trait Claimed: Copy + Eq {
    /// Whether it says something is on (as opposed to withdrawing it).
    fn is_on(self) -> bool;
}

impl Claimed for Claim {
    fn is_on(self) -> bool {
        matches!(self, Claim::Sharing(_))
    }
}

impl Claimed for bool {
    fn is_on(self) -> bool {
        self
    }
}

/// How the server answered a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Done,
    /// It won't show it.
    Refused(Refusal),
    /// It didn't get through, or the server couldn't now (`retry_after`: when it said
    /// to come back).
    Failed {
        retry_after: Option<Duration>,
    },
}

/// Why the server won't show something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// You may not send it here.
    NotAllowed,
    /// The room has as many cameras on as it may.
    Full,
    /// It was meant for a call you're no longer in (only sound).
    Elsewhere,
}

/// What the driver has to do about an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Fine,
    /// Stop sending it: the server won't show it.
    Stop(Refusal),
}

#[derive(Debug)]
pub(crate) struct Announcer<C> {
    /// What the server last accepted from us; `None` before anything, or after a
    /// refusal.
    told: Option<C>,
    /// When it accepted it, until its word on it came back (or [`ECHO_WAIT`] passed).
    told_at: Option<Instant>,
    /// A claim on its way.
    sending: Option<C>,
    /// Not before this, after a failure.
    retry_at: Option<Instant>,
    /// Failures in a row.
    failures: u32,
}

impl<C> Default for Announcer<C> {
    fn default() -> Self {
        Announcer {
            told: None,
            told_at: None,
            sending: None,
            retry_at: None,
            failures: 0,
        }
    }
}

impl<C: Claimed> Announcer<C> {
    /// What to tell the server now, if anything, given what we share (`want`) and what
    /// it shows of us (`server`; `None` when we can't know: offline, or the seat isn't
    /// on this device). Unknown, only a withdrawal goes out, so a share that ended with
    /// the seat is withdrawn too (the server ignores it from a device without the seat).
    pub(crate) fn next(&mut self, want: C, server: Option<C>, now: Instant) -> Option<C> {
        // Waits that are over are forgotten, so `wake_at` never names a time gone by.
        if self.told_at.is_some_and(|at| at + ECHO_WAIT <= now) {
            self.told_at = None;
        }
        if self.retry_at.is_some_and(|at| at <= now) {
            self.retry_at = None;
        }
        if self.sending.is_some() {
            return None;
        }
        match server {
            Some(seen) if seen == want => {
                self.told = Some(want);
                self.told_at = None;
                self.failures = 0;
                return None;
            }
            // Its word on what it accepted may still be on the way.
            Some(_) if self.told == Some(want) && self.told_at.is_some() => return None,
            Some(_) => {}
            None => {
                let withdraw = !want.is_on() && self.told.is_some_and(Claimed::is_on);
                if !withdraw {
                    return None;
                }
            }
        }
        if self.retry_at.is_some() {
            return None;
        }
        self.sending = Some(want);
        Some(want)
    }

    /// The server answered the claim sent last.
    pub(crate) fn answered(&mut self, answer: Answer, now: Instant) -> Outcome {
        let Some(sent) = self.sending.take() else {
            return Outcome::Fine;
        };
        match answer {
            Answer::Done => {
                self.told = Some(sent);
                self.told_at = Some(now);
                self.failures = 0;
                Outcome::Fine
            }
            Answer::Refused(why) => {
                self.told = None;
                self.told_at = None;
                // Withdrawing needs no permission; nothing more to say.
                if sent.is_on() {
                    Outcome::Stop(why)
                } else {
                    Outcome::Fine
                }
            }
            Answer::Failed { retry_after } => {
                let doubled = RETRY_FIRST.saturating_mul(1 << self.failures.min(6));
                let wait = doubled.min(RETRY_CAP).max(retry_after.unwrap_or_default());
                self.failures += 1;
                self.retry_at = Some(now + wait);
                Outcome::Fine
            }
        }
    }

    /// The server accepted `claim`, told outside of [`Self::next`] (a camera is said to
    /// be on before it's published); its word on it is on the way.
    pub(crate) fn accepted(&mut self, claim: C, now: Instant) {
        self.told = Some(claim);
        self.told_at = Some(now);
        self.failures = 0;
        self.retry_at = None;
    }

    /// Whether the server may show something of ours: it was told so, or is being told.
    pub(crate) fn may_be_shown(&self) -> bool {
        let said = [self.told, self.sending];
        said.into_iter().flatten().any(Claimed::is_on)
    }

    /// When [`Self::next`] may have something new to say without anything else
    /// changing.
    pub(crate) fn wake_at(&self) -> Option<Instant> {
        let echo = self.told_at.map(|at| at + ECHO_WAIT);
        match (echo, self.retry_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Claim = Claim::Sharing(Some(ShareKind::Window));
    const OFF: Claim = Claim::NotSharing;

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn a_share_is_told_once_and_not_again_while_the_servers_word_is_on_its_way() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        assert_eq!(a.next(WINDOW, Some(OFF), t0), Some(WINDOW));
        assert_eq!(a.next(WINDOW, Some(OFF), t0), None, "one at a time");
        assert_eq!(a.answered(Answer::Done, t0), Outcome::Fine);
        assert_eq!(
            a.next(WINDOW, Some(OFF), t0 + s(1)),
            None,
            "its word is coming"
        );
        assert_eq!(a.next(WINDOW, Some(WINDOW), t0 + s(2)), None, "it came");
        assert_eq!(a.wake_at(), None, "nothing to wait for");
    }

    #[test]
    fn a_share_the_server_forgot_is_told_again() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        a.next(WINDOW, Some(OFF), t0);
        a.answered(Answer::Done, t0);
        a.next(WINDOW, Some(WINDOW), t0 + s(1));
        // The connection dropped and came back: the server starts us not sharing.
        assert_eq!(a.next(WINDOW, None, t0 + s(2)), None, "offline: unknown");
        assert_eq!(a.next(WINDOW, Some(OFF), t0 + s(3)), Some(WINDOW));
    }

    #[test]
    fn a_share_whose_word_never_comes_is_told_again_after_the_wait() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        a.next(WINDOW, Some(OFF), t0);
        a.answered(Answer::Done, t0);
        assert_eq!(a.wake_at(), Some(t0 + ECHO_WAIT));
        assert_eq!(a.next(WINDOW, Some(OFF), t0 + ECHO_WAIT - s(1)), None);
        assert_eq!(a.next(WINDOW, Some(OFF), t0 + ECHO_WAIT), Some(WINDOW));
    }

    #[test]
    fn a_stop_is_told_even_when_the_seat_already_left() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        a.next(WINDOW, Some(OFF), t0);
        a.answered(Answer::Done, t0);
        a.next(WINDOW, Some(WINDOW), t0 + s(1));
        assert_eq!(a.next(OFF, None, t0 + s(2)), Some(OFF), "withdrawn");
        a.answered(Answer::Done, t0 + s(2));
        assert_eq!(a.next(OFF, None, t0 + s(10)), None, "once");
        assert_eq!(a.wake_at(), None, "and nothing left to wait for");
    }

    #[test]
    fn a_stop_while_the_server_shows_the_share_is_told() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        assert_eq!(a.next(OFF, Some(WINDOW), t0), Some(OFF));
        a.answered(Answer::Done, t0);
        assert_eq!(a.next(OFF, Some(OFF), t0 + s(1)), None);
    }

    #[test]
    fn a_share_may_be_shown_until_the_server_took_it_back() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        assert!(!a.may_be_shown());
        a.next(WINDOW, Some(OFF), t0);
        assert!(a.may_be_shown(), "on its way");
        a.answered(Answer::Done, t0);
        a.next(OFF, Some(WINDOW), t0 + s(1));
        assert!(a.may_be_shown(), "being taken back");
        a.answered(Answer::Failed { retry_after: None }, t0 + s(1));
        assert!(a.may_be_shown(), "that didn't get through");
        a.next(OFF, Some(WINDOW), t0 + s(2));
        a.answered(Answer::Done, t0 + s(2));
        assert!(!a.may_be_shown());
    }

    #[test]
    fn nothing_is_said_while_the_server_is_unknown_and_nothing_was_told() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        assert_eq!(a.next(WINDOW, None, t0), None);
        assert_eq!(a.next(OFF, None, t0), None);
        assert_eq!(a.next(OFF, Some(OFF), t0), None);
    }

    #[test]
    fn switching_what_is_shared_is_told() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        let screen = Claim::Sharing(Some(ShareKind::Screen));
        a.next(WINDOW, Some(OFF), t0);
        a.answered(Answer::Done, t0);
        a.next(WINDOW, Some(WINDOW), t0);
        assert_eq!(a.next(screen, Some(WINDOW), t0 + s(1)), Some(screen));
    }

    #[test]
    fn failures_wait_longer_each_time_up_to_a_cap_and_at_least_as_told() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        let mut now = t0;
        let mut waits = Vec::new();
        for _ in 0..8 {
            assert_eq!(a.next(WINDOW, Some(OFF), now), Some(WINDOW));
            a.answered(Answer::Failed { retry_after: None }, now);
            let at = a.wake_at().expect("a retry is due");
            assert_eq!(
                a.next(WINDOW, Some(OFF), at - Duration::from_millis(1)),
                None
            );
            waits.push(at - now);
            now = at;
        }
        assert_eq!(waits[0], RETRY_FIRST);
        assert_eq!(waits[1], RETRY_FIRST * 2);
        assert_eq!(*waits.last().unwrap(), RETRY_CAP);

        a.next(WINDOW, Some(OFF), now);
        a.answered(
            Answer::Failed {
                retry_after: Some(s(90)),
            },
            now,
        );
        assert_eq!(a.wake_at(), Some(now + s(90)), "the server's word wins");

        // It got through: the next failure starts from the first wait again.
        a.next(WINDOW, Some(OFF), now + s(90));
        a.answered(Answer::Done, now + s(90));
        a.next(WINDOW, Some(WINDOW), now + s(91));
        let later = now + s(100);
        a.next(Claim::NotSharing, Some(WINDOW), later);
        a.answered(Answer::Failed { retry_after: None }, later);
        assert_eq!(a.wake_at(), Some(later + RETRY_FIRST));
    }

    #[test]
    fn a_camera_said_on_before_publishing_is_followed_from_then_on() {
        let (mut a, t0) = (Announcer::<bool>::default(), Instant::now());
        a.accepted(true, t0);
        assert_eq!(
            a.next(true, Some(false), t0 + s(1)),
            None,
            "its word is coming"
        );
        assert_eq!(a.next(true, Some(true), t0 + s(2)), None);
        // The server forgot it (the connection came back): said again.
        assert_eq!(a.next(true, Some(false), t0 + s(3)), Some(true));
        assert_eq!(
            a.answered(Answer::Refused(Refusal::Full), t0 + s(3)),
            Outcome::Stop(Refusal::Full)
        );
        // Unpublished, then withdrawn, also with the seat gone.
        a.accepted(true, t0 + s(4));
        assert_eq!(a.next(false, None, t0 + s(5)), Some(false));
    }

    #[test]
    fn a_refused_share_ends_and_is_not_told_again() {
        let (mut a, t0) = (Announcer::default(), Instant::now());
        a.next(WINDOW, Some(OFF), t0);
        assert_eq!(
            a.answered(Answer::Refused(Refusal::NotAllowed), t0),
            Outcome::Stop(Refusal::NotAllowed)
        );
        assert_eq!(a.wake_at(), None);
        // The driver stopped it: we share nothing, and the server shows nothing.
        assert_eq!(a.next(OFF, Some(OFF), t0 + s(1)), None);
    }
}
