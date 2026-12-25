//! Plain requests, for what the bot API's own client doesn't do.

use std::time::Duration;

use anyhow::Result;

/// A client with TLS as the SDK does it, following no redirects.
pub fn client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(builder(timeout)?.build()?)
}

/// The same, to be changed first.
pub fn builder(timeout: Duration) -> Result<reqwest::ClientBuilder> {
    let tls = yapp_bot::tls::client_config()?;
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none()))
}
