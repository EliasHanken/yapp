//! What you made that works without signing in ([`yapp_protocol::keys`]): the password it takes to
//! make it, and the list of it with a way to end each.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{InstallationId, WebhookId};
pub use yapp_protocol::keys::{KeysResponse, Proof};

use crate::client::ClientHandle;
use crate::error::Result;
use crate::two_factor::checked_code;

/// `proof`, or the words for one whose code isn't.
pub(crate) fn checked(proof: Option<Proof>) -> Result<Option<Proof>> {
    let Some(Proof { password, code }) = proof else {
        return Ok(None);
    };
    let code = code.as_deref().map(checked_code).transpose()?;
    Ok(Some(Proof { password, code }))
}

impl ClientHandle {
    /// Signing in with a recovery code just now ended so many bots' tokens and webhooks' addresses
    /// that you made: say so, once. Then 0.
    pub fn take_bots_and_webhooks_ended(&self) -> u64 {
        (self.shared.bots_and_webhooks_ended).swap(0, Ordering::AcqRel)
    }

    /// Whether the server asks for your password before it makes a bot's token, a link code or a
    /// webhook's address, and lists them, as of the last connection. Ask for it, and
    /// send one, only then: a server without it refuses what it doesn't know.
    pub fn server_has_keys(&self) -> bool {
        self.shared.server_keys.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server does, for an app's tests with an
    /// offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_keys(&self, has: bool) {
        self.shared.server_keys.store(has, Ordering::Relaxed);
    }

    /// The bots and webhooks that work with what you made.
    pub async fn keys(&self) -> Result<KeysResponse> {
        Ok(self.shared.api.get_json("/v1/account/keys").await?)
    }

    /// End them all. The bots and webhooks stay, silent until somebody gives them a new one.
    pub async fn end_all_keys(&self) -> Result<()> {
        self.end_key("").await
    }

    /// End the token of a bot, and unlink its computer.
    pub async fn end_bot_key(&self, installation: InstallationId) -> Result<()> {
        self.end_key(&format!("/bots/{installation}")).await
    }

    /// End a webhook's address.
    pub async fn end_webhook_key(&self, webhook: WebhookId) -> Result<()> {
        self.end_key(&format!("/webhooks/{webhook}")).await
    }

    async fn end_key(&self, which: &str) -> Result<()> {
        let path = format!("/v1/account/keys{which}");
        Ok(self.shared.api.send(Method::DELETE, &path).await?)
    }
}
