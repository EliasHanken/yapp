//! Checking a download as it arrives (ADR-0018 decision 4). The caller writes the bytes
//! to a temporary file beside the app, feeds each chunk here, and throws the file away
//! on any error (or if the transfer stops): a partial download is never kept.

use ring::digest::{Context, SHA256};

use crate::decide::Update;
use crate::manifest::Sha256;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("the download is bigger than the {announced} bytes announced")]
    TooBig { announced: u64 },
    #[error("the download ended at {received} of {announced} bytes")]
    Short { received: u64, announced: u64 },
    #[error("the download's SHA-256 isn't the one signed")]
    Mismatch,
}

/// One download's running size and SHA-256.
pub struct DownloadCheck {
    announced: u64,
    sha256: Sha256,
    received: u64,
    digest: Context,
}

impl DownloadCheck {
    pub fn new(update: &Update) -> DownloadCheck {
        DownloadCheck {
            announced: update.size,
            sha256: update.sha256,
            received: 0,
            digest: Context::new(&SHA256),
        }
    }

    /// Take the next `chunk`, refusing it if it would pass the announced size: stop the
    /// transfer then, rather than at the end.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), DownloadError> {
        let len = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        match self.received.checked_add(len) {
            Some(total) if total <= self.announced => {
                self.received = total;
                self.digest.update(chunk);
                Ok(())
            }
            _ => Err(DownloadError::TooBig {
                announced: self.announced,
            }),
        }
    }

    /// After the last chunk: all of it, and the SHA-256 signed.
    pub fn finish(self) -> Result<(), DownloadError> {
        if self.received != self.announced {
            return Err(DownloadError::Short {
                received: self.received,
                announced: self.announced,
            });
        }
        let digest = self.digest.finish();
        if digest.as_ref() == self.sha256.0 {
            Ok(())
        } else {
            Err(DownloadError::Mismatch)
        }
    }
}
