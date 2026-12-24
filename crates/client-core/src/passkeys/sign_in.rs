//! Signing in with a passkey, before there's a session: whether the server offers it, its
//! page, and finishing once the page handed back.

use std::time::Duration;

use yapp_protocol::http::LoginResponse;
use yapp_protocol::passkeys::{PasskeyPageResponse, SignInOptions};

use super::PasskeyPage;
use super::hand_back::Listener;
use crate::api::{self, Http};
use crate::client::{ClientConfig, ClientHandle, check_origin, http_client};
use crate::error::Result;

/// How long the server may take to say whether it offers passkeys: the button only waits
/// for it, the password doesn't.
const OFFER_WAIT: Duration = Duration::from_secs(5);

/// Signing in, under way: this computer listens for the page. Dropped, it stops.
pub struct PasskeySignIn {
    config: ClientConfig,
    http: Http,
    page: PasskeyPage,
}

impl PasskeySignIn {
    /// What to open in the person's browser: see [`PasskeyPage::address`].
    pub fn address(&self) -> &str {
        self.page.address()
    }
}

impl std::fmt::Debug for PasskeySignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasskeySignIn").finish_non_exhaustive()
    }
}

impl ClientHandle {
    /// Whether `config`'s server lets people sign in with a passkey. One that's older,
    /// can't be reached or takes its time doesn't, as far as the sign-in screen goes.
    pub async fn passkey_sign_in_offered(config: &ClientConfig) -> bool {
        let ask = async {
            check_origin(&config.server_origin)?;
            let http = http_client(config)?;
            let options: SignInOptions =
                api::get(&http.client, &config.server_origin, "/v1/sign-in").await?;
            Ok(options.passkeys)
        };
        let asked: Result<bool> = tokio::time::timeout(OFFER_WAIT, ask)
            .await
            .unwrap_or(Ok(false));
        asked.unwrap_or_else(|e| {
            tracing::debug!(error = %e, "asking whether passkeys can sign in failed");
            false
        })
    }

    /// Start signing in with a passkey: open its page in the browser, and wait with
    /// [`Self::finish_passkey_sign_in`]. No username: the passkey says who.
    pub async fn start_passkey_sign_in(config: ClientConfig) -> Result<PasskeySignIn> {
        check_origin(&config.server_origin)?;
        let http = http_client(&config)?;
        let listener = Listener::open(&config.server_origin).await?;
        let made: PasskeyPageResponse = api::post(
            &http.client,
            &config.server_origin,
            "/v1/passkeys/pages",
            &listener.hand_back(),
        )
        .await?;
        Ok(PasskeySignIn {
            page: PasskeyPage::new(made, &config.server_origin, listener)?,
            config,
            http,
        })
    }

    /// Wait for the page to hand back, then save the session and start syncing, as after
    /// a password. Dropping this stops waiting.
    pub async fn finish_passkey_sign_in(signing_in: PasskeySignIn) -> Result<ClientHandle> {
        let PasskeySignIn { config, http, page } = signing_in;
        let (client, server) = (&http.client, &config.server_origin);
        let signed_in: LoginResponse = page
            .listener
            .finish_with(page.until, |req| async move {
                api::post(client, server, "/v1/passkeys/finish", &req).await
            })
            .await?;
        let client = Self::signed_in(config, http, signed_in, false).await?;
        client.shared.passkey_here(true);
        Ok(client)
    }
}
