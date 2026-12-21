//! The secrets an install or a new token makes: the bot's token, and when the app was
//! just registered, its webhook secret (alone, if installing it then failed, or when its
//! developer made a new one on the Developer page). The server shows them once; the page
//! keeps them only so they can be copied, never draws them, and drops them on Done or
//! when Settings closes.

use std::fmt;

/// What to hand to whoever runs the bot.
pub struct Handover {
    /// The bot it's for, as people see it.
    pub bot: String,
    token: Option<String>,
    webhook_secret: Option<String>,
}

impl Handover {
    pub fn new(bot: String, token: Option<String>, webhook_secret: Option<String>) -> Self {
        Handover {
            bot,
            token,
            webhook_secret,
        }
    }

    /// For the clipboard only.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// For the clipboard only.
    pub fn webhook_secret(&self) -> Option<&str> {
        self.webhook_secret.as_deref()
    }
}

impl fmt::Debug for Handover {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handover")
            .field("bot", &self.bot)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_secrets() {
        let h = Handover::new(
            "Poll".into(),
            Some("yapp_b_secret".into()),
            Some("yapp_whsec_secret".into()),
        );
        let shown = format!("{h:?}");
        assert!(shown.contains("Poll"));
        assert!(!shown.contains("yapp_b_secret") && !shown.contains("yapp_whsec_secret"));
        assert_eq!(h.token(), Some("yapp_b_secret"));
        assert_eq!(h.webhook_secret(), Some("yapp_whsec_secret"));
    }
}
