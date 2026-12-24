//! How loud your microphone must be before others hear you: decided automatically, or
//! from a line you set, below which you send silence. Kept per device, like the
//! microphone you pick, and applied at once to a call that is up
//! ([`crate::call::CallControls::silent_below`]). How the engine decides by itself is
//! its own (`yapp-media-livekit`'s `noise::near`).

use serde::{Deserialize, Serialize};

use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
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

    /// Your own line, where one may have been set but can't be read: nobody who set one is
    /// heard under it without having chosen that, and Settings shows it.
    fn unknown() -> Self {
        InputSensitivity {
            automatic: false,
            ..InputSensitivity::default()
        }
    }

    /// The setting as stored. Automatic only if it says so: what can't be read of it is as
    /// in [`InputSensitivity::unknown`], and a threshold out of range is brought into it.
    fn parse(json: &str) -> Self {
        let read: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let automatic = read["automatic"].as_bool();
        let threshold = read["threshold_db"].as_f64();
        if automatic.is_none() || threshold.is_none() {
            tracing::warn!(pref = KEY, "the input sensitivity kept isn't all readable");
        }
        let unknown = InputSensitivity::unknown();
        let (least, most) = (f64::from(THRESHOLD_MIN_DB), f64::from(THRESHOLD_MAX_DB));
        InputSensitivity {
            automatic: automatic.unwrap_or(unknown.automatic),
            threshold_db: threshold.map_or(unknown.threshold_db, |db| {
                db.ceil().clamp(least, most) as i8
            }),
        }
    }

    /// As kept on this device; automatic only if nothing is.
    fn load(cache: &Cache) -> Result<Self, ClientError> {
        let stored = cache.pref(KEY)?;
        Ok(stored.map_or_else(InputSensitivity::default, |json| {
            InputSensitivity::parse(&json)
        }))
    }

    async fn save(self, cache: &Cache) -> Result<(), ClientError> {
        let json = serde_json::to_string(&self).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        cache.set_pref(KEY, &json).await
    }
}

/// Your choice, as set this run or kept from an earlier one. If it can't be read, that's
/// tried again the next time, and until then it's [`InputSensitivity::unknown`].
pub(crate) fn chosen(sh: &Shared) -> InputSensitivity {
    if let Some(chosen) = sh.calls.sensitivity() {
        return chosen;
    }
    match InputSensitivity::load(&sh.cache) {
        Ok(read) => sh.calls.remember_sensitivity(read),
        Err(e) => {
            tracing::warn!(error = %e, "couldn't read the input sensitivity");
            InputSensitivity::unknown()
        }
    }
}

impl ClientHandle {
    /// This device's input sensitivity (automatic until changed).
    pub fn input_sensitivity(&self) -> InputSensitivity {
        chosen(&self.shared)
    }

    /// Kept on this device, and applied at once to a call that is up, also if it couldn't
    /// be kept: it then holds until the app closes.
    /// [`ClientEvent::InputSensitivityChanged`] follows.
    pub async fn set_input_sensitivity(
        &self,
        sensitivity: InputSensitivity,
    ) -> Result<(), ClientError> {
        self.shared.calls.set_sensitivity(sensitivity);
        let _ = (self.shared.events).send(ClientEvent::InputSensitivityChanged);
        sensitivity.save(&self.shared.cache).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not silently looser than what may have been there.
    #[test]
    fn what_cant_be_read_is_a_line_and_not_automatic() {
        let line = |automatic, threshold_db| InputSensitivity {
            automatic,
            threshold_db,
        };
        for (stored, read) in [
            ("not json", line(false, -45)),
            ("{}", line(false, -45)),
            (r#"{"automatic":false}"#, line(false, -45)),
            (r#"{"automatic":"no","threshold_db":-30}"#, line(false, -30)),
            (
                r#"{"automatic":false,"threshold_db":-30.5}"#,
                line(false, -30),
            ),
            (r#"{"automatic":false,"threshold_db":900}"#, line(false, 0)),
            (r#"{"automatic":true}"#, line(true, -45)),
            (
                r#"{"automatic":true,"threshold_db":-30,"new":1}"#,
                line(true, -30),
            ),
        ] {
            assert_eq!(InputSensitivity::parse(stored), read, "{stored}");
        }
    }

    #[test]
    fn the_threshold_stays_in_range() {
        let s = InputSensitivity::default();
        assert_eq!(s.with_threshold(-80).threshold_db, THRESHOLD_MIN_DB);
        assert_eq!(s.with_threshold(6).threshold_db, THRESHOLD_MAX_DB);
        assert_eq!(s.with_threshold(-38).threshold_db, -38);
        assert_eq!(
            InputSensitivity::parse(r#"{"automatic":false,"threshold_db":-100}"#).threshold_db,
            THRESHOLD_MIN_DB,
            "a stored one too"
        );
    }

    #[tokio::test]
    async fn it_is_kept_on_this_device() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let cache = Cache::open(&dir.path().join("cache.db")).expect("a cache");
        assert_eq!(
            InputSensitivity::load(&cache).expect("read"),
            InputSensitivity::default()
        );

        let manual = InputSensitivity {
            automatic: false,
            threshold_db: -38,
        };
        manual.save(&cache).await.expect("saved");
        assert_eq!(InputSensitivity::load(&cache).expect("read"), manual);

        let back = InputSensitivity {
            automatic: true,
            ..manual
        };
        back.save(&cache).await.expect("saved");
        assert_eq!(
            InputSensitivity::load(&cache).expect("read"),
            back,
            "the threshold is kept while automatic"
        );
    }

    #[test]
    fn a_store_that_cant_be_read_isnt_one_with_nothing_in_it() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let path = dir.path().join("cache.db");
        let cache = Cache::open(&path).expect("a cache");
        let store = rusqlite::Connection::open(&path).expect("the same");
        (store.execute_batch("ALTER TABLE prefs RENAME TO gone")).expect("gone");
        assert!(InputSensitivity::load(&cache).is_err());
    }
}
