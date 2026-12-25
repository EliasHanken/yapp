//! Object storage (ADR-0011): where uploaded files' bytes live. Callers see a narrow
//! interface (receive and keep, open, delete), so an S3-compatible backend can join the local-disk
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

mod replacing;
pub use replacing::Replacing;

/// Where objects live.
#[derive(Debug, Clone)]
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

    /// Take in `body` and show the file, complete, to `screen` with its size. What `screen`
    /// lets through can be stored as `key`: [`Received::keep`]. However this ends (error,
    /// refusal, or the caller dropping it midway), nothing is stored.
    pub async fn receive<S, E, T, R, F>(
        &self,
        key: &str,
        body: S,
        limits: PutLimits,
        screen: impl FnOnce(PathBuf, u64) -> F + Send,
    ) -> Result<Received<T>, R>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
        T: Send + 'static,
        R: From<PutError> + Send + 'static,
        F: Future<Output = Result<T, R>> + Send,
    {
        let ObjectStore::Local { root } = self;
        let path = root.join("incoming").join(format!("{key}.part"));
        let (file, staging) = staging_file(path).await.map_err(PutError::Io)?;
        let size = stage(file, body, limits).await?;
        let screened = screen(staging.path.clone(), size).await?;
        Ok(Received {
            staging,
            object: object_path(root, key),
            screened,
        })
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

    /// Where the object's file is, for whoever runs the server.
    pub fn path(&self, key: &str) -> PathBuf {
        let ObjectStore::Local { root } = self;
        object_path(root, key)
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

/// An upload that passed its screen, not stored yet. Dropped, it's gone.
pub struct Received<T> {
    staging: RemovedOnDrop,
    object: PathBuf,
    screened: T,
}

impl<T: Send + 'static> Received<T> {
    /// What the screen found.
    pub fn screened(&self) -> &T {
        &self.screened
    }

    /// Store it and `record` what the screen found, as nothing else would find a stored
    /// file that has no row. Both happen in a task of their own, so a client hanging up
    /// now can't come between them; if `record` fails, the file is removed again.
    pub async fn keep<U, R, F>(self, record: impl FnOnce(T) -> F + Send + 'static) -> Result<U, R>
    where
        U: Send + 'static,
        R: From<PutError> + Send + 'static,
        F: Future<Output = Result<U, R>> + Send,
    {
        let Received {
            staging,
            object,
            screened,
        } = self;
        let kept = tokio::spawn(async move {
            let mut object = RemovedOnDrop::new(object);
            store(&staging.path, &object.path)
                .await
                .map_err(PutError::Io)?;
            let recorded = record(screened).await?;
            object.stays = true;
            Ok(recorded)
        });
        kept.await.map_err(|e| PutError::Io(io::Error::other(e)))?
    }
}

async fn store(staged: &Path, object: &Path) -> io::Result<()> {
    if let Some(dir) = object.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::rename(staged, object).await
}

/// A file removed when this is dropped, unless it `stays` or was renamed away (then
/// removing it finds nothing). Dropping covers every early return, a panic and a
/// cancelled upload alike.
struct RemovedOnDrop {
    path: PathBuf,
    stays: bool,
}

impl RemovedOnDrop {
    fn new(path: PathBuf) -> Self {
        RemovedOnDrop { path, stays: false }
    }
}

impl Drop for RemovedOnDrop {
    fn drop(&mut self) {
        if self.stays {
            return;
        }
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(error = %e, path = %self.path.display(), "removing an upload failed");
            }
            _ => {}
        }
    }
}

/// A new file at `path`, and what removes it again. Both are made on the thread that makes
/// the file: an upload dropped while that still waits its turn leaves both to be dropped
/// there, where removing it before it exists would leave it behind.
async fn staging_file(path: PathBuf) -> io::Result<(std::fs::File, RemovedOnDrop)> {
    tokio::task::spawn_blocking(move || {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::File::create(&path)?;
        Ok((file, RemovedOnDrop::new(path)))
    })
    .await
    .map_err(io::Error::other)?
}

/// Write `body` to `file`: how much it was.
async fn stage<S, E>(file: std::fs::File, mut body: S, limits: PutLimits) -> Result<u64, PutError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut file = tokio::fs::File::from_std(file);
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
        let received = store.receive(
            "k1",
            stalled(),
            PutLimits {
                idle: Duration::from_secs(60),
                ..limits()
            },
            |_, _| async { Ok::<_, PutError>(()) },
        );
        // The request is dropped (client gone, or request timeout) while still uploading.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), received)
                .await
                .is_err()
        );
        // On a slow machine its file may still be being made, on a thread of its own: then
        // that removes it.
        let gone = async {
            while staged(dir.path()) > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let gone = tokio::time::timeout(Duration::from_secs(20), gone).await;
        assert!(gone.is_ok(), "its file stays");
    }

    /// Its file is made on a thread of its own, which can be after the upload was dropped.
    #[test]
    fn an_upload_abandoned_before_its_file_is_made_leaves_none() {
        // One such thread, so what keeps it busy decides what waits.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        // Given up at the first thing it waits for there, at the second, and so on.
        for steps in 0..4 {
            let dir = tempfile::tempdir().unwrap();
            let store = ObjectStore::local(dir.path());
            runtime.block_on(async {
                let patient = PutLimits {
                    idle: Duration::from_secs(60),
                    ..limits()
                };
                let upload = store.receive("k", stalled(), patient, |_, _| async {
                    Ok::<_, PutError>(())
                });
                let mut upload = std::pin::pin!(Some(upload));
                for step in 0..=steps {
                    let (go, wait) = std::sync::mpsc::channel::<()>();
                    let busy = tokio::task::spawn_blocking(move || wait.recv());
                    let polled = futures_util::poll!(upload.as_mut().as_pin_mut().unwrap());
                    assert!(polled.is_pending());
                    if step == steps {
                        upload.set(None);
                    }
                    drop(go);
                    let _ = busy.await.unwrap();
                    // Whatever waited behind it has run once this has.
                    tokio::task::spawn_blocking(|| ()).await.unwrap();
                }
            });
            assert_eq!(staged(dir.path()), 0, "given up after {steps} steps");
        }
    }

    #[tokio::test]
    async fn a_client_that_stops_sending_is_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectStore::local(dir.path());
        let received = store.receive("k2", stalled(), limits(), |_, _| async {
            Ok::<_, PutError>(())
        });
        let result = tokio::time::timeout(Duration::from_secs(5), received)
            .await
            .expect("cut off");
        assert!(matches!(result, Err(PutError::Idle)));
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
