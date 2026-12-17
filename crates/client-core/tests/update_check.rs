//! The update check (beta slice 3, step 3; ADR-0018 decision 6, T57): a plain GET of the
//! manifest and its signature, with nothing that identifies the person or device, read
//! only if our key signed it. A check that fails returns at once or at its timeout, and
//! only delays the next one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use yapp_client_core::updater::{CheckError, UpdateCheck, UpdateCheckConfig};
use yapp_updater::{
    Channel, ManifestError, Platform, PublicKey, Schedule, TrustedKeys, UpdateSource,
};

/// What the test server answers per path: a status line's code and a body.
type Routes = BTreeMap<String, (u16, Vec<u8>)>;

/// A one-host HTTPS server for `localhost` with a fresh test CA, recording each
/// request's head as it came. With `silent`, it accepts and never answers.
struct Host {
    addr: SocketAddr,
    ca: Vec<u8>,
    requests: Arc<Mutex<Vec<String>>>,
}

fn host(routes: Routes, silent: bool) -> Host {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "YAPP update test CA");
    let ca = ca_params.self_signed(&ca_key).unwrap().der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let mut leaf_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    leaf_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "localhost");
    let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone()],
                rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).unwrap(),
            )
            .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(tcp) = tcp else { return };
            let (config, seen, routes) = (Arc::clone(&config), Arc::clone(&seen), routes.clone());
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, tcp);
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if tls.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap();
                seen.lock().unwrap().push(head.clone());
                if silent {
                    std::thread::sleep(Duration::from_secs(30));
                    return;
                }
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                let (status, body) = routes.get(&path).cloned().unwrap_or((404, Vec::new()));
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nlocation: https://elsewhere.example/\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = tls.write_all(reply.as_bytes());
                let _ = tls.write_all(&body);
                let _ = tls.flush();
                tls.conn.send_close_notify();
                let _ = tls.flush();
            });
        }
    });
    Host { addr, ca, requests }
}

fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn trusted(k: &Ed25519KeyPair) -> TrustedKeys {
    TrustedKeys::new(
        PublicKey::from_base64(&STANDARD.encode(k.public_key().as_ref())).unwrap(),
        None,
    )
}

fn manifest(port: u16) -> Vec<u8> {
    format!(
        r#"{{"channel":"beta","platform":"macos-aarch64","version":"1.4.0","serial":7,"issued":"2026-12-20T11:00:00Z","expires":"2026-12-27T11:00:00Z","url":"https://localhost:{port}/desktop/YAPP-1.4.0-macos-aarch64.dmg","size":4,"sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}}"#
    )
    .into_bytes()
}

/// The manifest and its signature by `signer`, at the paths the app asks for.
fn routes(port: u16, signer: &Ed25519KeyPair) -> Routes {
    let body = manifest(port);
    let sig = STANDARD.encode(signer.sign(&body).as_ref());
    Routes::from([
        ("/desktop/beta/macos-aarch64.json".to_owned(), (200, body)),
        (
            "/desktop/beta/macos-aarch64.json.sig".to_owned(),
            (200, format!("{sig}\n").into_bytes()),
        ),
    ])
}

fn check(port: u16, ca: &[u8], keys: TrustedKeys, timeout: Duration) -> UpdateCheck {
    UpdateCheck::new(UpdateCheckConfig {
        source: UpdateSource::new(&format!("https://localhost:{port}/desktop/")).unwrap(),
        keys,
        app_version: "1.3.0".parse().unwrap(),
        timeout,
        // No host, no CA to add.
        extra_root_certs: if ca.is_empty() {
            Vec::new()
        } else {
            vec![ca.to_vec()]
        },
    })
    .unwrap()
}

/// A free port: bound, then let go.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A host serving the manifest and `signer`'s signature. The check doesn't follow the
/// manifest's download URL, so its port needn't be this host's.
fn serving(signer: &Ed25519KeyPair) -> Host {
    host(routes(443, signer), false)
}

