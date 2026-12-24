//! Work for the server that ends with what asked for it.

use tokio::task::AbortHandle;

/// A job on the client's runtime, stopped when this is dropped.
pub(crate) struct Job(pub(crate) AbortHandle);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.abort();
    }
}
