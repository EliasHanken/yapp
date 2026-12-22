//! Quick capture's settings on this device (docs/plans/2026-12-22-quick-capture.md).

use serde::{Deserialize, Serialize};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "quick_capture";

/// This device's quick capture settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickCapturePrefs {
    /// The system was asked to let YAPP see the screen: its prompt comes only once, so
    /// from then on the way there is its settings.
    pub asked: bool,
    /// The shortcut works anywhere on the computer. Off until turned on: it's taken from
    /// every other app.
    pub shortcut: bool,
    /// Its keys, as the app writes combinations; `None` for the ones it suggests.
    pub keys: Option<String>,
    /// The shortcut was offered after a first capture: once is enough.
    pub offered: bool,
}

impl QuickCapturePrefs {
    /// As stored: what a newer or older build didn't write takes its default, and
    /// anything unreadable is the defaults.
    fn parse(stored: Option<&str>) -> QuickCapturePrefs {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// This device's quick capture settings (the defaults until changed).
    pub fn quick_capture_prefs(&self) -> QuickCapturePrefs {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        QuickCapturePrefs::parse(stored.as_deref())
    }

    /// Keep this device's quick capture settings.
    pub async fn set_quick_capture_prefs(
        &self,
        prefs: &QuickCapturePrefs,
    ) -> Result<(), ClientError> {
        let json = serde_json::to_string(prefs).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.set_pref(KEY, &json).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_was_asked_until_it_was_and_garbage_is_the_defaults() {
        assert!(!QuickCapturePrefs::parse(None).asked);
        assert!(!QuickCapturePrefs::parse(Some("[1]")).asked);
        assert!(!QuickCapturePrefs::parse(Some(r#"{"later":1}"#)).asked);
        let prefs = QuickCapturePrefs {
            asked: true,
            keys: Some("ctrl-shift-x".into()),
            ..QuickCapturePrefs::default()
        };
        assert!(!prefs.shortcut, "off until turned on");
        let json = serde_json::to_string(&prefs).unwrap();
        assert_eq!(QuickCapturePrefs::parse(Some(&json)), prefs);
    }
}
