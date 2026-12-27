//! Quieter while people talk: whether the sound of others' shares steps back while someone
//! you hear talks. On your side only, kept per device like the speakers, and applied to a
//! call in progress. How it is done is the engine's
//! ([`super::CallControls::quieter_shares`]).

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// The preference that keeps the choice.
const PREF: &str = "voice.quieter_shares";
const ON: &str = "on";
const OFF: &str = "off";

impl ClientHandle {
    /// Whether what others share gets quieter while people talk, on this device (on until
    /// you change it).
    pub fn quieter_shares(&self) -> bool {
        chosen(&self.shared)
    }

    /// Have what others share get quieter while people talk, or stay as it is: kept on this
    /// device, and applied at once to a call that is up.
    /// [`ClientEvent::QuieterSharesChanged`] follows.
    pub fn set_quieter_shares(&self, on: bool) {
        let sh = &self.shared;
        sh.calls.set_quieter_shares(on);
        if let Err(e) = sh.cache.queue_pref(PREF, if on { ON } else { OFF }) {
            tracing::warn!(error = %e, "couldn't keep the choice to turn shares down while people talk");
        }
        // A call that is up applies it when it hears this.
        let _ = sh.events.send(ClientEvent::QuieterSharesChanged);
    }
}

/// Your choice, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared) -> bool {
    if let Some(on) = sh.calls.quieter_shares() {
        return on;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    // On unless turned off, whatever else a newer app may have written.
    let on = stored.as_deref() != Some(OFF);
    sh.calls.remember_quieter_shares(on);
    on
}
