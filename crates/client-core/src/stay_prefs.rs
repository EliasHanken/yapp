//! Whether YAPP stays when its window is closed, on this device: where the app has an icon
//! by the clock to come back from.

use serde::{Deserialize, Serialize};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "stay";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StayPrefs {
    /// Closing the window leaves YAPP running.
    pub on: bool,
    /// It was said, the first time, that YAPP still runs.
    pub said: bool,
}

impl Default for StayPrefs {
    fn default() -> Self {
        StayPrefs {
            on: true,
            said: false,
        }
    }
}

impl StayPrefs {
    /// As stored: what a newer or older build didn't write takes its default, and anything
    /// unreadable is the defaults.
    fn parse(stored: Option<&str>) -> StayPrefs {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// This device's choice (the defaults until changed).
    pub fn stay_prefs(&self) -> StayPrefs {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        StayPrefs::parse(stored.as_deref())
    }

    pub async fn set_stay_prefs(&self, prefs: StayPrefs) -> Result<(), ClientError> {
        let json =
            serde_json::to_string(&prefs).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.set_pref(KEY, &json).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_until_you_say_otherwise() {
        let new = StayPrefs {
            on: true,
            said: false,
        };
        for stored in [None, Some("[1]"), Some("{}"), Some(r#"{"later":1}"#)] {
            assert_eq!(StayPrefs::parse(stored), new, "{stored:?}");
        }
        let off = StayPrefs {
            on: false,
            said: true,
        };
        let json = serde_json::to_string(&off).unwrap();
        assert_eq!(StayPrefs::parse(Some(&json)), off);
    }
}
