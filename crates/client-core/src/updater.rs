//! The update check and the download (beta slice 3, steps 3 and 4; ADR-0018 decisions
//! 3, 4 and 6, T57): fetch `<channel>/<platform>.json` and its `.json.sig` from the
//! update source and read the manifest only if our key signed it
//! ([`yapp_updater::verify`]); download an update into a fresh partial file beside the
//! target, checked as it arrives ([`yapp_updater::DownloadCheck`]) and thrown away on
//! any failure; and keep the highest serial per channel and platform on disk
//! ([`SerialStore`]).
//!
//! The requests say nothing about who asks: a plain GET with no cookie, token, feature
//! list or device id, and a User-Agent with the version only. They go over the client's
//! TLS trust, never through a proxy, never follow a redirect, and never resume a TLS
//! session or reuse a connection: a session ticket would let the update host link checks
//! //! made from different addresses. Bodies are capped, and a check that fails returns at
//! once or at its timeout; when to try again is [`yapp_updater::Schedule`]'s.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::AsyncWriteExt as _;
use yapp_updater::{
    Channel, DownloadCheck, DownloadError, Manifest, ManifestError, Platform, Serials, TrustedKeys,
    Update, UpdateSource, Version, verify,
};

use crate::error::ClientError;

/// The largest manifest read: a few hundred bytes in practice.
const MAX_MANIFEST_BYTES: usize = 16 * 1024;
/// The largest signature file read: 88 base64 characters and a newline.
const MAX_SIGNATURE_BYTES: usize = 1024;
/// A whole download (up to the signed size, at most 200 MB) may take this long; the
/// connection itself is held to the configured timeout.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// What an [`UpdateCheck`] needs.
#[derive(Debug, Clone)]
pub struct UpdateCheckConfig {
    pub source: UpdateSource,
    /// The keys compiled into the app.
    pub keys: TrustedKeys,
    /// The running app's version: the only thing the requests say about it.
    pub app_version: Version,
    /// For each request, connecting included.
    pub timeout: Duration,
    /// Certificate authorities (DER) to trust besides the system's (tests).
    pub extra_root_certs: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    /// Offline, refused, timed out, or TLS failed: try again later.
    #[error("the update host can't be reached: {0}")]
    Unreachable(String),
    #[error("the update host answered {0}")]
    Status(u16),
    #[error("the update host sent more than a manifest")]
    TooLarge,
    /// The manifest and its signature changed between requests, twice: a release being
    /// published. Not tampering; try again later.
    #[error("the update information changed during the check; it will be checked again")]
    Changing,
    #[error(transparent)]
    Manifest(#[from] ManifestError),
}

/// A manifest and its signature, as fetched.
#[derive(PartialEq, Eq)]
struct Pair {
    manifest: Vec<u8>,
    signature: Vec<u8>,
}

impl Pair {
    fn verify(&self, keys: &TrustedKeys) -> Result<Manifest, CheckError> {
        let signature =
            std::str::from_utf8(&self.signature).map_err(|_| ManifestError::BadSignature)?;
        Ok(verify(&self.manifest, signature, keys)?)
    }
}

/// Fetches and verifies manifests.
#[derive(Clone)]
pub struct UpdateCheck {
    client: reqwest::Client,
    source: UpdateSource,
    keys: TrustedKeys,
    /// One download at a time, so two can't race over the same target.
    downloading: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl UpdateCheck {
    pub fn new(config: UpdateCheckConfig) -> Result<UpdateCheck, ClientError> {
        let shared = crate::tls::client_config(&config.extra_root_certs)?;
        let mut tls = rustls::ClientConfig::clone(&shared);
        tls.resumption = rustls::client::Resumption::disabled();
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .pool_max_idle_per_host(0)
            .user_agent(format!("YAPP/{}", config.app_version))
            .timeout(config.timeout)
            .connect_timeout(config.timeout)
            // A download's whole-request limit is long (TRANSFER_TIMEOUT); a host that
            // goes silent mid-transfer is dropped after this, between any two reads.
            .read_timeout(config.timeout)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ClientError::Tls(e.to_string()))?;
        Ok(UpdateCheck {
            client,
            source: config.source,
            keys: config.keys,
            downloading: Default::default(),
        })
    }

    /// The manifest for `channel` and `platform`, if our key signed it. What it means
    /// for this app is [`yapp_updater::decide`]'s.
    ///
    /// The manifest and its signature are two requests, so a release published between
    /// them reads as a mismatch. On a mismatch both are fetched again once: a matching
    /// pair is read; a pair that changed again is [`CheckError::Changing`] (retry later);
    /// only the same bytes failing twice are [`ManifestError::NotOurSignature`].
    pub async fn fetch(
        &self,
        channel: Channel,
        platform: Platform,
    ) -> Result<Manifest, CheckError> {
        let first = self.pair(channel, platform).await?;
        match first.verify(&self.keys) {
            Err(CheckError::Manifest(ManifestError::NotOurSignature)) => {}
            other => return other,
        }
        let second = self.pair(channel, platform).await?;
        match second.verify(&self.keys) {
            Err(CheckError::Manifest(ManifestError::NotOurSignature)) if second != first => {
                Err(CheckError::Changing)
            }
            other => other,
        }
    }

    async fn pair(&self, channel: Channel, platform: Platform) -> Result<Pair, CheckError> {
        let manifest = self
            .get(
                self.source.manifest_url(channel, platform),
                MAX_MANIFEST_BYTES,
            )
            .await?;
        let signature = self
            .get(
                self.source.signature_url(channel, platform),
                MAX_SIGNATURE_BYTES,
            )
            .await?;
        Ok(Pair {
            manifest,
            signature,
        })
    }

