//! The update check (beta slice 3, step 3; ADR-0018 decision 6, T57): a plain GET of the
//! manifest and its signature, with nothing that identifies the person or device, read
//! only if our key signed it. A check that fails returns at once or at its timeout, and
//! only delays the next one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "update_host/mod.rs"]
mod update_host;

use std::net::TcpListener;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use update_host::{Host, Reply, Routes, Script, host, host_script};
use yapp_client_core::updater::{CheckError, UpdateCheck, UpdateCheckConfig};
use yapp_updater::{
    Channel, ManifestError, Platform, PublicKey, Schedule, TrustedKeys, UpdateSource,
};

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
    manifest_with(port, 7)
}

fn manifest_with(port: u16, serial: u64) -> Vec<u8> {
    format!(
        r#"{{"channel":"beta","platform":"macos-aarch64","version":"1.4.0","serial":{serial},"issued":"2026-12-20T11:00:00Z","expires":"2026-12-27T11:00:00Z","url":"https://localhost:{port}/desktop/YAPP-1.4.0-macos-aarch64.dmg","size":4,"sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}}"#
    )
    .into_bytes()
}

/// The manifest and its signature by `signer`, at the paths the app asks for.
fn routes(port: u16, signer: &Ed25519KeyPair) -> Routes {
    let body = manifest(port);
    let sig = STANDARD.encode(signer.sign(&body).as_ref());
    Routes::from([
        (
            "/desktop/beta/macos-aarch64.json".to_owned(),
            Reply::ok(body),
        ),
        (
            "/desktop/beta/macos-aarch64.json.sig".to_owned(),
            Reply::ok(format!("{sig}\n")),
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
        Reply::status(302),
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
        Reply::ok(vec![b' '; 1024 * 1024]),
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

#[tokio::test]
async fn checks_never_resume_a_tls_session() {
    // A resumed session would let the update host link checks made from different
    // addresses (T57): every connection is a full handshake.
    let k = key(1);
    let h = serving(&k);
    let c = check(h.addr.port(), &h.ca, trusted(&k), Duration::from_secs(5));
    c.fetch(Channel::Beta, Platform::MacosAarch64)
        .await
        .unwrap();
    c.fetch(Channel::Beta, Platform::MacosAarch64)
        .await
        .unwrap();
    let kinds = h.handshakes.lock().unwrap().clone();
    assert_eq!(
        kinds.len(),
        4,
        "a connection per request, none kept: {kinds:?}"
    );
    assert!(
        kinds.iter().all(|k| *k == rustls::HandshakeKind::Full),
        "{kinds:?}"
    );
}

const MANIFEST: &str = "/desktop/beta/macos-aarch64.json";
const SIGNATURE: &str = "/desktop/beta/macos-aarch64.json.sig";

fn sig(k: &Ed25519KeyPair, body: &[u8]) -> Reply {
    Reply::ok(STANDARD.encode(k.sign(body).as_ref()))
}

#[tokio::test]
async fn a_manifest_published_between_the_two_requests_is_read_on_a_second_try() {
    // The old manifest, then the new one's signature (published meanwhile): a mismatch
    // that isn't tampering. The second try reads the new pair.
    let k = key(1);
    let (old, new) = (manifest_with(443, 7), manifest_with(443, 8));
    let h = host_script(
        Script::from([
            (
                MANIFEST.to_owned(),
                vec![Reply::ok(old), Reply::ok(new.clone())],
            ),
            (SIGNATURE.to_owned(), vec![sig(&k, &new)]),
        ]),
        false,
    );
    let m = check(h.addr.port(), &h.ca, trusted(&k), Duration::from_secs(5))
        .fetch(Channel::Beta, Platform::MacosAarch64)
        .await
        .unwrap();
    assert_eq!(m.serial, 8);
    assert_eq!(h.requests.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn a_manifest_that_keeps_changing_is_retried_later_not_called_tampering() {
    let k = key(1);
    let (m7, m8, m9) = (
        manifest_with(443, 7),
        manifest_with(443, 8),
        manifest_with(443, 9),
    );
    let h = host_script(
        Script::from([
            (MANIFEST.to_owned(), vec![Reply::ok(m7), Reply::ok(m8)]),
            (SIGNATURE.to_owned(), vec![sig(&k, &m9)]),
        ]),
        false,
    );
    let r = check(h.addr.port(), &h.ca, trusted(&k), Duration::from_secs(5))
        .fetch(Channel::Beta, Platform::MacosAarch64)
        .await;
    assert_eq!(r, Err(CheckError::Changing));
}

#[tokio::test]
async fn a_signature_that_stays_wrong_is_still_refused_after_a_second_try() {
    let h = serving(&key(2));
    let r = check(
        h.addr.port(),
        &h.ca,
        trusted(&key(1)),
        Duration::from_secs(5),
    )
    .fetch(Channel::Beta, Platform::MacosAarch64)
    .await;
    assert_eq!(r, Err(CheckError::Manifest(ManifestError::NotOurSignature)));
    assert_eq!(
        h.requests.lock().unwrap().len(),
        4,
        "asked twice before saying so"
    );
}
