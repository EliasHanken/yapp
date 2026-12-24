//! How loud your microphone must be before others hear you: decided automatically, or
//! from a line you set, below which you send silence. Kept per device, like the
//! microphone you pick, and applied at once to a call that is up
//! ([`crate::call::CallControls::silent_below`]). How the engine decides by itself is
//! its own (`yapp-media-livekit`'s `noise::near`).
//!
//! Up to 0.0.5 the line was set on a meter that showed you turned up, and calls didn't
//! keep to it. On today's scale it may be so high that nobody hears you, so it isn't taken
//! over: you're on Automatic, and Settings says why
//! ([`ClientHandle::your_line_was_dropped`]).

use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

const KEY: &str = "voice.silent_below";
/// Where it was up to 0.0.5. Never written: an older version may still run.
const OLD_KEY: &str = "voice.input_sensitivity";

/// The quietest threshold that can be set, in dBFS: near the noise floor of a quiet
/// room on a laptop microphone.
pub const THRESHOLD_MIN_DB: i8 = -60;
/// The loudest: full scale.
pub const THRESHOLD_MAX_DB: i8 = 0;

/// When the microphone counts as you speaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

/// The setting as it's kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Chosen {
    sensitivity: InputSensitivity,
    /// You had a line on the scale of before, and haven't set anything since.
    line_dropped: bool,
}

impl Chosen {
    pub(crate) fn line(self) -> Option<i8> {
        self.sensitivity.line()
    }

    /// As stored. Automatic only if it says so: what can't be read of it is as in
    /// [`InputSensitivity::unknown`], and a threshold out of range is brought into it.
    fn parse(json: &str) -> Self {
        let read: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let automatic = read["automatic"].as_bool();
        let threshold = read["threshold_db"].as_f64();
        if automatic.is_none() || threshold.is_none() {
            tracing::warn!(pref = KEY, "the input sensitivity kept isn't all readable");
        }
        let unknown = InputSensitivity::unknown();
        let (least, most) = (f64::from(THRESHOLD_MIN_DB), f64::from(THRESHOLD_MAX_DB));
        let threshold = threshold.map(|db| db.ceil().clamp(least, most) as i8);
        Chosen {
            sensitivity: InputSensitivity {
                automatic: automatic.unwrap_or(unknown.automatic),
                threshold_db: threshold.unwrap_or(unknown.threshold_db),
            },
            line_dropped: false,
        }
    }

    /// From what a version up to 0.0.5 stored.
    pub(crate) fn from_before(json: &str) -> Self {
        let read: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        Chosen {
            line_dropped: read["automatic"] != true,
            ..Chosen::default()
        }
    }

    /// As kept on this device; automatic if nothing is.
    fn load(cache: &Cache) -> Result<Self, ClientError> {
        if let Some(json) = cache.pref(KEY)? {
            return Ok(Chosen::parse(&json));
        }
        let before = cache.pref(OLD_KEY)?;
        Ok(before.map_or_else(Chosen::default, |json| Chosen::from_before(&json)))
    }

    fn stored(self) -> String {
        serde_json::json!({
            "automatic": self.sensitivity.automatic,
            "threshold_db": self.sensitivity.threshold_db,
        })
        .to_string()
    }
}

/// Your choice, as set this run or kept from an earlier one. If it can't be read, that's
/// tried again the next time, and until then it's [`InputSensitivity::unknown`].
pub(crate) fn chosen(sh: &Shared) -> Chosen {
    if let Some(chosen) = sh.calls.sensitivity() {
        return chosen;
    }
    match Chosen::load(&sh.cache) {
        Ok(read) => sh.calls.remember_sensitivity(read),
        Err(e) => {
            if sh.calls.sensitivity_is_unreadable() {
                tracing::warn!(error = %e, "couldn't read the input sensitivity; trying again");
            }
            Chosen {
                sensitivity: InputSensitivity::unknown(),
                line_dropped: false,
            }
        }
    }
}

impl ClientHandle {
    /// This device's input sensitivity (automatic until changed).
    pub fn input_sensitivity(&self) -> InputSensitivity {
        chosen(&self.shared).sensitivity
    }

    /// Whether you had a line of your own that was set on the scale of before 0.0.6, and is
    /// no longer kept to. No longer so once you set anything.
    pub fn your_line_was_dropped(&self) -> bool {
        chosen(&self.shared).line_dropped
    }

    /// Kept on this device, and applied at once to a call that is up, also if it couldn't
    /// be kept: it then holds until the app closes.
    /// [`ClientEvent::InputSensitivityChanged`] follows.
    pub async fn set_input_sensitivity(
        &self,
        sensitivity: InputSensitivity,
    ) -> Result<(), ClientError> {
        let chosen = Chosen {
            sensitivity,
            line_dropped: false,
        };
        self.shared.calls.set_sensitivity(chosen);
        let _ = (self.shared.events).send(ClientEvent::InputSensitivityChanged);
        self.shared.cache.set_pref(KEY, &chosen.stored()).await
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
            assert_eq!(Chosen::parse(stored).sensitivity, read, "{stored}");
        }
    }

    #[test]
    fn the_threshold_stays_in_range() {
        let s = InputSensitivity::default();
        assert_eq!(s.with_threshold(-80).threshold_db, THRESHOLD_MIN_DB);
        assert_eq!(s.with_threshold(6).threshold_db, THRESHOLD_MAX_DB);
        assert_eq!(s.with_threshold(-38).threshold_db, -38);
        assert_eq!(
            Chosen::parse(r#"{"automatic":false,"threshold_db":-100}"#).line(),
            Some(THRESHOLD_MIN_DB),
            "a stored one too"
        );
    }

    #[tokio::test]
    async fn it_is_kept_on_this_device_and_a_line_of_before_isnt() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let cache = Cache::open(&dir.path().join("cache.db")).expect("a cache");
        let load = || Chosen::load(&cache).expect("read");
        assert_eq!(load(), Chosen::default());
        assert_eq!(load().line(), None, "automatic");

        let dropped = Chosen {
            line_dropped: true,
            ..Chosen::default()
        };
        for (before, now) in [
            (
                r#"{"automatic":true,"threshold_db":-20}"#,
                Chosen::default(),
            ),
            (r#"{"automatic":false,"threshold_db":-20}"#, dropped),
            ("not json", dropped),
        ] {
            cache.set_pref(OLD_KEY, before).await.expect("saved");
            assert_eq!(load(), now, "{before}");
        }

        for automatic in [false, true] {
            let set = Chosen {
                sensitivity: InputSensitivity {
                    automatic,
                    threshold_db: -38,
                },
                line_dropped: false,
            };
            cache.set_pref(KEY, &set.stored()).await.expect("saved");
            assert_eq!(load(), set, "the threshold is kept while automatic");
        }
    }

    #[test]
    fn a_store_that_cant_be_read_isnt_one_with_nothing_in_it() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let path = dir.path().join("cache.db");
        let cache = Cache::open(&path).expect("a cache");
        let store = rusqlite::Connection::open(&path).expect("the same");
        (store.execute_batch("ALTER TABLE prefs RENAME TO gone")).expect("gone");
        assert!(Chosen::load(&cache).is_err());
    }
}
