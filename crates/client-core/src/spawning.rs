//! Starting jobs on tokio, for this crate and the engines behind its ports.

use std::pin::Pin;

use tokio::task::JoinHandle;

/// [`tokio::spawn`], with `job` in a box. Tokio makes its own code for running a task (5 to
/// 10 KB on Windows) anew for every future it's given; this way it's there once for each type
/// they end with, which is nearly always `()` (docs/research/app-size.md).
#[track_caller]
pub fn spawn<T: Send + 'static>(job: impl Future<Output = T> + Send + 'static) -> JoinHandle<T> {
    let job: Pin<Box<dyn Future<Output = T> + Send>> = Box::pin(job);
    tokio::spawn(job)
}
