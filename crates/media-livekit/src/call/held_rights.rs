//! What you may send in a call, as the media server last said it, and when not to believe it.
//!
//! A mute for everyone that comes in the middle of a reconnect can have the media server
//! give the connection up. The SDK (0.13) then makes a new one with the pass it had as the
//! reconnect began, which is from before the mute, and the media server goes by the pass
//! (LiveKit 1.14). So what a reconnect gives back counts only once it's over, and only if
//! the connection is still the one that was told. On a new one nobody here can tell a mute
//! that has ended from an old pass: that takes a fresh one.

use livekit::prelude::*;

/// Everything we ever send.
const SOURCES: [TrackSource; 4] = [
    TrackSource::Microphone,
    TrackSource::Screenshare,
    TrackSource::ScreenshareAudio,
    TrackSource::Camera,
];

/// Which of [`SOURCES`] you may send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct May([bool; 4]);

impl May {
    pub(super) fn by(may: impl Fn(TrackSource) -> bool) -> Self {
        May(SOURCES.map(may))
    }

    pub(super) fn send(&self, source: TrackSource) -> bool {
        (SOURCES.iter().zip(self.0)).any(|(s, may)| *s == source && may)
    }

    fn and(self, other: May) -> May {
        May(std::array::from_fn(|n| self.0[n] && other.0[n]))
    }
}

/// How things stand once a reconnect is over.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum After {
    /// Nothing was given back meanwhile.
    AsBefore,
    /// This holds from now on.
    Now(May),
    /// More than before, on a new connection: maybe only by the pass it was made with.
    Doubtful,
}

/// `S` names a connection to the media server.
pub(super) struct HeldRights<S = ParticipantSid> {
    held: May,
    connection: S,
    reconnecting: bool,
    /// Said during the reconnect that is going on, and more than was held.
    given: Option<May>,
}

impl<S: PartialEq> HeldRights<S> {
    pub(super) fn new(held: May, connection: S) -> Self {
        HeldRights {
            held,
            connection,
            reconnecting: false,
            given: None,
        }
    }

    /// The media server says you `may`. Returns what to go by for now.
    pub(super) fn said(&mut self, may: May) -> May {
        if self.reconnecting {
            self.held = may.and(self.held);
            self.given = (may != self.held).then_some(may);
        } else {
            self.held = may;
        }
        self.held
    }

    pub(super) fn reconnecting(&mut self) {
        self.reconnecting = true;
    }

    /// The reconnect is over, on `connection`.
    pub(super) fn reconnected(&mut self, connection: S) -> After {
        self.reconnecting = false;
        let same = self.connection == connection;
        self.connection = connection;
        match self.given.take() {
            None => After::AsBefore,
            Some(may) if same => {
                self.held = may;
                After::Now(may)
            }
            Some(_) => After::Doubtful,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: May = May([true; 4]);
    const MUTED: May = May([false, true, false, true]);
    const NOTHING: May = May([false; 4]);

    fn reconnecting(held: May) -> HeldRights<u8> {
        let mut rights = HeldRights::new(held, 1);
        rights.reconnecting();
        rights
    }

    #[test]
    fn what_is_said_holds_at_once_while_connected() {
        let mut rights = HeldRights::new(ALL, 1);
        assert_eq!(rights.said(MUTED), MUTED);
        assert_eq!(rights.said(ALL), ALL);
        assert!(MUTED.send(TrackSource::Camera));
        assert!(!MUTED.send(TrackSource::Microphone));
    }

    #[test]
    fn a_mute_holds_at_once_during_a_reconnect() {
        let mut rights = reconnecting(ALL);
        assert_eq!(rights.said(MUTED), MUTED);
        assert_eq!(rights.reconnected(1), After::AsBefore);
        assert_eq!(rights.said(ALL), ALL, "and ends as ever");
    }

    #[test]
    fn a_new_connection_that_gives_back_what_was_taken_isnt_believed() {
        let mut rights = reconnecting(ALL);
        rights.said(MUTED);
        assert_eq!(rights.said(ALL), MUTED);
        assert_eq!(rights.reconnected(2), After::Doubtful);
        // The one before the reconnect counts the same.
        let mut rights = reconnecting(MUTED);
        assert_eq!(rights.said(ALL), MUTED);
        assert_eq!(rights.reconnected(2), After::Doubtful);
    }

    #[test]
    fn a_mute_that_ended_while_the_same_connection_was_away_is_over() {
        let mut rights = reconnecting(MUTED);
        assert_eq!(rights.said(ALL), MUTED, "not before it's back");
        assert_eq!(rights.reconnected(1), After::Now(ALL));
        assert_eq!(rights.reconnected(1), After::AsBefore);
    }

    #[test]
    fn given_and_taken_again_during_a_reconnect_nothing_was_given() {
        let mut rights = reconnecting(MUTED);
        rights.said(ALL);
        assert_eq!(rights.said(NOTHING), NOTHING);
        assert_eq!(rights.reconnected(2), After::AsBefore);
    }

    #[test]
    fn a_new_connection_that_gives_no_more_goes_on() {
        let mut rights = reconnecting(ALL);
        assert_eq!(rights.reconnected(2), After::AsBefore);
        rights.reconnecting();
        rights.said(ALL);
        assert_eq!(rights.reconnected(3), After::AsBefore);
    }
}
