//! The call made quiet on this device for as long as the app needs it: while you record a
//! voice message or listen to one. Nothing of it is told to the server, so others don't
//! see you muted or deafened, and your own mute and deafen stay what you make them: they
//! act again once it's over. It holds for whichever call you're in meanwhile, and in one
//! you join.

use std::sync::{Mutex, PoisonError, Weak};

use crate::client::ClientHandle;
use crate::engine::Shared;
use crate::voice::voice_changed;

/// What of a call is quiet on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallQuiet {
    /// The call doesn't hear you.
    Microphone,
    /// Nor do you hear the call.
    Everything,
}

/// What it's to be, by each [`QuietCall`] there is.
#[derive(Debug, Default)]
pub(crate) struct Quiet(Mutex<Vec<CallQuiet>>);

impl Quiet {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<CallQuiet>> {
        // Each change is a single push or remove: nothing a panic could leave halfway.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The quietest anyone asks for.
    pub(crate) fn now(&self) -> Option<CallQuiet> {
        self.lock().iter().max().copied()
    }
}

/// Keeps the call quiet until it's dropped.
#[must_use = "the call is quiet only while this is kept"]
pub struct QuietCall {
    shared: Weak<Shared>,
    what: CallQuiet,
}

impl QuietCall {
    pub fn what(&self) -> CallQuiet {
        self.what
    }
}

impl Drop for QuietCall {
    fn drop(&mut self) {
        let Some(sh) = self.shared.upgrade() else {
            return;
        };
        {
            let mut asked = sh.calls.quiet.lock();
            if let Some(mine) = asked.iter().position(|w| *w == self.what) {
                asked.swap_remove(mine);
            }
        }
        voice_changed(&sh);
    }
}

impl ClientHandle {
    /// Make the call quiet on this device until the answer is dropped. To go from one
    /// [`CallQuiet`] to another without a gap, ask for the next before dropping the last.
    pub fn quiet_call(&self, what: CallQuiet) -> QuietCall {
        self.shared.calls.quiet.lock().push(what);
        voice_changed(&self.shared);
        QuietCall {
            shared: std::sync::Arc::downgrade(&self.shared),
            what,
        }
    }

    /// Whether, and how, the call is quiet on this device now.
    pub fn call_quiet(&self) -> Option<CallQuiet> {
        self.shared.calls.quiet.now()
    }
}
