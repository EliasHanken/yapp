//! Everyone equally loud: whether each person in your call is evened out as you hear
//! them, so nobody whispers while someone else shouts. On your side only, kept per
//! device like the speakers, and applied to a call in progress. How it is done is the
//! engine's ([`super::CallControls::even_voices`]).

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// The preference that keeps the choice.
const PREF: &str = "voice.even_voices";
const ON: &str = "on";
const OFF: &str = "off";

impl ClientHandle {
    /// Whether everyone in your calls is made equally loud on this device (on until you
    /// change it).
    pub fn even_voices(&self) -> bool {
        chosen(&self.shared)
    }

    /// Make everyone in your calls equally loud, or hear them as they come: kept on this
    /// device, and applied at once to a call that is up.
    /// [`ClientEvent::EvenVoicesChanged`] follows.
    pub fn set_even_voices(&self, on: bool) {
        let sh = &self.shared;
        sh.calls.set_even_voices(on);
        if let Err(e) = sh.cache.queue_pref(PREF, if on { ON } else { OFF }) {
            tracing::warn!(error = %e, "couldn't keep the choice to even voices out");
        }
        // A call that is up applies it when it hears this.
        let _ = sh.events.send(ClientEvent::EvenVoicesChanged);
    }
}

/// Your choice, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared) -> bool {
    if let Some(on) = sh.calls.even_voices() {
        return on;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    // On unless turned off, whatever else a newer app may have written.
    let on = stored.as_deref() != Some(OFF);
    sh.calls.remember_even_voices(on);
    on
}
