//! Which sounds this device plays, and how loud: kept per device, like the speakers.
//! The sounds themselves are the app's; this keeps only the choice.

use serde::{Deserialize, Serialize};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "sounds";

/// Kinds of sound, each of which can be turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundGroup {
    /// A call ringing you or someone you call, and a call that ends unanswered.
    Calls,
    /// Others joining and leaving your call.
    People,
    /// Your own joining, leaving and being moved, mute and deafen.
    Yours,
    /// Mentions and direct messages while the app isn't in front.
    Messages,
}

impl SoundGroup {
    pub const ALL: [SoundGroup; 4] = [
        SoundGroup::Calls,
        SoundGroup::People,
        SoundGroup::Yours,
        SoundGroup::Messages,
    ];
}

/// This device's sound settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundPrefs {
    /// Any sound at all.
    pub on: bool,
    /// 0–100.
    pub volume: u8,
    pub calls: bool,
    pub people: bool,
    pub yours: bool,
    pub messages: bool,
}

impl Default for SoundPrefs {
    fn default() -> Self {
        SoundPrefs {
            on: true,
            volume: 75,
            calls: true,
            people: true,
            yours: true,
            messages: true,
        }
    }
}

impl SoundPrefs {
    /// Whether sounds of `group` play.
    pub fn plays(&self, group: SoundGroup) -> bool {
        self.on
            && match group {
                SoundGroup::Calls => self.calls,
                SoundGroup::People => self.people,
                SoundGroup::Yours => self.yours,
                SoundGroup::Messages => self.messages,
            }
    }

    /// Turn `group` on or off.
    pub fn set(&mut self, group: SoundGroup, on: bool) {
        let flag = match group {
            SoundGroup::Calls => &mut self.calls,
            SoundGroup::People => &mut self.people,
            SoundGroup::Yours => &mut self.yours,
            SoundGroup::Messages => &mut self.messages,
        };
        *flag = on;
    }

    /// The volume as a linear gain. Squared, so equal steps of the setting sound like
    /// roughly equal steps of loudness.
    pub fn gain(&self) -> f32 {
        let v = f32::from(self.volume.min(100)) / 100.0;
        v * v
    }
}

impl SoundPrefs {
    /// The settings as stored: a setting a newer or older build didn't write takes its
    /// default, and anything unreadable is the defaults.
    fn parse(stored: Option<&str>) -> SoundPrefs {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// This device's sound settings (the defaults until changed).
    pub fn sound_prefs(&self) -> SoundPrefs {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        SoundPrefs::parse(stored.as_deref())
    }

    pub async fn set_sound_prefs(&self, prefs: SoundPrefs) -> Result<(), ClientError> {
        let json =
            serde_json::to_string(&prefs).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.set_pref(KEY, &json).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_plays_until_you_say_otherwise() {
        let prefs = SoundPrefs::default();
        assert!(SoundGroup::ALL.iter().all(|g| prefs.plays(*g)));
        assert_eq!(prefs.volume, 75);
    }

    #[test]
    fn sounds_off_silences_every_group_and_a_group_off_only_that_one() {
        let off = SoundPrefs {
            on: false,
            ..SoundPrefs::default()
        };
        assert!(SoundGroup::ALL.iter().all(|g| !off.plays(*g)));
        let mut prefs = SoundPrefs::default();
        prefs.set(SoundGroup::People, false);
        let playing: Vec<_> = SoundGroup::ALL
            .into_iter()
            .filter(|g| prefs.plays(*g))
            .collect();
        assert_eq!(
            playing,
            [SoundGroup::Calls, SoundGroup::Yours, SoundGroup::Messages]
        );
    }

    #[test]
    fn the_volume_curve_is_squared_and_capped() {
        let at = |volume| {
            SoundPrefs {
                volume,
                ..SoundPrefs::default()
            }
            .gain()
        };
        assert_eq!(at(0), 0.0);
        assert_eq!(at(50), 0.25);
        assert_eq!(at(100), 1.0);
        assert_eq!(at(250), 1.0);
    }

    #[test]
    fn stored_settings_fill_gaps_with_defaults_and_survive_garbage() {
        let old = SoundPrefs::parse(Some(r#"{"on":false,"volume":30}"#));
        assert_eq!(
            old,
            SoundPrefs {
                on: false,
                volume: 30,
                ..SoundPrefs::default()
            }
        );
        assert_eq!(SoundPrefs::parse(Some("not json")), SoundPrefs::default());
        assert_eq!(SoundPrefs::parse(None), SoundPrefs::default());
        let prefs = SoundPrefs {
            messages: false,
            volume: 40,
            ..SoundPrefs::default()
        };
        let json = serde_json::to_string(&prefs).unwrap();
        assert_eq!(SoundPrefs::parse(Some(&json)), prefs);
    }
}
