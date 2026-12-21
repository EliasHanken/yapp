//! The two secrets a bot holds: its **token** (one per installation, `yapp_b_…`) and its
//! app's **webhook secret** (`yapp_whsec_…`, two while a rotation overlaps).
//!
//! Neither is ever printed. `Debug` says `<redacted>`, there is no `Display`, and the
//! value only leaves through [`BotToken::expose`] / [`WebhookSecret::expose`], which the
//! SDK calls in exactly the places that send or sign with it. A token is read from an
//! environment variable or from a file only its owner can read, never from a command-line
//! flag: flags show up in `ps` for everyone on the machine.

use std::fmt;
use std::path::Path;

use crate::error::Error;

/// The environment variable a bot's token is read from by default.
pub const TOKEN_ENV: &str = "YAPP_BOT_TOKEN";

const TOKEN_PREFIX: &str = "yapp_b_";
const SECRET_PREFIX: &str = "yapp_whsec_";

/// A bot's token: what it authenticates with on the bot API and the bot gateway.
#[derive(Clone, PartialEq, Eq)]
pub struct BotToken(String);

impl BotToken {
    /// A token from its text (surrounding whitespace, such as a file's last newline, is
    /// dropped). Refuses anything that isn't a bot token, so a session token or a webhook
    /// secret pasted by mistake fails here, not at the server.
    pub fn new(text: impl Into<String>) -> Result<BotToken, Error> {
        let text = text.into();
        let token = text.trim();
        if !well_formed(token, TOKEN_PREFIX) {
            return Err(Error::Config(format!(
                "that isn't a bot token: it should start with `{TOKEN_PREFIX}` \
                 (the token shown once when the app was installed)"
            )));
        }
        Ok(BotToken(token.to_owned()))
    }

    /// The token in [`TOKEN_ENV`].
    pub fn from_env() -> Result<BotToken, Error> {
        Self::from_env_var(TOKEN_ENV)
    }

    /// The token in the environment variable `name`.
    pub fn from_env_var(name: &str) -> Result<BotToken, Error> {
        match std::env::var(name) {
            Ok(v) => BotToken::new(v),
            Err(_) => Err(Error::Config(format!(
                "no bot token: set {name}, or keep it in a file only you can read"
            ))),
        }
    }

    /// The token in the file at `path`, which must be readable by its owner alone (mode
    /// `0600` on Unix): a token in a file others can read is as good as published.
    pub fn from_file(path: &Path) -> Result<BotToken, Error> {
        check_private(path)?;
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Config(format!("can't read {}: {e}", path.display())))?;
        BotToken::new(text)
    }

    /// The token itself, for the one place that sends it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for BotToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BotToken(<redacted>)")
    }
}

/// An app's webhook secret: what webhooks are signed with.
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookSecret(String);

impl WebhookSecret {
    /// A secret from its text (surrounding whitespace dropped). Refuses anything that
    /// isn't a webhook secret.
    pub fn new(text: impl Into<String>) -> Result<WebhookSecret, Error> {
        let text = text.into();
        let secret = text.trim();
        if !well_formed(secret, SECRET_PREFIX) {
            return Err(Error::Config(format!(
                "that isn't a webhook secret: it should start with `{SECRET_PREFIX}`"
            )));
        }
        Ok(WebhookSecret(secret.to_owned()))
    }

    /// The secret in the file at `path`, which must be readable by its owner alone, as
    /// for [`BotToken::from_file`].
    pub fn from_file(path: &Path) -> Result<WebhookSecret, Error> {
        check_private(path)?;
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Config(format!("can't read {}: {e}", path.display())))?;
        WebhookSecret::new(text)
    }

    /// The secret's bytes, for the one place that computes a signature.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for WebhookSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebhookSecret(<redacted>)")
    }
}

/// `prefix` and then at least one visible ASCII character, nothing else.
fn well_formed(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_graphic()))
}

/// Refuse a file that others than its owner may read or write.
#[cfg(unix)]
fn check_private(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta = std::fs::metadata(path)
        .map_err(|e| Error::Config(format!("can't read {}: {e}", path.display())))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(Error::Config(format!(
            "{} can be read by others (mode {mode:o}); run `chmod 600 {}`",
            path.display(),
            path.display()
        )));
    }
    Ok(())
}

/// Windows keeps a user's files private through their ACLs; there is no mode to check.
#[cfg(not(unix))]
fn check_private(_path: &Path) -> Result<(), Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_keeps_its_text_but_never_shows_it() {
        let token = BotToken::new("yapp_b_s3cr3t-value\n").unwrap();
        assert_eq!(token.expose(), "yapp_b_s3cr3t-value");
        assert_eq!(format!("{token:?}"), "BotToken(<redacted>)");
        assert!(!format!("{:?}", Some(&token)).contains("s3cr3t"));
    }

    #[test]
    fn other_secrets_are_not_tokens() {
        for wrong in ["", "yapp_b_", "yapp_whsec_abc", "yapp_s_abc", "yapp_b_a b"] {
            assert!(BotToken::new(wrong).is_err(), "{wrong:?}");
        }
        assert!(WebhookSecret::new("yapp_b_abc").is_err());
        let secret = WebhookSecret::new("yapp_whsec_abc").unwrap();
        assert_eq!(format!("{secret:?}"), "WebhookSecret(<redacted>)");
    }

    #[test]
    fn the_error_for_a_bad_token_does_not_repeat_it() {
        let err = BotToken::new("yapp_whsec_do-not-print-me").unwrap_err();
        assert!(!err.to_string().contains("do-not-print-me"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_token_file_must_be_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("yapp-bot-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("token");
        std::fs::write(&path, "yapp_b_from-a-file\n").unwrap();

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = BotToken::from_file(&path).unwrap_err().to_string();
        assert!(err.contains("chmod 600"), "{err}");
        assert!(!err.contains("from-a-file"), "{err}");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            BotToken::from_file(&path).unwrap().expose(),
            "yapp_b_from-a-file"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_webhook_secret_file_must_be_private_too() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("yapp-bot-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("webhook-secret");
        std::fs::write(&path, "yapp_whsec_from-a-file\n").unwrap();

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let err = WebhookSecret::from_file(&path).unwrap_err().to_string();
        assert!(err.contains("chmod 600"), "{err}");
        assert!(!err.contains("from-a-file"), "{err}");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            WebhookSecret::from_file(&path).unwrap().expose(),
            "yapp_whsec_from-a-file"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
