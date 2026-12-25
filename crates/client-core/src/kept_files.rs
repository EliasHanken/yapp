//! The files kept beside the cache (attachments, stickers, emoji, profile pictures), until
//! signing out deletes them. A download or an upload still on its way then may end after
//! that: from then on nothing is written.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::downloaded;
use crate::error::{ClientError, Result};

/// Writes them, one at a time. Clones share one end.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeptFiles {
    ended: Arc<Mutex<bool>>,
}

impl KeptFiles {
    /// The file at `path`; if there's none, what `fetch` brings is written there first, as a
    /// downloaded file ([`downloaded::write`]). One that's there is never replaced: what was
    /// found out about it stays true. Whoever asks at the same time fetches it too, rather
    /// than wait for a download that may be stuck, and the first to arrive is kept.
    /// [`ClientError::Closed`] after [`end`](Self::end).
    pub(crate) async fn get<B: AsRef<[u8]> + Send + 'static>(
        &self,
        path: PathBuf,
        fetch: impl Future<Output = Result<B>>,
    ) -> Result<PathBuf> {
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
        let bytes = fetch.await?;
        self.unless_ended(move || {
            if path.try_exists()? {
                return Ok(path);
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            downloaded::write(&path, bytes.as_ref())?;
            Ok(path)
        })
        .await
    }

    /// Run `write`, or answer [`ClientError::Closed`] after [`end`](Self::end).
    pub(crate) async fn unless_ended<T: Send + 'static>(
        &self,
        write: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let ended = self.ended.clone();
        // One job under one lock: a caller that gives up doesn't stop a write, so `end`
        // has to be able to wait for it, and so has the next to write there.
        let writing = tokio::task::spawn_blocking(move || {
            let ended = ended.lock().unwrap_or_else(PoisonError::into_inner);
            if *ended {
                return Err(ClientError::Closed);
            }
            write()
        });
        writing.await.map_err(|_| ClientError::Closed)?
    }

    /// Write nothing more. Returns once what was being written is.
    pub(crate) async fn end(&self) {
        let ended = self.ended.clone();
        let ending = tokio::task::spawn_blocking(move || {
            *ended.lock().unwrap_or_else(PoisonError::into_inner) = true;
        });
        if ending.await.is_err() {
            tracing::warn!("waiting for files being written failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn brings(bytes: &[u8]) -> Result<Vec<u8>> {
        Ok(bytes.to_vec())
    }

    #[tokio::test]
    async fn a_file_is_written_whole_and_after_the_end_none_is() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("in/one"), dir.path().join("in/two"));
        let files = KeptFiles::default();
        assert_eq!(files.get(one.clone(), brings(b"1")).await.unwrap(), one);
        assert_eq!(std::fs::read(&one).unwrap(), b"1");
        files.end().await;
        std::fs::remove_dir_all(dir.path().join("in")).unwrap();
        let late = files.clone().get(two, brings(b"2")).await;
        assert!(matches!(late, Err(ClientError::Closed)), "{late:?}");
        assert!(!dir.path().join("in").exists(), "not even the directory");
    }

    #[tokio::test]
    async fn nobody_waits_for_anothers_download_and_the_first_file_stays() {
        let dir = tempfile::tempdir().unwrap();
        let files = KeptFiles::default();
        for ends in ["comes late", "fails", "given up"] {
            let path = dir.path().join(ends);
            let (arrives, on_its_way) = tokio::sync::oneshot::channel::<Result<Vec<u8>>>();
            let stuck = files.get(path.clone(), async { on_its_way.await.unwrap() });
            let mut stuck = Box::pin(stuck);
            for _ in 0..5 {
                assert!(futures_util::poll!(stuck.as_mut()).is_pending());
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            if ends == "given up" {
                drop(stuck);
                files.get(path.clone(), brings(b"1")).await.unwrap();
            } else {
                files.get(path.clone(), brings(b"1")).await.unwrap();
                let late = ends == "comes late";
                let end = if late {
                    brings(b"2").await
                } else {
                    Err(ClientError::NotFound)
                };
                arrives.send(end).unwrap();
                assert_eq!(stuck.await.is_ok(), late, "{ends}");
            }
            assert_eq!(std::fs::read(&path).unwrap(), b"1", "{ends}");
        }
        // One that failed is fetched again.
        let other = dir.path().join("other");
        let failed: Result<Vec<u8>> = Err(ClientError::NotFound);
        let failed = files.get(other.clone(), async { failed });
        assert!(failed.await.is_err());
        files.get(other.clone(), brings(b"3")).await.unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"3");
    }
}
