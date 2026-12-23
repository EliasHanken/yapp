//! TLS for everything the client sends (M1 slice 10, ADR-0006): one rustls configuration
//! on the `ring` provider, checking certificates the way the OS does
//! (`rustls-platform-verifier`, so system and enterprise roots and revocation behave as
//! in other apps), shared by HTTP requests and the gateway's WebSocket.

use std::sync::Arc;

use rustls::ClientConfig;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;
use rustls_platform_verifier::Verifier;

use crate::error::ClientError;

/// `ring`, the one crypto provider (as on the server). rustls 0.23.48 deprecated it for
/// lacking post-quantum key exchange; see threat model T17.
#[allow(deprecated)]
pub(crate) fn crypto_provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// The configuration for connecting to servers, trusting `extra_roots` (DER) besides the
/// system's certificate authorities. Public for the CLI's own requests (`yapp-cli mcp`),
/// so every YAPP client checks certificates the same way.
pub fn client_config(extra_roots: &[Vec<u8>]) -> Result<Arc<ClientConfig>, ClientError> {
    let provider = Arc::new(crypto_provider());
    let tls_error = |e: rustls::Error| ClientError::Tls(e.to_string());
    let verifier = if extra_roots.is_empty() {
        Verifier::new(provider.clone())
    } else {
        let roots = extra_roots
            .iter()
            .map(|der| CertificateDer::from(der.clone()));
        Verifier::new_with_extra_roots(roots, provider.clone())
    }
    .map_err(tls_error)?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(tls_error)?
        .dangerous() // Not dangerous: the platform verifier is a full verifier.
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}
