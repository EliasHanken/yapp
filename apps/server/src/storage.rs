//! Object storage (ADR-0011): where uploaded files' bytes live. Callers see a narrow
//! interface (put, open, delete), so an S3-compatible backend can join the local-disk
//! one without touching them.
//!
//! An upload is written to a staging file first and passed to a *screen* before it is
//! stored: type and size checks now, a malware scan later. A screened-out or too large
//! upload never becomes an object.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use futures_util::{Stream, StreamExt as _};
use tokio::io::AsyncWriteExt as _;

/// Where objects live.
pub enum ObjectStore {
    /// Files under a directory on this machine (single-machine self-hosting).
    Local { root: PathBuf },
}

/// How much an upload may send, and how long it may pause between chunks (so a client
/// trickling bytes can't hold a connection and a staging file open forever).
#[derive(Debug, Clone, Copy)]
pub struct PutLimits {
    pub max_bytes: u64,
    pub idle: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum PutError {
    #[error("upload exceeds {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("upload stalled")]
    Idle,
    #[error("upload interrupted: {0}")]
    Body(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl ObjectStore {
    pub fn local(root: impl Into<PathBuf>) -> Self {
        ObjectStore::Local { root: root.into() }
    }

    /// Store `body` as `key`, after `screen` has seen the complete file and its size.
    /// Returns what the screen returned. However this ends (error, refusal, or the
    /// caller dropping it midway), nothing is left behind but a stored object.
    pub async fn put<S, E, T>(
        &self,
        key: &str,
        body: S,
        limits: PutLimits,
        screen: impl FnOnce(&Path, u64) -> T + Send + 'static,
    ) -> Result<T, PutError>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
        T: Send + 'static,
    {
        let ObjectStore::Local { root } = self;
        let staging = Staging(root.join("incoming").join(format!("{key}.part")));
        let size = stage(&staging.0, body, limits).await?;
        let path = staging.0.clone();
        let screened = tokio::task::spawn_blocking(move || screen(&path, size))
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
        let dest = object_path(root, key);
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::rename(&staging.0, &dest).await?;
        Ok(screened)
    }

    /// Remove staging files older than `older_than`: left by a crash mid-upload.
    /// Returns how many.
    pub async fn sweep_staging(&self, older_than: Duration) -> io::Result<usize> {
        let ObjectStore::Local { root } = self;
        let mut dir = match tokio::fs::read_dir(root.join("incoming")).await {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let cutoff = SystemTime::now() - older_than;
        let mut removed = 0;
        while let Some(entry) = dir.next_entry().await? {
            let modified = entry.metadata().await?.modified()?;
            if modified <= cutoff && tokio::fs::remove_file(entry.path()).await.is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// The object's bytes, or `None` if there is no such object.
    pub async fn open(&self, key: &str) -> io::Result<Option<tokio::fs::File>> {
        let ObjectStore::Local { root } = self;
        match tokio::fs::File::open(object_path(root, key)).await {
            Ok(f) => Ok(Some(f)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// [`Self::open`], for code already on a blocking thread (writing an export).
    pub fn open_blocking(&self, key: &str) -> io::Result<Option<std::fs::File>> {
        let ObjectStore::Local { root } = self;
        match std::fs::File::open(object_path(root, key)) {
            Ok(f) => Ok(Some(f)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Remove the object; removing one that isn't there is fine.
    pub async fn delete(&self, key: &str) -> io::Result<()> {
        let ObjectStore::Local { root } = self;
        match tokio::fs::remove_file(object_path(root, key)).await {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// Spread objects over 256 directories by the key's first two characters.
fn object_path(root: &Path, key: &str) -> PathBuf {
    let shard = key.get(..2).unwrap_or("__");
    root.join("objects").join(shard).join(key)
}

/// A staging file, removed when dropped unless it was renamed away (then removing it
/// finds nothing). Dropping covers every early return and a cancelled upload alike.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        match std::fs::remove_file(&self.0) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(error = %e, path = %self.0.display(), "removing a staging file failed");
            }
            _ => {}
        }
    }
}

async fn stage<S, E>(path: &Path, mut body: S, limits: PutLimits) -> Result<u64, PutError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut file = tokio::fs::File::create(path).await?;
    let mut size: u64 = 0;
    loop {
        let next = tokio::time::timeout(limits.idle, body.next())
            .await
            .map_err(|_| PutError::Idle)?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| PutError::Body(e.to_string()))?;
        size += chunk.len() as u64;
        if size > limits.max_bytes {
            return Err(PutError::TooLarge {
                limit: limits.max_bytes,
            });
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn limits() -> PutLimits {
        PutLimits {
            max_bytes: 1 << 20,
            idle: Duration::from_millis(100),
        }
    }

    /// One chunk, then nothing: a client that stopped sending.
    fn stalled() -> impl Stream<Item = Result<Bytes, std::convert::Infallible>> + Unpin {
        futures_util::stream::iter([Ok(Bytes::from_static(b"part of a file"))])
            .chain(futures_util::stream::pending())
    }

    fn staged(root: &Path) -> usize {
        std::fs::read_dir(root.join("incoming"))
            .map(|d| d.count())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn an_upload_abandoned_midway_leaves_no_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectStore::local(dir.path());
        let put = store.put(
            "k1",
            stalled(),
            PutLimits {
                idle: Duration::from_secs(60),
                ..limits()
            },
            |_, _| (),
        );
        // The request is dropped (client gone, or request timeout) while still uploading.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), put)
                .await
                .is_err()
        );
        assert_eq!(staged(dir.path()), 0);
    }

    #[tokio::test]
    async fn a_client_that_stops_sending_is_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectStore::local(dir.path());
        let put = store.put("k2", stalled(), limits(), |_, _| ());
        let result = tokio::time::timeout(Duration::from_secs(5), put)
            .await
            .expect("cut off");
        assert!(matches!(result, Err(PutError::Idle)), "{result:?}");
        assert_eq!(staged(dir.path()), 0);
    }

    #[tokio::test]
    async fn stale_staging_files_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectStore::local(dir.path());
        std::fs::create_dir_all(dir.path().join("incoming")).unwrap();
        std::fs::write(dir.path().join("incoming/left.part"), b"x").unwrap();
        assert_eq!(
            store
                .sweep_staging(Duration::from_secs(3600))
                .await
                .unwrap(),
            0,
            "too new"
        );
        assert_eq!(store.sweep_staging(Duration::ZERO).await.unwrap(), 1);
        assert_eq!(staged(dir.path()), 0);
    }
}
