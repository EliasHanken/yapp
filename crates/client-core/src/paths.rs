//! Where per-account local data lives.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use url::Url;
use yapp_domain::UserId;

/// Directory for one instance origin: `data_dir/instances/<first 16 hex of sha256(origin)>`.
///
/// The origin is hashed so paths reveal neither the instance nor any username.
pub fn instance_dir(data_dir: &Path, origin: &Url) -> PathBuf {
    let digest = Sha256::digest(origin.origin().ascii_serialization().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    data_dir.join("instances").join(hex)
}

/// Cache database for one (instance origin, user) pair (ADR-0005, threat model T9).
pub fn cache_path(data_dir: &Path, origin: &Url, user: UserId) -> PathBuf {
    instance_dir(data_dir, origin).join(format!("{user}.sqlite3"))
}
