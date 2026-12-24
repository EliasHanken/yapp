//! The files kept beside the cache (attachments, stickers, emoji, profile pictures), until
//! signing out deletes them. A download or an upload still on its way then may end after
//! that: from then on nothing is written.

use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use crate::downloaded;
use crate::error::{ClientError, Result};

/// Writes them. Clones share one end.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeptFiles {
    ended: Arc<RwLock<bool>>,
}

impl KeptFiles {
    /// Write `bytes` to `path` as a downloaded file ([`downloaded::write`]), making its
    /// directory if needed. [`ClientError::Closed`] after [`end`](Self::end).
    pub(crate) async fn write(&self, path: &Path, bytes: Vec<u8>) -> Result<()> {
        let path = path.to_owned();
        self.unless_ended(move || {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            Ok(downloaded::write(&path, &bytes[..])?)
        })
        .await
    }

    /// Run `write`, or answer [`ClientError::Closed`] after [`end`](Self::end).
    pub(crate) async fn unless_ended(
        &self,
        write: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let ended = self.ended.clone();
        // One job under one lock: a caller that gives up doesn't stop a write, so `end`
        // has to be able to wait for it.
        let writing = tokio::task::spawn_blocking(move || {
            let ended = ended.read().unwrap_or_else(PoisonError::into_inner);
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
            *ended.write().unwrap_or_else(PoisonError::into_inner) = true;
        });
        if ending.await.is_err() {
            tracing::warn!("waiting for files being written failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_is_written_whole_and_after_the_end_none_is() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("in/one"), dir.path().join("in/two"));
        let files = KeptFiles::default();
        files.write(&one, b"1".to_vec()).await.unwrap();
        assert_eq!(std::fs::read(&one).unwrap(), b"1");
        files.end().await;
        std::fs::remove_dir_all(dir.path().join("in")).unwrap();
        let late = files.clone().write(&two, b"2".to_vec()).await;
        assert!(matches!(late, Err(ClientError::Closed)), "{late:?}");
        assert!(!dir.path().join("in").exists(), "not even the directory");
    }
}
