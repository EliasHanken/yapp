//! Noise suppression (M2a slice 10): how much of the noise around you your microphone
//! sends. A preset, kept per device like the device picks, applied to a call in
//! progress without reconnecting. The engine decides what that means on its media stack
//! and says what actually runs ([`super::CallEvent::NoiseSuppression`]): a headset or a
//! machine that can't run [`NoiseSuppression::Strong`] gets a lighter one instead.

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// How much noise is taken out of what your microphone sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum NoiseSuppression {
    /// None: for music or an instrument. Echo cancellation and gain control stay on.
    Off,
    /// The media stack's own suppressor: light, steady noise such as a fan.
    Standard,
    /// A neural network suppressor: also typing, clicks and street noise (voices in the
    /// room only partly).
    #[default]
    Strong,
}

/// The preference that keeps the choice.
const PREF: &str = "voice.noise_suppression";

impl NoiseSuppression {
    fn name(self) -> &'static str {
        match self {
            NoiseSuppression::Off => "off",
            NoiseSuppression::Standard => "standard",
            NoiseSuppression::Strong => "strong",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::Off, Self::Standard, Self::Strong]
            .into_iter()
            .find(|n| n.name() == name)
    }
}

impl ClientHandle {
    /// Your noise suppression choice on this device ([`NoiseSuppression::Strong`] until
    /// you change it).
    pub fn noise_suppression(&self) -> NoiseSuppression {
        chosen(&self.shared)
    }

    /// Choose noise suppression: kept on this device, and applied at once to a call that
    /// is up, without reconnecting. [`ClientEvent::NoiseSuppressionChanged`] follows.
    pub fn set_noise_suppression(&self, choice: NoiseSuppression) {
        let sh = &self.shared;
        sh.calls.set_noise_choice(choice);
        if let Err(e) = sh.cache.queue_pref(PREF, choice.name()) {
            tracing::warn!(error = %e, "couldn't keep the noise suppression choice");
        }
        // A call that is up applies it when it hears this.
        let _ = sh.events.send(ClientEvent::NoiseSuppressionChanged);
    }

    /// What suppresses noise in your call now, `None` outside one (or until the engine
    /// says). It can differ from [`Self::noise_suppression`]: Strong falls back to
    /// Standard on a headset that captures at a low rate (Bluetooth in call mode) or on
    /// a machine too slow for it. Changes come with
    /// [`ClientEvent::NoiseSuppressionChanged`].
    pub fn noise_suppression_active(&self) -> Option<NoiseSuppression> {
        self.shared.calls.noise_active()
    }
}

/// Your choice, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared) -> NoiseSuppression {
    if let Some(choice) = sh.calls.noise_choice() {
        return choice;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    let choice = match stored.as_deref().map(NoiseSuppression::from_name) {
        Some(Some(choice)) => choice,
        Some(None) => {
            // Written by a newer app: the default until chosen again.
            tracing::warn!(
                pref = PREF,
                "ignoring an unreadable noise suppression choice"
            );
            NoiseSuppression::default()
        }
        None => NoiseSuppression::default(),
    };
    sh.calls.remember_noise_choice(choice);
    choice
}

/// Note what the engine says runs now (`None`: no call), and say so if that's news.
pub(crate) fn set_active(sh: &Shared, active: Option<NoiseSuppression>) {
    if sh.calls.set_noise_active(active) {
        let _ = sh.events.send(ClientEvent::NoiseSuppressionChanged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_preset_is_kept_under_a_name_it_is_read_back_from() {
        for preset in [
            NoiseSuppression::Off,
            NoiseSuppression::Standard,
            NoiseSuppression::Strong,
        ] {
            assert_eq!(NoiseSuppression::from_name(preset.name()), Some(preset));
        }
        assert_eq!(NoiseSuppression::from_name("studio"), None);
    }
}
