//! How loud you usually are at each microphone, so a call knows from its first word how
//! much to turn you up, and who is further away than you. The engine learns it while you
//! talk ([`super::CallEvent::VoiceLevel`]); here it's kept, on this device alone.
//!
//! It's one whole number for each microphone: a loudness, and nothing of your voice.

use serde::{Deserialize, Serialize};

use super::NoiseSuppression;
use super::devices;
use crate::client::ClientHandle;
use crate::engine::Shared;
use crate::error::ClientError;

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

impl VoiceSetup {
    /// The same at another microphone than the one in use: how loud you are there isn't
    /// known.
    pub fn at_another(self) -> Self {
        VoiceSetup {
            level: None,
            ..self
        }
    }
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
        of(&self.shared, microphone(&self.shared).as_deref())
    }

    /// What "Test my mic" learned at `microphone`, by the name the system gives it. A
    /// call's is kept by itself; a voice message goes by it and teaches nothing.
    pub fn learned_voice_level(&self, microphone: &str, level: VoiceLevel) {
        learned(&self.shared, microphone, Some(level));
    }
}

/// The name of the microphone in use. `None` for a system default the engine can't name
/// (LiveKit's on Windows): nothing is kept for it, as it may be another one each time.
pub(super) fn microphone(sh: &Shared) -> Option<String> {
    let devices = devices::audio_devices(sh);
    let name = devices.microphone().map(|d| d.name.clone());
    name.filter(|name| !name.is_empty())
}

/// The level kept for `microphone`.
pub(super) fn of(sh: &Shared, microphone: Option<&str>) -> Option<VoiceLevel> {
    if let Err(e) = read(sh) {
        tracing::warn!(error = %e, "couldn't read how loud you are at each microphone");
    }
    let kept = sh.calls.voice_levels()?;
    let found = kept.iter().find(|(name, _)| Some(&**name) == microphone);
    found.map(|(_, level)| *level)
}

/// Keep `level` for `microphone`, or nothing for it. Not if those kept can't be read: that
/// would lose the others.
pub(super) fn learned(sh: &Shared, microphone: &str, level: Option<VoiceLevel>) {
    if microphone.is_empty() {
        return;
    }
    let kept = read(sh).and_then(|()| {
        let changed = sh.calls.change_voice_levels(|kept| {
            if !keep(kept, microphone, level) {
                return Ok(());
            }
            let json = serde_json::to_string(kept).map_err(|e| ClientError::Corrupt(e.to_string()));
            sh.cache.queue_pref(PREF, &json?)
        });
        changed.unwrap_or(Ok(()))
    });
    if let Err(e) = kept {
        tracing::warn!(error = %e, "couldn't keep how loud you are at this microphone");
    }
}

/// Whether that changed anything.
fn keep(kept: &mut Vec<(String, VoiceLevel)>, microphone: &str, level: Option<VoiceLevel>) -> bool {
    let before = kept.clone();
    kept.retain(|(name, _)| name != microphone);
    if let Some(level) = level {
        kept.insert(0, (microphone.to_owned(), level));
        kept.truncate(MOST);
    }
    *kept != before
}

/// Reads those kept from an earlier run, once. Damaged is none: they're learned again.
fn read(sh: &Shared) -> Result<(), ClientError> {
    if sh.calls.voice_levels().is_none() {
        let stored = sh.cache.pref(PREF)?;
        let read = stored.and_then(|json| serde_json::from_str(&json).ok());
        sh.calls.remember_voice_levels(read.unwrap_or_default());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_microphones_latest_level_counts_and_the_oldest_go() {
        let mut kept = Vec::new();
        for n in 0..MOST {
            keep(&mut kept, &format!("mic {n}"), Some(VoiceLevel::new(-20)));
        }
        keep(&mut kept, "mic 0", Some(VoiceLevel::new(-31)));
        assert_eq!(kept.len(), MOST);
        assert_eq!(kept[0], ("mic 0".to_owned(), VoiceLevel::new(-31)));
        keep(&mut kept, "another", Some(VoiceLevel::new(-20)));
        assert_eq!(kept.len(), MOST);
        assert!(!kept.iter().any(|(name, _)| name == "mic 1"), "the oldest");
        assert!(
            !keep(&mut kept, "another", Some(VoiceLevel::new(-20))),
            "no news"
        );
        assert!(keep(&mut kept, "another", None));
        assert!(!kept.iter().any(|(name, _)| name == "another"), "forgotten");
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
