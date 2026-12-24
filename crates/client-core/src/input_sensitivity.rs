//! How loud your microphone must be before others hear you: decided automatically, or
//! from a line you set, below which you send silence. Kept per device, like the
//! microphone you pick, and applied at once to a call that is up
//! ([`crate::call::CallControls::silent_below`]). How the engine decides by itself is
//! its own (`yapp-media-livekit`'s `noise::near`).

use serde::{Deserialize, Serialize};

use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle};
use crate::error::ClientError;

const KEY: &str = "voice.input_sensitivity";

/// The quietest threshold that can be set, in dBFS: near the noise floor of a quiet
/// room on a laptop microphone.
pub const THRESHOLD_MIN_DB: i8 = -60;
/// The loudest: full scale.
pub const THRESHOLD_MAX_DB: i8 = 0;

/// When the microphone counts as you speaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSensitivity {
    /// Decided for you. The threshold is kept meanwhile, for when you turn this off.
    pub automatic: bool,
    /// Below this level, in dBFS, you send silence. Whole decibels, from
    /// [`THRESHOLD_MIN_DB`] to [`THRESHOLD_MAX_DB`].
    pub threshold_db: i8,
}

impl Default for InputSensitivity {
    fn default() -> Self {
        InputSensitivity {
            automatic: true,
            threshold_db: -45,
        }
    }
}

impl InputSensitivity {
    /// The same, with the threshold set to `db` (kept within range).
    pub fn with_threshold(self, db: i8) -> Self {
        InputSensitivity {
            threshold_db: db.clamp(THRESHOLD_MIN_DB, THRESHOLD_MAX_DB),
            ..self
        }
    }

    /// The line in use, in dBFS: `None` while it's decided for you.
    pub fn line(self) -> Option<i8> {
        (!self.automatic).then_some(self.threshold_db)
    }

    /// The setting as stored: anything unreadable is the default, and a threshold out
    /// of range is brought into it.
    fn parse(stored: Option<&str>) -> Self {
        let read: InputSensitivity = stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default();
        read.with_threshold(read.threshold_db)
    }

    pub(crate) fn load(cache: &Cache) -> Self {
        let stored = cache.pref(KEY).ok().flatten();
        InputSensitivity::parse(stored.as_deref())
    }

    async fn save(self, cache: &Cache) -> Result<(), ClientError> {
        let json = serde_json::to_string(&self).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        cache.set_pref(KEY, &json).await
    }
}

impl ClientHandle {
    /// This device's input sensitivity (automatic until changed).
    pub fn input_sensitivity(&self) -> InputSensitivity {
        InputSensitivity::load(&self.shared.cache)
    }

    /// Kept on this device, and applied at once to a call that is up.
    /// [`ClientEvent::InputSensitivityChanged`] follows.
    pub async fn set_input_sensitivity(
        &self,
        sensitivity: InputSensitivity,
    ) -> Result<(), ClientError> {
        sensitivity.save(&self.shared.cache).await?;
        let _ = (self.shared.events).send(ClientEvent::InputSensitivityChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_automatic_until_you_change_it() {
        assert_eq!(InputSensitivity::parse(None), InputSensitivity::default());
        assert!(InputSensitivity::default().automatic);
    }

    #[test]
    fn an_unreadable_setting_is_the_default_and_a_missing_field_its_default() {
        assert_eq!(
            InputSensitivity::parse(Some("not json")),
            InputSensitivity::default()
        );
        assert_eq!(
            InputSensitivity::parse(Some(r#"{"automatic":false}"#)),
            InputSensitivity {
                automatic: false,
                threshold_db: -45
            }
        );
    }

    #[test]
    fn the_threshold_stays_in_range() {
        let s = InputSensitivity::default();
        assert_eq!(s.with_threshold(-80).threshold_db, THRESHOLD_MIN_DB);
        assert_eq!(s.with_threshold(6).threshold_db, THRESHOLD_MAX_DB);
        assert_eq!(s.with_threshold(-38).threshold_db, -38);
        assert_eq!(
            InputSensitivity::parse(Some(r#"{"automatic":false,"threshold_db":-100}"#))
                .threshold_db,
            THRESHOLD_MIN_DB,
            "a stored one too"
        );
    }

    #[tokio::test]
    async fn it_is_kept_on_this_device() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let cache = Cache::open(&dir.path().join("cache.db")).expect("a cache");
        assert_eq!(InputSensitivity::load(&cache), InputSensitivity::default());

        let manual = InputSensitivity {
            automatic: false,
            threshold_db: -38,
        };
        manual.save(&cache).await.expect("saved");
        assert_eq!(InputSensitivity::load(&cache), manual);

        let back = InputSensitivity {
            automatic: true,
            ..manual
        };
        back.save(&cache).await.expect("saved");
        assert_eq!(
            InputSensitivity::load(&cache),
            back,
            "the threshold is kept while automatic"
        );
    }
}
