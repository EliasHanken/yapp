//! When this program is asked to end.

use anyhow::Result;
use tokio::signal::unix::{Signal, SignalKind, signal};

/// Every way that leaves time to clean up. The AI is in a session of its own ([`crate::alone`]), so
/// nothing but us ends it.
pub struct Ends {
    ctrl_c: Signal,
    /// Somebody ends it from elsewhere, or the computer shuts down.
    term: Signal,
    /// The terminal's window was closed.
    hang_up: Signal,
}

impl Ends {
    /// From here on none of them ends the program by itself.
    pub fn new() -> Result<Ends> {
        Ok(Ends {
            ctrl_c: signal(SignalKind::interrupt())?,
            term: signal(SignalKind::terminate())?,
            hang_up: signal(SignalKind::hangup())?,
        })
    }

    pub async fn asked(&mut self) {
        tokio::select! {
            _ = self.ctrl_c.recv() => {}
            _ = self.term.recv() => {}
            _ = self.hang_up.recv() => {}
        }
    }
}
