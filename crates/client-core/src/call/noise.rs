//! Noise suppression (M2a slice 10): how much of the noise around you your microphone
//! sends. A preset, kept per device like the device picks, applied to a call in
//! progress without reconnecting. The engine decides what that means on its media stack
//! and says what actually runs ([`super::CallEvent::NoiseSuppression`]): a headset or a
//! machine that can't run [`NoiseSuppression::Strong`] gets a lighter one instead, and
//! the app hears why ([`NoiseFallback`]).

use std::time::Duration;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// How much noise is taken out of what your microphone sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum NoiseSuppression {
    /// None: for music or an instrument. Echo cancellation and the steady volume stay on.
    Off,
    /// The media stack's own suppressor: light, steady noise such as a fan.
    Standard,
    /// A neural network suppressor: also typing, clicks and street noise. Voices in the
    /// room, further off than you, are turned down too.
    #[default]
    Strong,
}

/// What suppresses noise in your call, and why it's lighter than your choice if it is:
/// read together ([`ClientHandle::noise_suppression_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoiseSuppressionState {
    pub running: NoiseSuppression,
    /// `None` while your choice runs.
    pub fallback: Option<NoiseFallback>,
}

/// Why a call runs a lighter noise suppressor than the one chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoiseFallback {
    /// This computer couldn't keep up with [`NoiseSuppression::Strong`] (too many of its
    /// frames came back late). The engine tries it again after a while, by itself.
    TooSlow,
    /// The microphone records below 48 kHz, which Strong's model needs: a Bluetooth
    /// headset in call mode, for one.
    LowRateMicrophone,
    /// It can't run here: its model didn't load, the microphone's format can't be
    /// processed, or it failed.
    Unavailable,
}

/// The preference that keeps the choice.
const PREF: &str = "voice.noise_suppression";

impl NoiseSuppression {
    /// About how much this preset adds to the delay from your mouth to others' ears, over
    /// [`NoiseSuppression::Off`]: measured, not estimated (Fast voice slice 4,
    /// docs/benchmarks/voice.md; the media engine's tests check these against its
    /// chains). Off itself still has echo cancellation, about 5 ms.
    pub fn added_delay(self) -> Duration {
        match self {
            NoiseSuppression::Off => Duration::ZERO,
            NoiseSuppression::Standard => Duration::from_millis(6),
            NoiseSuppression::Strong => Duration::from_millis(30),
        }
    }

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

    /// What suppresses noise in your call now, and why it's lighter than you chose if
    /// it is, so the app can say "Strong couldn't keep up, using Standard". `None`
    /// outside a call (or until the engine says). Strong falls back to Standard on a
    /// headset that captures at a low rate (Bluetooth in call mode) or on a machine too
    /// slow for it. Changes come with [`ClientEvent::NoiseSuppressionChanged`].
    pub fn noise_suppression_state(&self) -> Option<NoiseSuppressionState> {
        self.shared.calls.noise_state()
    }

    /// What suppresses noise in your call now ([`Self::noise_suppression_state`]'s
    /// `running`).
    pub fn noise_suppression_active(&self) -> Option<NoiseSuppression> {
        self.noise_suppression_state().map(|s| s.running)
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

/// Note what the engine says runs now (`None`: no call) and why, if it fell back; say so
/// if that's news.
pub(crate) fn set_active(sh: &Shared, state: Option<NoiseSuppressionState>) {
    if sh.calls.set_noise_state(state) {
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
