//! The server's own TLS (M1 slice 10, ADR-0006): HTTPS and WSS from a certificate chain
//! and private key in PEM files, with `rustls` on the `ring` provider. The files are
//! checked for changes every few minutes, so a renewed certificate (Let's Encrypt and
//! the like) is used for new connections without a restart; a broken renewal is logged
//! and the last good certificate stays in use.
//!
//! Handshakes run concurrently, each with a time limit, so a client that connects and
//! stalls holds up no one else.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use sha2::{Digest, Sha256};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tokio_util::sync::CancellationToken;

/// How often the certificate files are checked for a renewal.
pub const RELOAD_EVERY: Duration = Duration::from_secs(10 * 60);
/// How long a client has to finish its handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Handshakes in progress at once; more connections wait their turn.
pub const MAX_HANDSHAKES: usize = 512;

/// `ring`, the one crypto provider (as for sqlx's Postgres TLS). rustls 0.23.48 deprecated
/// it for lacking post-quantum key exchange, which `aws-lc-rs` has; switching is an open
/// decision (it brings a C and CMake build), noted in threat model T17.
#[allow(deprecated)]
pub fn crypto_provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// The certificate the server presents, and where it comes from. Clones share it.
#[derive(Clone)]
pub struct ServerTls {
    inner: Arc<Inner>,
}

struct Inner {
    cert_path: PathBuf,
    key_path: PathBuf,
    provider: Arc<CryptoProvider>,
    resolver: Arc<Resolver>,
    config: Arc<rustls::ServerConfig>,
}

/// Hands every new connection the current certificate.
#[derive(Debug)]
struct Resolver {
    current: RwLock<Loaded>,
}

#[derive(Debug)]
struct Loaded {
    key: Arc<CertifiedKey>,
    /// Hash of the files it was read from, to tell when they change.
    digest: [u8; 32],
}

impl ResolvesServerCert for Resolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let current = self.current.read().unwrap_or_else(|p| p.into_inner());
        Some(current.key.clone())
    }
}

impl ServerTls {
    /// Read the certificate chain and private key (PEM) at these paths.
    pub fn load(cert_path: &Path, key_path: &Path) -> anyhow::Result<ServerTls> {
        let provider = Arc::new(crypto_provider());
        let loaded = read(cert_path, key_path, &provider)?;
        let resolver = Arc::new(Resolver {
            current: RwLock::new(loaded),
        });
        let mut config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .context("TLS protocol versions")?
            .with_no_client_auth()
            .with_cert_resolver(resolver.clone());
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(ServerTls {
            inner: Arc::new(Inner {
                cert_path: cert_path.to_owned(),
                key_path: key_path.to_owned(),
                provider,
                resolver,
                config: Arc::new(config),
            }),
        })
    }

    /// Read the files again and use them if they changed. Returns whether they did; on
    /// an error the certificate in use stays.
    pub fn reload_if_changed(&self) -> anyhow::Result<bool> {
        let i = &self.inner;
        let digest = digest_of(&i.cert_path, &i.key_path)?;
        let unchanged = {
            let current = i.resolver.current.read().unwrap_or_else(|p| p.into_inner());
            current.digest == digest
        };
        if unchanged {
            return Ok(false);
        }
        let loaded = read(&i.cert_path, &i.key_path, &i.provider)?;
        *i.resolver
            .current
            .write()
            .unwrap_or_else(|p| p.into_inner()) = loaded;
        Ok(true)
    }

    /// Check for renewed files every [`RELOAD_EVERY`] until `stop`.
    pub(crate) fn watch(&self, stop: CancellationToken) {
        let tls = self.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(RELOAD_EVERY);
            every.tick().await;
            loop {
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = every.tick() => {}
                }
                match tls.reload_if_changed() {
                    Ok(true) => tracing::info!("using the renewed TLS certificate"),
                    Ok(false) => {}
                    Err(e) => tracing::error!(
                        error = format!("{e:#}"),
                        "the TLS certificate files changed but can't be used; keeping the old one"
                    ),
                }
            }
        });
    }

    /// Accept TLS connections on `tcp`.
    pub(crate) fn listen(&self, tcp: TcpListener) -> io::Result<TlsListener> {
        let local = tcp.local_addr()?;
        let (tx, rx) = mpsc::channel(128);
        let acceptor = TlsAcceptor::from(self.inner.config.clone());
        let accepting = tokio::spawn(accept_loop(tcp, acceptor, tx));
        Ok(TlsListener {
            rx,
            local,
            accepting,
        })
    }
}

fn digest_of(cert_path: &Path, key_path: &Path) -> anyhow::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    for path in [cert_path, key_path] {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(hash.finalize().into())
}

fn read(cert_path: &Path, key_path: &Path, provider: &CryptoProvider) -> anyhow::Result<Loaded> {
    let digest = digest_of(cert_path, key_path)?;
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .with_context(|| format!("reading {}", cert_path.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("{} isn't a PEM certificate chain", cert_path.display()))?;
    if certs.is_empty() {
        return Err(anyhow!("no certificate in {}", cert_path.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)
        .with_context(|| format!("no private key in {}", key_path.display()))?;
    let key = CertifiedKey::from_der(certs, key, provider).map_err(|e| match e {
        rustls::Error::InconsistentKeys(_) => anyhow!(
            "the certificate in {} and the key in {} don't match",
            cert_path.display(),
            key_path.display()
        ),
        e => anyhow!("unusable certificate or key: {e}"),
    })?;
    Ok(Loaded {
        key: Arc::new(key),
        digest,
    })
}

/// Accept TCP connections and finish their handshakes concurrently, passing on the ones
/// that succeed.
async fn accept_loop(
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    tx: mpsc::Sender<(TlsStream<TcpStream>, SocketAddr)>,
) {
    let slots = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let (stream, peer) = match tcp.accept().await {
            Ok(accepted) => accepted,
            Err(e) if is_connection_error(&e) => continue,
            Err(e) => {
                // Out of file descriptors and the like: wait instead of spinning.
                tracing::error!(error = %e, "accepting a connection failed");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        // As without TLS: small messages don't wait for the last one's answer.
        let _ = stream.set_nodelay(true);
        let (acceptor, tx) = (acceptor.clone(), tx.clone());
        tokio::spawn(async move {
            let _slot = slot;
            match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                Ok(Ok(tls)) => {
                    let _ = tx.send((tls, peer)).await;
                }
                Ok(Err(e)) => tracing::debug!(%peer, error = %e, "TLS handshake failed"),
                Err(_) => tracing::debug!(%peer, "TLS handshake timed out"),
            }
        });
    }
}

fn is_connection_error(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

/// TLS connections ready for HTTP, for `axum::serve`.
pub(crate) struct TlsListener {
    rx: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    local: SocketAddr,
    accepting: JoinHandle<()>,
}

impl Drop for TlsListener {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(conn) => conn,
            // The accept loop only ends when this listener is dropped.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local)
    }
}

/// An HTTP client for calling a service this server relies on (a media server, a GIF
/// provider): verifies certificates against the system's roots with our crypto
/// provider, ignores proxy settings and follows no redirects, so the credentials it
/// carries go to the configured address only.
pub fn service_client(timeout: std::time::Duration) -> anyhow::Result<reqwest::Client> {
    Ok(service_client_builder(timeout)?.build()?)
}

/// [`service_client`], not yet built, for a caller that adds to it (webhooks resolve
/// names through their own guard).
pub fn service_client_builder(
    timeout: std::time::Duration,
) -> anyhow::Result<reqwest::ClientBuilder> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(crypto_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(timeout)
        .connect_timeout(timeout)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none()))
}
