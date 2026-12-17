//! Keys, manifests and signatures for the tests: what the release side makes.
#![allow(dead_code)]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;
use yapp_updater::{Installed, PublicKey, TrustedKeys, UpdateSource};

/// A key pair from a fixed seed, so every run signs the same way.
pub fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("a seed")
}

pub fn public(k: &Ed25519KeyPair) -> PublicKey {
    PublicKey::from_base64(&STANDARD.encode(k.public_key().as_ref())).expect("32 bytes")
}

/// The app's keys: `current` and, if any, `next`.
pub fn trusted(current: &Ed25519KeyPair, next: Option<&Ed25519KeyPair>) -> TrustedKeys {
    TrustedKeys::new(public(current), next.map(public))
}

/// The base64 signature `k` makes over `bytes`, as the `.sig` file holds it.
pub fn sign(k: &Ed25519KeyPair, bytes: &[u8]) -> String {
    STANDARD.encode(k.sign(bytes).as_ref())
}

pub const NOW: OffsetDateTime = datetime!(2026-12-20 12:00 UTC);

pub fn source() -> UpdateSource {
    UpdateSource::new("https://updates.example.org/desktop/").expect("an https base")
}

/// A good manifest: beta, macOS, version `version`, serial `serial`, issued an hour
/// before [`NOW`] and expiring a week after.
pub fn manifest(version: &str, serial: u64) -> Value {
    json!({
        "channel": "beta",
        "platform": "macos-aarch64",
        "version": version,
        "serial": serial,
        "issued": "2026-12-20T11:00:00Z",
        "expires": "2026-12-27T11:00:00Z",
        "url": format!("https://updates.example.org/desktop/YAPP-{version}-macos-aarch64.dmg"),
        "size": 34_400_000,
        "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    })
}

/// `v` as the exact bytes the release side signs.
pub fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(v).expect("json")
}

pub fn installed(version: &str) -> Installed {
    Installed {
        version: version.parse().expect("semver"),
        channel: yapp_updater::Channel::Beta,
        platform: yapp_updater::Platform::MacosAarch64,
    }
}
