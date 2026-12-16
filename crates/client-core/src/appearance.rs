//! Light or dark: this device's choice, kept per device like the sounds. Following the
//! system is the default.

use serde::{Deserialize, Serialize};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "appearance";

/// How the app looks on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Light or dark as the system is, changing when it does.
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// The choices, in the order they're offered.
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    /// Whether to draw dark, while the system is dark or not (`system_dark`).
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }

    /// The choice as stored: anything unreadable (or from a newer build) follows the
    /// system.
    fn parse(stored: Option<&str>) -> Appearance {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// This device's appearance (following the system until changed).
    pub fn appearance(&self) -> Appearance {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        Appearance::parse(stored.as_deref())
    }

    pub async fn set_appearance(&self, appearance: Appearance) -> Result<(), ClientError> {
        let json =
            serde_json::to_string(&appearance).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.set_pref(KEY, &json).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_follows_the_system_and_the_others_ignore_it() {
        for system_dark in [false, true] {
            assert_eq!(Appearance::System.is_dark(system_dark), system_dark);
            assert!(!Appearance::Light.is_dark(system_dark));
            assert!(Appearance::Dark.is_dark(system_dark));
        }
    }

    #[test]
    fn the_stored_choice_round_trips_and_garbage_follows_the_system() {
        for choice in Appearance::ALL {
            let json = serde_json::to_string(&choice).unwrap();
            assert_eq!(Appearance::parse(Some(&json)), choice);
        }
        assert_eq!(
            serde_json::to_string(&Appearance::Dark).unwrap(),
            r#""dark""#
        );
        assert_eq!(Appearance::parse(Some(r#""sepia""#)), Appearance::System);
        assert_eq!(Appearance::parse(Some("not json")), Appearance::System);
        assert_eq!(Appearance::parse(None), Appearance::System);
    }
}
