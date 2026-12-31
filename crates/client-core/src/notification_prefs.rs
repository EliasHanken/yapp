//! Which system notifications this device shows: kept per device, like the sounds.
//! Deciding when one is due is the app's; this keeps only the choice.

use serde::{Deserialize, Serialize};

use crate::client::ClientHandle;
use crate::error::ClientError;

const KEY: &str = "notifications";

/// This device's notification settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationPrefs {
    /// Any notification at all.
    pub on: bool,
    /// Show what a message says; off shows only who wrote where.
    pub previews: bool,
    /// Calls ringing you.
    pub calls: bool,
    /// When a screen reader says new messages. It's no notification: turning those off
    /// leaves it as it is.
    pub say_messages: SayMessages,
}

/// When a screen reader says what comes to the channel you have open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SayMessages {
    Always,
    /// Not over the people you're talking with.
    #[default]
    NotInCall,
    Never,
}

impl SayMessages {
    pub const ALL: [SayMessages; 3] = [
        SayMessages::Always,
        SayMessages::NotInCall,
        SayMessages::Never,
    ];

    /// Whether they're said now, `in_call` or not.
    pub fn now(self, in_call: bool) -> bool {
        match self {
            SayMessages::Always => true,
            SayMessages::NotInCall => !in_call,
            SayMessages::Never => false,
        }
    }
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        NotificationPrefs {
            on: true,
            previews: true,
            calls: true,
            say_messages: SayMessages::default(),
        }
    }
}

impl NotificationPrefs {
    /// Whether messages notify.
    pub fn messages(&self) -> bool {
        self.on
    }

    /// Whether calls ringing you notify.
    pub fn rings(&self) -> bool {
        self.on && self.calls
    }

    /// The settings as stored: a setting a newer or older build didn't write takes its
    /// default, and anything unreadable is the defaults.
    fn parse(stored: Option<&str>) -> NotificationPrefs {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// This device's notification settings (the defaults until changed).
    pub fn notification_prefs(&self) -> NotificationPrefs {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        NotificationPrefs::parse(stored.as_deref())
    }

    pub async fn set_notification_prefs(
        &self,
        prefs: NotificationPrefs,
    ) -> Result<(), ClientError> {
        let json =
            serde_json::to_string(&prefs).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.set_pref(KEY, &json).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_notifies_with_its_text_until_you_say_otherwise() {
        let prefs = NotificationPrefs::default();
        assert!(prefs.messages() && prefs.rings() && prefs.previews);
    }

    #[test]
    fn off_turns_off_calls_too_and_calls_off_leaves_messages() {
        let off = NotificationPrefs {
            on: false,
            ..NotificationPrefs::default()
        };
        assert!(!off.messages() && !off.rings());
        let no_calls = NotificationPrefs {
            calls: false,
            ..NotificationPrefs::default()
        };
        assert!(no_calls.messages() && !no_calls.rings());
    }

    #[test]
    fn new_messages_are_said_outside_calls_until_you_say_otherwise() {
        let prefs = NotificationPrefs::parse(Some(r#"{"on":true}"#));
        assert_eq!(prefs.say_messages, SayMessages::NotInCall);
        let said = SayMessages::ALL.map(|say| (say.now(false), say.now(true)));
        assert_eq!(said, [(true, true), (true, false), (false, false)]);
        for say_messages in SayMessages::ALL {
            let prefs = NotificationPrefs {
                say_messages,
                ..prefs
            };
            let json = serde_json::to_string(&prefs).unwrap();
            assert_eq!(NotificationPrefs::parse(Some(&json)), prefs);
        }
    }

    #[test]
    fn stored_settings_fill_gaps_with_defaults_and_survive_garbage() {
        let old = NotificationPrefs::parse(Some(r#"{"previews":false}"#));
        assert_eq!(
            old,
            NotificationPrefs {
                previews: false,
                ..NotificationPrefs::default()
            }
        );
        assert_eq!(
            NotificationPrefs::parse(Some("[1,2]")),
            NotificationPrefs::default()
        );
        assert_eq!(NotificationPrefs::parse(None), NotificationPrefs::default());
        let prefs = NotificationPrefs {
            calls: false,
            ..NotificationPrefs::default()
        };
        let json = serde_json::to_string(&prefs).unwrap();
        assert_eq!(NotificationPrefs::parse(Some(&json)), prefs);
    }
}
