//! Where per-account local data lives.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use url::Url;
use yapp_domain::UserId;

/// Directory for one instance origin: `data_dir/instances/<first 16 hex of sha256(origin)>`.
///
/// The origin is hashed so paths reveal neither the instance nor any username.
pub fn instance_dir(data_dir: &Path, origin: &Url) -> PathBuf {
    let hex: String = origin_digest(origin)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    data_dir.join("instances").join(hex)
}

/// The SHA-256 of `origin`.
pub(crate) fn origin_digest(origin: &Url) -> [u8; 32] {
    Sha256::digest(origin.origin().ascii_serialization().as_bytes()).into()
}

/// Cache database for one (instance origin, user) pair (ADR-0005, threat model T9).
pub fn cache_path(data_dir: &Path, origin: &Url, user: UserId) -> PathBuf {
    cache_path_in(&instance_dir(data_dir, origin), user)
}

/// The same, in the instance's directory `dir`. All that an account keeps there has a name
/// that starts with its id: that's how it's found and deleted ([`crate::kept_here`]).
pub(crate) fn cache_path_in(dir: &Path, user: UserId) -> PathBuf {
    dir.join(format!("{user}.sqlite3"))
}

/// Where an account's downloaded and sent files are kept, beside its cache.
pub fn attachments_dir(cache_path: &Path) -> PathBuf {
    let stem = cache_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    cache_path.with_file_name(format!("{stem}-attachments"))
}
