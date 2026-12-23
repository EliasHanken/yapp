//! The server's own TLS (M1 slice 10): HTTPS and WSS with a certificate from PEM files,
//! renewed certificates picked up without a restart, and a stalled handshake holding up
//! no one else.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use sqlx::PgPool;
use yapp_server::app::{AppState, spawn_with_tls};
use yapp_server::testing::server_pool;
use yapp_server::tls::ServerTls;

/// A certificate authority that signs a certificate for `localhost`.
struct TestCa {
    root: CertificateDer<'static>,
    issuer: Issuer<'static, KeyPair>,
}

impl TestCa {
    fn new(name: &str) -> TestCa {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let root = params.self_signed(&key).unwrap().der().clone();
        TestCa {
            root,
            issuer: Issuer::new(params, key),
        }
    }

    /// Write a `localhost` certificate and its key as PEM files.
    fn issue_into(&self, cert: &Path, key: &Path) {
        let leaf_key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        // Its own name: one equal to the CA's would read as self-signed on Windows.
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "localhost");
        let leaf = params.signed_by(&leaf_key, &self.issuer).unwrap();
        std::fs::write(cert, leaf.pem()).unwrap();
        std::fs::write(key, leaf_key.serialize_pem()).unwrap();
    }
}

fn client_trusting(roots: &[&CertificateDer<'static>]) -> reqwest::Client {
    let mut store = RootCertStore::empty();
    for r in roots {
        store.add((*r).clone()).unwrap();
    }
    let config =
        rustls::ClientConfig::builder_with_provider(Arc::new(yapp_server::tls::crypto_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(store)
            .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn serves_https_to_clients_that_trust_the_certificate(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    let ca = TestCa::new("first");
    ca.issue_into(&cert, &key);
    let tls = ServerTls::load(&cert, &key).unwrap();
    let srv = spawn_with_tls(
        AppState::new(server_pool(&pool)),
        "127.0.0.1:0".parse().unwrap(),
        tls,
    )
    .await
    .unwrap();
    let url = format!("https://localhost:{}/healthz", srv.addr.port());

    let ok = client_trusting(&[&ca.root]).get(&url).send().await.unwrap();
    assert_eq!(ok.text().await.unwrap(), "ok");
    let stranger = TestCa::new("stranger");
    assert!(
        client_trusting(&[&stranger.root])
            .get(&url)
            .send()
            .await
            .is_err(),
        "a certificate the client doesn't trust is refused"
    );
    let plain = client_trusting(&[&ca.root])
        .get(format!("http://localhost:{}/healthz", srv.addr.port()))
        .send()
        .await;
    assert!(plain.is_err(), "no plain HTTP on a TLS port");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_renewed_certificate_is_used_without_a_restart(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    let (old, new) = (TestCa::new("old"), TestCa::new("new"));
    old.issue_into(&cert, &key);
    let tls = ServerTls::load(&cert, &key).unwrap();
    let srv = spawn_with_tls(
        AppState::new(server_pool(&pool)),
        "127.0.0.1:0".parse().unwrap(),
        tls.clone(),
    )
    .await
    .unwrap();
    let url = format!("https://localhost:{}/healthz", srv.addr.port());
    assert!(!tls.reload_if_changed().unwrap(), "nothing changed yet");

    new.issue_into(&cert, &key);
    assert!(tls.reload_if_changed().unwrap());
    let r = client_trusting(&[&new.root])
        .get(&url)
        .send()
        .await
        .unwrap();
    assert!(
        r.status().is_success(),
        "new connections get the renewed certificate"
    );

    std::fs::write(&cert, "not a certificate").unwrap();
    assert!(
        tls.reload_if_changed().is_err(),
        "a broken renewal is reported"
    );
    let r = client_trusting(&[&new.root])
        .get(&url)
        .send()
        .await
        .unwrap();
    assert!(
        r.status().is_success(),
        "and the last good certificate stays in use"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_stalled_handshake_holds_up_no_one_else(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    let ca = TestCa::new("ca");
    ca.issue_into(&cert, &key);
    let tls = ServerTls::load(&cert, &key).unwrap();
    let srv = spawn_with_tls(
        AppState::new(server_pool(&pool)),
        "127.0.0.1:0".parse().unwrap(),
        tls,
    )
    .await
    .unwrap();
    // Connect and say nothing.
    let _silent = tokio::net::TcpStream::connect(srv.addr).await.unwrap();
    let url = format!("https://localhost:{}/healthz", srv.addr.port());
    let r = tokio::time::timeout(
        Duration::from_secs(3),
        client_trusting(&[&ca.root]).get(&url).send(),
    )
    .await
    .expect("not held up")
    .unwrap();
    assert!(r.status().is_success());
}

#[test]
fn missing_or_mismatched_files_are_explained() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    let err = ServerTls::load(&cert, &key).err().unwrap().to_string();
    assert!(err.contains("cert.pem"), "{err}");
    let ca = TestCa::new("ca");
    ca.issue_into(&cert, &key);
    let other = dir.path().join("other.pem");
    ca.issue_into(&dir.path().join("x.pem"), &other);
    let err = ServerTls::load(&cert, &other).err().unwrap().to_string();
    assert!(err.contains("don't match"), "{err}");
}