    /// `url`'s body, if it's a 200 of at most `limit` bytes.
    async fn get(&self, url: url::Url, limit: usize) -> Result<Vec<u8>, CheckError> {
        let unreachable = |e: reqwest::Error| CheckError::Unreachable(e.to_string());
        let mut resp = self.client.get(url).send().await.map_err(unreachable)?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(CheckError::Status(resp.status().as_u16()));
        }
        if resp
            .content_length()
            .is_some_and(|n| n > u64::try_from(limit).unwrap_or(u64::MAX))
        {
            return Err(CheckError::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > limit {
                return Err(CheckError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

/// Why a download failed. Its partial file is gone either way.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DownloadFailure {
    /// The update's URL isn't under the update source (checked again here, besides in
    /// `decide`): never requested.
    #[error("the download isn't on the update host")]
    OffSource,
    #[error("the update host can't be reached: {0}")]
    Unreachable(String),
    #[error("the update host answered {0}")]
    Status(u16),
    #[error(transparent)]
    Check(#[from] DownloadError),
    #[error("the update can't be saved: {0}")]
    Disk(String),
}

impl UpdateCheck {
    /// Download `update` into `dir` (beside where it will be swapped in), as
    /// `update-<version>.download`, and return its path.
    ///
    /// The bytes go to a temporary file with a name of its own (`.update-*.part`), which
    /// is removed if the download fails or is dropped; only a whole file with the signed
    /// size and SHA-256, synced to disk, is renamed to the final name. Downloads run one
    /// at a time. A URL outside the update source is never requested.
    pub async fn download(&self, update: &Update, dir: &Path) -> Result<PathBuf, DownloadFailure> {
        if !self.source.contains(&update.url) {
            return Err(DownloadFailure::OffSource);
        }
        let _one_at_a_time = self.downloading.lock().await;
        let disk = |e: std::io::Error| DownloadFailure::Disk(e.to_string());
        remove_stale_parts(dir).await;
        // Removed on drop: a failed or cancelled download leaves nothing.
        let part = tempfile::Builder::new()
            .prefix(".update-")
            .suffix(".part")
            .tempfile_in(dir)
            .map_err(disk)?;
        self.download_to(update, part.path()).await?;
        // A version is digits, letters, dots, `-` and `+`: never a path.
        let done = dir.join(format!("update-{}.download", update.version));
        part.persist(&done).map_err(|e| disk(e.error))?;
        Ok(done)
    }

    async fn download_to(&self, update: &Update, part: &Path) -> Result<(), DownloadFailure> {
        let disk = |e: std::io::Error| DownloadFailure::Disk(e.to_string());
        let unreachable = |e: reqwest::Error| DownloadFailure::Unreachable(e.to_string());
        let mut resp = self
            .client
            .get(update.url.clone())
            .timeout(TRANSFER_TIMEOUT)
            .send()
            .await
            .map_err(unreachable)?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(DownloadFailure::Status(resp.status().as_u16()));
        }
        if resp.content_length().is_some_and(|n| n > update.size) {
            return Err(DownloadError::TooBig {
                announced: update.size,
            }
            .into());
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(part)
            .await
            .map_err(disk)?;
        let mut check = DownloadCheck::new(update);
        while let Some(chunk) = resp.chunk().await.map_err(unreachable)? {
            check.feed(&chunk)?;
            file.write_all(&chunk).await.map_err(disk)?;
        }
        check.finish()?;
        file.flush().await.map_err(disk)?;
        file.sync_all().await.map_err(disk)?;
        Ok(())
    }
}

/// Remove partial downloads an earlier run left behind (it crashed, or was killed
/// mid-download). Called with the download lock held, so none of them is in use.
async fn remove_stale_parts(dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".update-") && name.ends_with(".part") {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

/// Why the stored serials can't be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("the update serials can't be read or written: {0}")]
    Disk(String),
    /// Not read as a fresh start: that would let a replayed manifest in. The caller
    /// pauses updates and says so.
    #[error("the update serials file is damaged: {0}")]
    Damaged(String),
}

/// The highest serial per channel and platform ([`Serials`]), kept in one JSON file so it
/// survives a restart. Written whole to a temporary file and renamed over the old one.
#[derive(Debug, Clone)]
pub struct SerialStore {
    path: PathBuf,
}

impl SerialStore {
    pub fn new(path: PathBuf) -> SerialStore {
        SerialStore { path }
    }

    /// What was saved; none before the first save.
    pub fn load(&self) -> Result<Serials, StoreError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| StoreError::Damaged(e.to_string()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Serials::default()),
            Err(e) => Err(StoreError::Disk(e.to_string())),
        }
    }

    /// Write `serials` whole: to a temporary file of its own beside the store, synced,
    /// renamed over the old one, and (on Unix) the directory synced too, so a power cut
    /// can't roll the serials back and let a replayed manifest in.
    pub fn save(&self, serials: &Serials) -> Result<(), StoreError> {
        let disk = |e: std::io::Error| StoreError::Disk(e.to_string());
        let json = serde_json::to_vec(serials).map_err(|e| StoreError::Disk(e.to_string()))?;
        let dir = self
            .path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::Builder::new()
            .prefix(".update-serials-")
            .suffix(".tmp")
            .tempfile_in(dir)
            .map_err(disk)?;
        temp.write_all(&json).map_err(disk)?;
        temp.as_file().sync_all().map_err(disk)?;
        temp.persist(&self.path).map_err(|e| disk(e.error))?;
        #[cfg(unix)]
        std::fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(disk)?;
        Ok(())
    }
}
