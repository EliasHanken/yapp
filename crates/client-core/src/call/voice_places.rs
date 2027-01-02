//! Voices from where people are on your screen: whoever is on the left is heard a little from
//! the left (#1160). On your side only, off until you turn it on, and kept per device like the
//! speakers.
//!
//! Only on headphones, by what the system says of the output in use ([`PlaysOn`]): through
//! speakers the two sides mix in the room anyway, and not known counts as speakers. Everyone is in
//! the middle then, also once the output changes in a call. How it is done is the engine's
//! ([`super::CallControls::voice_places`]).

use super::devices::{PlaysOn, audio_devices};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// The preference that keeps the choice.
const PREF: &str = "voice.places";
const ON: &str = "on";
const OFF: &str = "off";

impl ClientHandle {
    /// Whether voices come from where people are on your screen while you're on headphones (off
    /// until you turn it on). Whether you are: [`super::AudioDevices::plays_on`].
    pub fn voice_places(&self) -> bool {
        chosen(&self.shared)
    }

    /// Hear people from where they are on your screen, or all in the middle: kept on this device,
    /// and applied at once to a call that is up. [`ClientEvent::VoicePlacesChanged`] follows.
    pub fn set_voice_places(&self, on: bool) {
        let sh = &self.shared;
        sh.calls.set_voice_places(on);
        if let Err(e) = sh.cache.queue_pref(PREF, if on { ON } else { OFF }) {
            tracing::warn!(error = %e, "couldn't keep the choice of where voices come from");
        }
        // A call that is up applies it when it hears this.
        let _ = sh.events.send(ClientEvent::VoicePlacesChanged);
    }
}

/// Whether voices come from their places now.
pub(crate) fn used(sh: &Shared) -> bool {
    chosen(sh) && audio_devices(sh).plays_on() == PlaysOn::Headphones
}

/// Your choice, as set this run or kept from an earlier one.
fn chosen(sh: &Shared) -> bool {
    if let Some(on) = sh.calls.voice_places() {
        return on;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    // Off unless turned on, whatever else a newer app may have written.
    let on = stored.as_deref() == Some(ON);
    sh.calls.remember_voice_places(on);
    on
}
