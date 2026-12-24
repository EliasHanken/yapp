//! How loud you usually are at each microphone, so a call knows from its first word how
//! much to turn you up, and who is further away than you. The engine learns it while you
//! talk ([`super::CallEvent::VoiceLevel`]); here it's kept, on this device alone.
//!
//! It's one whole number for each microphone: a loudness, and nothing of your voice.

use serde::{Deserialize, Serialize};

use super::NoiseSuppression;
use super::devices::{self, AudioDevices};
use crate::client::ClientHandle;
use crate::engine::Shared;

/// The preference that keeps them: `(microphone's name, level)` as JSON, the latest
/// learned first.
const PREF: &str = "voice.levels";
/// How many microphones are remembered.
const MOST: usize = 16;

/// How loud someone usually talks into a microphone, in whole dBFS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "i8", into = "i8")]
pub struct VoiceLevel(i8);

impl VoiceLevel {
    /// The quietest and loudest there are: a voice outside them isn't one.
    const RANGE: std::ops::RangeInclusive<i8> = -60..=0;

    /// `db` dBFS, brought into range.
    pub fn new(db: i8) -> Self {
        VoiceLevel(db.clamp(*Self::RANGE.start(), *Self::RANGE.end()))
    }

    pub fn db(self) -> i8 {
        self.0
    }
}

impl From<i8> for VoiceLevel {
    fn from(db: i8) -> Self {
        VoiceLevel::new(db)
    }
}

impl From<VoiceLevel> for i8 {
    fn from(level: VoiceLevel) -> i8 {
        level.0
    }
}

/// How what your microphone hears is treated where there's no call: "Test my mic" and
/// voice messages, which do as a call does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VoiceSetup {
    pub noise_suppression: NoiseSuppression,
    /// As [`super::CallControls::silent_below`].
    pub silent_below: Option<i8>,
    /// How loud you usually are at the microphone, if known.
    pub level: Option<VoiceLevel>,
}

impl From<NoiseSuppression> for VoiceSetup {
    fn from(noise_suppression: NoiseSuppression) -> Self {
        VoiceSetup {
            noise_suppression,
            ..VoiceSetup::default()
        }
    }
}

impl ClientHandle {
    /// How your microphone is treated now, for what isn't a call.
    pub fn voice_setup(&self) -> VoiceSetup {
        VoiceSetup {
            noise_suppression: self.noise_suppression(),
            silent_below: self.input_sensitivity().line(),
            level: self.voice_level(),
        }
    }

    /// How loud you usually are at the microphone in use, if that was learned yet.
    pub fn voice_level(&self) -> Option<VoiceLevel> {
        of(&self.shared, &microphone(&self.shared))
    }

    /// What "Test my mic" or a voice message learned at the microphone in use. A call's
    /// is kept by itself.
    pub fn learned_voice_level(&self, level: VoiceLevel) {
        learned(&self.shared, &microphone(&self.shared), level);
    }
}

/// The name of the microphone in use; empty where that's a system default we can't name.
pub(super) fn microphone(sh: &Shared) -> String {
    name(&devices::audio_devices(sh))
}

fn name(devices: &AudioDevices) -> String {
    (devices.microphone())
        .map(|d| d.name.clone())
        .unwrap_or_default()
}

/// The level kept for `microphone`.
pub(super) fn of(sh: &Shared, microphone: &str) -> Option<VoiceLevel> {
    let kept = kept(sh);
    let found = kept.iter().find(|(name, _)| name == microphone);
    found.map(|(_, level)| *level)
}

/// Keep `level` for `microphone`.
pub(super) fn learned(sh: &Shared, microphone: &str, level: VoiceLevel) {
    let mut kept = kept(sh);
    if kept.first() == Some(&(microphone.to_owned(), level)) {
        return;
    }
    keep(&mut kept, microphone, level);
    let stored = serde_json::to_string(&kept).map_err(|e| e.to_string());
    let queued = stored.and_then(|json| {
        (sh.cache.queue_pref(PREF, &json)).map_err(|e| e.to_string())?;
        sh.calls.set_voice_levels(kept);
        Ok(())
    });
    if let Err(e) = queued {
        tracing::warn!(error = %e, "couldn't keep how loud you are at this microphone");
    }
}

fn keep(kept: &mut Vec<(String, VoiceLevel)>, microphone: &str, level: VoiceLevel) {
    kept.retain(|(name, _)| name != microphone);
    kept.insert(0, (microphone.to_owned(), level));
    kept.truncate(MOST);
}

/// As learned this run, or kept from an earlier one. Unreadable is none: they're learned
/// again.
fn kept(sh: &Shared) -> Vec<(String, VoiceLevel)> {
    sh.calls.voice_levels().unwrap_or_else(|| {
        let stored = sh.cache.pref(PREF).ok().flatten();
        let read = stored.and_then(|json| serde_json::from_str(&json).ok());
        read.unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_microphones_latest_level_counts_and_the_oldest_go() {
        let mut kept = Vec::new();
        for n in 0..MOST {
            keep(&mut kept, &format!("mic {n}"), VoiceLevel::new(-20));
        }
        keep(&mut kept, "mic 0", VoiceLevel::new(-31));
        assert_eq!(kept.len(), MOST);
        assert_eq!(kept[0], ("mic 0".to_owned(), VoiceLevel::new(-31)));
        keep(&mut kept, "another", VoiceLevel::new(-20));
        assert_eq!(kept.len(), MOST);
        assert!(!kept.iter().any(|(name, _)| name == "mic 1"), "the oldest");
    }

    #[test]
    fn a_level_is_one_whole_number_within_range() {
        let kept = vec![("Desk".to_owned(), VoiceLevel::new(-24))];
        let json = serde_json::to_string(&kept).expect("JSON");
        assert_eq!(json, r#"[["Desk",-24]]"#);
        let read: Vec<(String, VoiceLevel)> =
            serde_json::from_str(r#"[["Desk",-120],["Other",9]]"#).expect("read");
        assert_eq!(read[0].1, VoiceLevel::new(-60));
        assert_eq!(read[1].1, VoiceLevel::new(0));
    }
}
