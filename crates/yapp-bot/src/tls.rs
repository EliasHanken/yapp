//! TLS for the bot API and the bot gateway: rustls on the `ring` provider, checking
//! certificates the way the OS does (`rustls-platform-verifier`), as the client core
//! does. One configuration, shared by HTTP and the WebSocket.

use std::sync::Arc;

use rustls::ClientConfig;
use rustls::crypto::CryptoProvider;
use rustls_platform_verifier::Verifier;

use crate::error::Error;

/// `ring`, the one crypto provider in YAPP. rustls deprecated it for lacking post-quantum
/// key exchange; see the threat model (T17).
#[allow(deprecated)]
fn crypto_provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// The configuration for connecting to a YAPP server.
pub(crate) fn client_config() -> Result<Arc<ClientConfig>, Error> {
    let provider = Arc::new(crypto_provider());
    let tls_error = |e: rustls::Error| Error::Config(format!("TLS: {e}"));
    let verifier = Verifier::new(provider.clone()).map_err(tls_error)?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(tls_error)?
        .dangerous() // Not dangerous: the platform verifier is a full verifier.
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}
