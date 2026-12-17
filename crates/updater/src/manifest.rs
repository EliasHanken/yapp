//! The manifest (ADR-0018 decision 1): one JSON file per channel and platform,
//! `<channel>/<platform>.json`, signed by the founder's offline key with a detached
//! ed25519 signature over its exact bytes (`<channel>/<platform>.json.sig`, base64).
//!
//! Signed and strict: unknown fields and values are refused, not skipped (unlike the
//! server's API, ADR-0007), since a field this build doesn't know could change what an
//! update means.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use semver::Version;
use serde::{Deserialize, Deserializer};
use time::{Duration, OffsetDateTime};
use url::Url;

use crate::keys::TrustedKeys;

/// The largest download a manifest may announce. The macOS disk image is about 34 MB
/// (beta slice 2), so this leaves room to grow and still bounds what a hostile manifest
/// could make the app fetch (T57).
pub const MAX_DOWNLOAD_BYTES: u64 = 200 * 1024 * 1024;

/// The longest a manifest may be trusted: an attacker who replays a stale one (a freeze
/// attack) can hold an app back at most this long, and then the app says its update
/// information has expired.
pub const MAX_LIFETIME: Duration = Duration::days(14);

/// How far a manifest's `issued` may be ahead of the app's clock, for clocks a little
/// off. Further ahead, it was signed on a clock that ran ahead, and would hold apps back
/// for longer than [`MAX_LIFETIME`].
pub const CLOCK_SKEW: Duration = Duration::days(1);

/// Which releases a person follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Stable,
    Beta,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }
}

/// What a build runs on, as release assets name it (`YAPP-<version>-<platform>.…`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
pub enum Platform {
    #[serde(rename = "macos-aarch64")]
    MacosAarch64,
    #[serde(rename = "windows-x86_64")]
    WindowsX86_64,
    #[serde(rename = "linux-x86_64")]
    LinuxX86_64,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::MacosAarch64 => "macos-aarch64",
            Platform::WindowsX86_64 => "windows-x86_64",
            Platform::LinuxX86_64 => "linux-x86_64",
        }
    }

    /// The platform this build is for, if releases are made for it.
    pub fn this() -> Option<Platform> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some(Platform::MacosAarch64),
            ("windows", "x86_64") => Some(Platform::WindowsX86_64),
            ("linux", "x86_64") => Some(Platform::LinuxX86_64),
            _ => None,
        }
    }
}

/// A SHA-256 digest, written as 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sha256(pub(crate) [u8; 32]);

impl std::fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sha256(")?;
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        f.write_str(")")
    }
}

impl Sha256 {
    /// A digest written as 64 lowercase hex digits, as manifests carry it.
    pub fn from_hex(text: &str) -> Option<Sha256> {
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return None;
        }
        let nibble = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        let mut out = [0u8; 32];
        for (byte, [high, low]) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = (nibble(*high)? << 4) | nibble(*low)?;
        }
        Some(Sha256(out))
    }
}

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Sha256::from_hex(&text)
            .ok_or_else(|| serde::de::Error::custom("a SHA-256 is 64 lowercase hex digits"))
    }
}

/// A manifest whose signature checked out and whose fields are well formed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub channel: Channel,
    pub platform: Platform,
    /// The version it offers.
    pub version: Version,
    /// Counts up with every manifest signed for this channel and platform; an app
    /// refuses one below the highest it has seen (a replay).
    pub serial: u64,
    #[serde(with = "time::serde::rfc3339")]
    pub issued: OffsetDateTime,
    /// After this the manifest offers nothing (a freeze); at most [`MAX_LIFETIME`]
    /// after `issued`.
    #[serde(with = "time::serde::rfc3339")]
    pub expires: OffsetDateTime,
    /// Where the download is: on the update host, over HTTPS.
    pub url: Url,
    /// The download's exact size in bytes.
    pub size: u64,
    pub sha256: Sha256,
    /// Apps older than this can't take this update in place (say, the swap changed):
    /// they are sent to the download page instead.
    #[serde(default)]
    pub min_version: Option<Version>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("the signature isn't 64 bytes of base64")]
    BadSignature,
    #[error("the manifest isn't signed by the app's update key")]
    NotOurSignature,
    #[error("the manifest is malformed: {0}")]
    Malformed(String),
    #[error("the manifest must expire after it's issued, and within 14 days")]
    LivesTooLong,
    #[error("the download isn't over HTTPS")]
    NotHttps,
    #[error("the download's size is zero or over the limit")]
    BadSize,
}

/// Read `bytes` as a manifest if `signature` (base64, as the `.sig` file holds it) is
/// one of `keys`' over exactly those bytes. Nothing is parsed before the signature is
/// checked.
pub fn verify(
    bytes: &[u8],
    signature: &str,
    keys: &TrustedKeys,
) -> Result<Manifest, ManifestError> {
    let signature = STANDARD
        .decode(signature.trim())
        .map_err(|_| ManifestError::BadSignature)?;
    if signature.len() != 64 {
        return Err(ManifestError::BadSignature);
    }
    if !keys.signed(bytes, &signature) {
        return Err(ManifestError::NotOurSignature);
    }
    let m: Manifest =
        serde_json::from_slice(bytes).map_err(|e| ManifestError::Malformed(e.to_string()))?;
    if m.expires <= m.issued || m.expires - m.issued > MAX_LIFETIME {
        return Err(ManifestError::LivesTooLong);
    }
    if m.url.scheme() != "https" {
        return Err(ManifestError::NotHttps);
    }
    if m.size == 0 || m.size > MAX_DOWNLOAD_BYTES {
        return Err(ManifestError::BadSize);
    }
    Ok(m)
}
