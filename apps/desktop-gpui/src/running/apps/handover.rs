//! The secrets an install or a new token makes: the bot's token, and when the app was
//! just registered, its webhook secret (alone, if installing it then failed, or when its
//! developer made a new one on the Developer page). The server shows them once; the page
//! keeps them only so they can be copied, never draws them, and drops them on Done or
//! when the page closes.

use std::fmt;

use yapp_domain::AppId;

/// What to hand to whoever runs the bot.
pub struct Handover {
    /// The bot it's for, as people see it.
    pub bot: String,
    token: Option<Secret>,
    webhook_secret: Option<Secret>,
    /// The app, while it's registered and not installed yet.
    registered: Option<AppId>,
}

struct Secret {
    text: String,
    copied: bool,
}

impl Secret {
    fn new(text: String) -> Self {
        Secret {
            text,
            copied: false,
        }
    }

    fn copy(&mut self) -> String {
        self.copied = true;
        self.text.clone()
    }
}

impl Handover {
    pub fn new(bot: String, token: Option<String>, webhook_secret: Option<String>) -> Self {
        Handover {
            bot,
            token: token.map(Secret::new),
            webhook_secret: webhook_secret.map(Secret::new),
            registered: None,
        }
    }

    /// The webhook secret of `app`, called `name`: it's registered, and still to be installed.
    pub fn registered(name: String, app: AppId, webhook_secret: String) -> Self {
        Handover {
            registered: Some(app),
            ..Handover::new(name, None, Some(webhook_secret))
        }
    }

    /// The webhook secret, if it's that of `app`, which is installed now.
    pub fn secret_of(self, app: AppId) -> Option<String> {
        let its = self.registered == Some(app);
        self.webhook_secret.filter(|_| its).map(|s| s.text)
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    pub fn has_webhook_secret(&self) -> bool {
        self.webhook_secret.is_some()
    }

    /// The token, for the clipboard only.
    pub fn copy_token(&mut self) -> Option<String> {
        self.token.as_mut().map(Secret::copy)
    }

    /// The webhook secret, for the clipboard only.
    pub fn copy_webhook_secret(&mut self) -> Option<String> {
        self.webhook_secret.as_mut().map(Secret::copy)
    }

    /// Whether all there is to copy has been.
    pub fn is_copied(&self) -> bool {
        let mut secrets = self.token.iter().chain(&self.webhook_secret);
        secrets.all(|s| s.copied)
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
        let mut h = Handover::new(
            "Poll".into(),
            Some("yapp_b_secret".into()),
            Some("yapp_whsec_secret".into()),
        );
        let shown = format!("{h:?}");
        assert!(shown.contains("Poll"));
        assert!(!shown.contains("yapp_b_secret") && !shown.contains("yapp_whsec_secret"));
        assert_eq!(h.copy_token().as_deref(), Some("yapp_b_secret"));
        assert!(!h.is_copied(), "one of the two");
        let secret = h.copy_webhook_secret();
        assert_eq!(secret.as_deref(), Some("yapp_whsec_secret"));
        assert!(h.is_copied());
    }
}
