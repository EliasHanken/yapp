//! Renewing the connection. The server ends a connection it wants a fresh one instead of
//! (`resync.required`): you joined a workspace or left one, or this device fell behind.
//! That's no outage: the next one is made at once, and until it's there nothing says that
//! we're offline and nothing that a call, an unsent message or someone typing hangs on is
//! forgotten. Only when that fails, or takes a while, is it what any lost connection is.

use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::client::{ClientEvent, ConnectionState};
use crate::engine::Shared;

/// How many are made at once in a row; a server that keeps asking waits longer each time.
const AT_ONCE: u32 = 3;

/// A connection that lasted this long is no part of a row.
const LASTED: Duration = Duration::from_secs(10);

/// How long one may take before it's said that we're connecting.
const UNNOTICED: Duration = Duration::from_secs(3);

/// The renewals in a row.
#[derive(Default)]
pub(crate) struct Row(u32);

/// When to make the connection the server asked for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    AtOnce,
    /// It asked too often: wait as after this many failures.
    AfterFailures(u32),
}

impl Row {
    /// The server asked for a new connection, the last one having `lasted`.
    pub(crate) fn asked(&mut self, lasted: Duration) -> Next {
        if lasted >= LASTED {
            self.0 = 0;
        }
        self.0 = self.0.saturating_add(1);
        match self.0.checked_sub(AT_ONCE) {
            None | Some(0) => Next::AtOnce,
            Some(too_many) => Next::AfterFailures(too_many),
        }
    }
}

/// While a connection is being renewed: say that we're connecting once that takes long.
/// Never ends.
pub(crate) async fn mind_the_time(sh: &Shared) -> std::convert::Infallible {
    tokio::time::sleep(UNNOTICED).await;
    if sh.renewing.load(Ordering::Relaxed) && *sh.state.borrow() == ConnectionState::Online {
        sh.set_state(ConnectionState::Connecting);
    }
    std::future::pending().await
}

/// A new connection is up: say so, or, if nobody noticed that the last one ended, that what
/// isn't told live may have changed meanwhile.
pub(crate) fn connected(sh: &Shared) {
    sh.renewing.store(false, Ordering::Relaxed);
    if *sh.state.borrow() != ConnectionState::Online {
        return sh.set_state(ConnectionState::Online);
    }
    sh.custom_emoji_may_have_changed();
    crate::threads::on_connect(sh);
    let _ = sh.events.send(ClientEvent::Renewed);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOON: Duration = Duration::from_millis(50);

    #[test]
    fn a_server_that_keeps_asking_is_made_to_wait_longer_each_time() {
        let mut row = Row::default();
        for _ in 0..AT_ONCE {
            assert_eq!(row.asked(SOON), Next::AtOnce);
        }
        assert_eq!(row.asked(SOON), Next::AfterFailures(1));
        assert_eq!(row.asked(SOON), Next::AfterFailures(2));
    }

    #[test]
    fn a_connection_that_lasted_ends_the_row() {
        let mut row = Row::default();
        for _ in 0..9 {
            row.asked(SOON);
        }
        assert_eq!(row.asked(LASTED), Next::AtOnce);
        assert_eq!(row.asked(SOON), Next::AtOnce);
    }
}
