//! Object storage (ADR-0011): where uploaded files' bytes live. Callers see a narrow
//! interface (put, open, delete), so an S3-compatible backend can join the local-disk
//! one without touching them.
//!
//! An upload is written to a staging file first and passed to a *screen* before it is
//! stored: type and size checks now, a malware scan later. A screened-out or too large
//! upload never becomes an object.

use std::io;
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use futures_util::{Stream, StreamExt as _};
use tokio::io::AsyncWriteExt as _;

/// Where objects live.
pub enum ObjectStore {
    /// Files under a directory on this machine (single-machine self-hosting).
    Local { root: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub enum PutError {
    #[error("upload exceeds {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("upload interrupted: {0}")]
    Body(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl ObjectStore {
    pub fn local(root: impl Into<PathBuf>) -> Self {
        ObjectStore::Local { root: root.into() }
    }

    /// Store `body` (at most `limit` bytes) as `key`, after `screen` has seen the
    /// complete file and its size. Returns what the screen returned.
    pub async fn put<S, E, T>(
        &self,
        key: &str,
        body: S,
        limit: u64,
        screen: impl FnOnce(&Path, u64) -> T + Send + 'static,
    ) -> Result<T, PutError>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
        T: Send + 'static,
    {
        let ObjectStore::Local { root } = self;
        let staging = root.join("incoming").join(format!("{key}.part"));
        let result = stage(&staging, body, limit).await;
        let size = match result {
            Ok(size) => size,
            Err(e) => {
                let _ = tokio::fs::remove_file(&staging).await;
                return Err(e);
            }
        };
        let path = staging.clone();
        let screened = tokio::task::spawn_blocking(move || screen(&path, size))
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
        let dest = object_path(root, key);
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::rename(&staging, &dest).await?;
        Ok(screened)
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

async fn stage<S, E>(path: &Path, mut body: S, limit: u64) -> Result<u64, PutError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut file = tokio::fs::File::create(path).await?;
    let mut size: u64 = 0;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| PutError::Body(e.to_string()))?;
        size += chunk.len() as u64;
        if size > limit {
            return Err(PutError::TooLarge { limit });
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(size)
}
