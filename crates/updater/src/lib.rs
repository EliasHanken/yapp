//! The desktop app's update checks (ADR-0018), as pure logic: no network, no files.
//!
//! 1. [`verify`] reads a manifest only if its bytes carry an ed25519 signature by one of
//!    the keys compiled into the app ([`TrustedKeys`]: current and next).
//! 2. [`decide`] turns a verified manifest into an [`Outcome`], refusing one for another
//!    channel or platform, a replayed one (its serial below the highest seen for that
//!    channel and platform, [`Serials`]), an expired one, or one whose download isn't on
//!    the update host. It never offers a version older than, or equal to, the one
//!    running.
//! 3. [`DownloadCheck`] checks the download as it arrives: no more than the signed size,
//!    and the signed SHA-256 at the end.
//! 4. [`Schedule`] says when to check next: a failed check only delays.
//!
//! Fetching, storing the serials, and swapping the app are the caller's (client-core
//! and the desktop app), so this crate can be tested without a network.

mod decide;
mod download;
mod keys;
mod manifest;
mod schedule;

pub use decide::{Installed, Outcome, Refusal, Serials, Update, UpdateSource, decide};
pub use download::{DownloadCheck, DownloadError};
pub use keys::{PublicKey, PublicKeyError, TrustedKeys};
pub use manifest::{
    CLOCK_SKEW, Channel, MAX_DOWNLOAD_BYTES, MAX_LIFETIME, Manifest, ManifestError, Platform,
    Sha256, verify,
};
pub use schedule::Schedule;
/// Versions, as manifests and the running app name them.
pub use semver::Version;