#[tokio::test]
async fn the_update_check_sends_no_identifier() {
    let k = key(1);
    let h = serving(&k);
    let m = check(h.addr.port(), &h.ca, trusted(&k), Duration::from_secs(5))
        .fetch(Channel::Beta, Platform::MacosAarch64)
        .await
        .unwrap();
    assert_eq!(m.serial, 7);
    let requests = h.requests.lock().unwrap().clone();
    let lines: Vec<&str> = requests.iter().map(|r| r.lines().next().unwrap()).collect();
    assert_eq!(
        lines,
        [
            "GET /desktop/beta/macos-aarch64.json HTTP/1.1",
            "GET /desktop/beta/macos-aarch64.json.sig HTTP/1.1"
        ],
        "a plain GET of each, no query string"
    );
    for r in &requests {
        let mut names = Vec::new();
        for line in r.lines().skip(1).filter(|l| !l.is_empty()) {
            let (name, value) = line.split_once(':').unwrap();
            let name = name.to_ascii_lowercase();
            if name == "user-agent" {
                assert_eq!(value.trim(), "YAPP/1.3.0", "the version only");
            }
            names.push(name);
        }
        names.sort();
        assert_eq!(
            names,
            ["accept", "host", "user-agent"],
            "no cookie, token, feature list or device id: {r}"
        );
    }
}

#[tokio::test]
async fn a_manifest_not_signed_by_us_is_refused() {
    let h = serving(&key(2));
    let r = check(
        h.addr.port(),
        &h.ca,
        trusted(&key(1)),
        Duration::from_secs(5),
    )
    .fetch(Channel::Beta, Platform::MacosAarch64)
    .await;
    assert!(
        matches!(r, Err(CheckError::Manifest(ManifestError::NotOurSignature))),
        "{r:?}"
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_a_huge_manifest_is_cut_off() {
    let k = key(1);
    let mut r = routes(0, &k);
    r.insert(
        "/desktop/beta/macos-aarch64.json".to_owned(),
        (302, Vec::new()),
    );
    let h = host(r, false);
    let got = check(h.addr.port(), &h.ca, trusted(&k), Duration::from_secs(5))
        .fetch(Channel::Beta, Platform::MacosAarch64)
        .await;
    assert!(matches!(got, Err(CheckError::Status(302))), "{got:?}");
    assert_eq!(h.requests.lock().unwrap().len(), 1, "not followed");

    let mut r = routes(0, &k);
    r.insert(
        "/desktop/beta/macos-aarch64.json".to_owned(),
        (200, vec![b' '; 1024 * 1024]),
    );
    let h = host(r, false);
    let got = check(h.addr.port(), &h.ca, trusted(&k), Duration::from_secs(5))
        .fetch(Channel::Beta, Platform::MacosAarch64)
        .await;
    assert!(matches!(got, Err(CheckError::TooLarge)), "{got:?}");
}

#[tokio::test]
async fn an_offline_check_retries_later_and_never_blocks() {
    let k = key(1);
    // Nothing listening: refused at once.
    let started = Instant::now();
    let r = check(free_port(), &[], trusted(&k), Duration::from_secs(5))
        .fetch(Channel::Beta, Platform::MacosAarch64)
        .await;
    assert!(matches!(r, Err(CheckError::Unreachable(_))), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(5));
    // A host that accepts and never answers: given up at the timeout.
    let h = host(Routes::new(), true);
    let started = Instant::now();
    let r = check(
        h.addr.port(),
        &h.ca,
        trusted(&k),
        Duration::from_millis(500),
    )
    .fetch(Channel::Beta, Platform::MacosAarch64)
    .await;
    assert!(matches!(r, Err(CheckError::Unreachable(_))), "{r:?}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    // Either way, the next check is a while off, not a busy loop.
    assert_eq!(
        Schedule::default().after_failure(),
        Duration::from_secs(10 * 60)
    );
}
