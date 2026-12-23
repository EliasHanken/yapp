//! A full reconnect of our own, for a connection that takes nothing new any more.
//!
//! Whatever is added to a connection has to be offered to the media server and answered.
//! LiveKit's SDK (0.13) queues those offers, and the queue can get stuck for good: one asked
//! for in the very moment an answer comes in waits for a task that has just ended, and every
//! later one waits behind it (`queue_negotiation` in its `rtc_session.rs`). What's sent
//! already goes on, and what's added never is: nobody hears a new microphone or sees a new
//! share, and nothing says so. Only a new connection has a new queue, and the SDK publishes
//! everything anew in it.
//!
//! A full reconnect is a gap of a moment in what you hear and what others hear of you. So
//! it's only made while something of yours should be sent and isn't, and never over and over.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use livekit::SimulateScenario;
use livekit::prelude::*;
use tokio::time::Instant;

/// The waits before each full reconnect in a row, with nothing received in between. After
/// the last there's no other: it's something else, which a new connection doesn't mend.
const PAUSES: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// How long a full reconnect may take to begin.
const BEGINNING: Duration = Duration::from_secs(2);

/// What to do about something that has no line to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Next {
    /// The SDK may only have lost the one request for it.
    PublishAgain,
    /// It's muted: nobody misses it until it isn't.
    WaitForUnmute,
    /// Reconnect in full after this long.
    Reconnect(Duration),
    GiveUp,
}

#[derive(Debug, Default)]
pub(super) struct FreshStarts(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// The connection something was published again in, for want of a line.
    published_again: Option<ParticipantSid>,
    /// The one where that didn't help.
    stuck: Option<ParticipantSid>,
    /// The full reconnects made since something was last received.
    made: usize,
}

impl FreshStarts {
    /// For something in `session` without a line, which `sends` or is muted.
    pub(super) fn next(&self, session: &ParticipantSid, sends: bool) -> Next {
        let mut state = self.lock();
        if state.published_again.as_ref() != Some(session) {
            state.published_again = Some(session.clone());
            return Next::PublishAgain;
        }
        state.stuck = Some(session.clone());
        match PAUSES.get(state.made) {
            _ if !sends => Next::WaitForUnmute,
            Some(pause) => Next::Reconnect(*pause),
            None => Next::GiveUp,
        }
    }

    /// Whether publishing again didn't help in `session`: nothing new will.
    pub(super) fn is_stuck(&self, session: &ParticipantSid) -> bool {
        self.lock().stuck.as_ref() == Some(session)
    }

    /// The server receives what was missing.
    pub(super) fn received(&self) {
        *self.lock() = State::default();
    }

    /// As if one had been made and hadn't helped: the next has to wait.
    #[cfg(test)]
    pub(super) fn made_one(&self) {
        self.lock().made = 1;
    }

    /// Reconnect `room` in full; whether that has begun.
    pub(super) async fn reconnect(&self, room: &Room) -> bool {
        self.lock().made += 1;
        let session = room.local_participant().sid();
        tracing::warn!("the connection takes nothing new any more: reconnecting in full");
        // The SDK's only way to ask for one; its name is for what it's mostly used for.
        if let Err(e) = room
            .simulate_scenario(SimulateScenario::FullReconnect)
            .await
        {
            tracing::warn!(error = %e, "couldn't reconnect in full");
            return false;
        }
        let asked = Instant::now();
        while asked.elapsed() < BEGINNING {
            let begun = room.connection_state() != ConnectionState::Connected
                || room.local_participant().sid() != session;
            if begun {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(n: usize) -> ParticipantSid {
        format!("PA_{n}").try_into().unwrap()
    }

    /// Each new connection stuck like the one before: a few reconnects, ever further apart,
    /// and then none.
    #[test]
    fn it_never_reconnects_over_and_over() {
        let starts = FreshStarts::default();
        let mut pauses = Vec::new();
        for n in 0..20 {
            assert_eq!(starts.next(&session(n), true), Next::PublishAgain);
            match starts.next(&session(n), true) {
                Next::Reconnect(pause) => pauses.push(pause),
                next => {
                    assert_eq!(next, Next::GiveUp);
                    continue;
                }
            }
            starts.lock().made += 1;
        }
        assert_eq!(pauses, PAUSES);
        assert!(pauses.is_sorted());

        starts.received();
        assert_eq!(starts.next(&session(0), true), Next::PublishAgain);
        let first = Next::Reconnect(Duration::ZERO);
        assert_eq!(starts.next(&session(0), true), first, "counted anew");
    }

    #[test]
    fn it_doesnt_reconnect_for_a_muted_one() {
        let starts = FreshStarts::default();
        assert_eq!(starts.next(&session(1), false), Next::PublishAgain);
        assert!(!starts.is_stuck(&session(1)), "it may have helped");
        assert_eq!(starts.next(&session(1), false), Next::WaitForUnmute);
        assert!(starts.is_stuck(&session(1)) && !starts.is_stuck(&session(2)));
        let unmuted = starts.next(&session(1), true);
        assert_eq!(unmuted, Next::Reconnect(Duration::ZERO));
    }
}
