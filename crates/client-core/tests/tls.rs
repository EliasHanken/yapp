//! Connecting over TLS (M1 slice 10): HTTPS for requests and WSS for the gateway, with
//! certificates checked by the platform verifier (plus any extra roots configured), and
//! plain HTTP only to this computer.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use sqlx::PgPool;
use support::{PW, eventually};
use url::Url;
use yapp_client_core::{ClientConfig, ClientError, ClientHandle, ConnectionState, TokenStore};
use yapp_server::app::{AppState, spawn_with_tls};
use yapp_server::auth::hash_password;
use yapp_server::testing::{seed_basic_with_hash, server_pool};
use yapp_server::tls::ServerTls;

const T: Duration = support::PATIENCE;

/// A server on `localhost` with a certificate from a fresh test CA; returns the origin,
/// the CA certificate (DER), and the things to keep alive.
async fn tls_server(
    pool: PgPool,
) -> (
    Url,
    Vec<u8>,
    yapp_server::app::RunningServer,
    tempfile::TempDir,
) {
    seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let dir = tempfile::tempdir().unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    // Distinct names for the CA and the leaf: with rcgen's default name on both, the
    // leaf's subject equals its issuer, and Windows takes it for self-signed.
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "YAPP test CA");
    let ca_der = ca_params.self_signed(&ca_key).unwrap().der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let mut leaf_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    leaf_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "localhost");
    let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    std::fs::write(&cert, leaf.pem()).unwrap();
    std::fs::write(&key, leaf_key.serialize_pem()).unwrap();
    let tls = ServerTls::load(&cert, &key).unwrap();
    let srv = spawn_with_tls(
        AppState::new(server_pool(&pool)),
        "127.0.0.1:0".parse().unwrap(),
        tls,
    )
    .await
    .unwrap();
    let origin = Url::parse(&format!("https://localhost:{}", srv.addr.port())).unwrap();
    (origin, ca_der, srv, dir)
}

fn config(origin: Url, dir: &tempfile::TempDir, extra_root: Option<Vec<u8>>) -> ClientConfig {
    ClientConfig {
        app_settings: None,
        server_origin: origin,
        data_dir: dir.path().join("client"),
        request_timeout: Duration::from_secs(10),
        link_check: Duration::from_secs(10),
        token_store: TokenStore::File,
        client_name: "YAPP test".into(),
        extra_root_certs: extra_root.into_iter().collect(),
        call_engine: None,
        one_call: None,
        speech: None,
        features: yapp_protocol::version::app_features(),
        alone: Default::default(),
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signs_in_and_stays_live_over_tls(pool: PgPool) {
    let (origin, ca, _srv, dir) = tls_server(pool).await;
    let alice = ClientHandle::login(config(origin, &dir, Some(ca)), "alice", PW, None)
        .await
        .unwrap();
    let online = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await, "the gateway connects over wss");
    let ws = alice.workspaces().unwrap();
    assert!(!ws.is_empty(), "and synced");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_untrusted_certificate_is_refused(pool: PgPool) {
    let (origin, _ca, _srv, dir) = tls_server(pool).await;
    let err = ClientHandle::login(config(origin, &dir, None), "alice", PW, None)
        .await
        .err()
        .expect("refused");
    let why = err.to_string().to_lowercase();
    assert!(why.contains("certificate"), "says why: {why}");
}

#[tokio::test]
async fn plain_http_only_to_this_computer() {
    let dir = tempfile::tempdir().unwrap();
    for origin in [
        "http://192.168.1.5:7171",
        "http://chat.example",
        "ftp://localhost",
    ] {
        let err = ClientHandle::login(
            config(Url::parse(origin).unwrap(), &dir, None),
            "a",
            "b",
            None,
        )
        .await
        .err()
        .unwrap();
        assert!(
            matches!(err, ClientError::UnsupportedOrigin(_)),
            "{origin}: {err}"
        );
    }
}
