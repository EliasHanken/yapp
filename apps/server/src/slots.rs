//! Costly work, a few pieces at once in the whole process: whoever finds no free slot in
//! time is told to try again.
//!
//! Wait for a slot before opening a transaction, never inside one: whoever waits must
//! hold no row lock and no pool connection.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use tokio::sync::Semaphore;
use yapp_protocol::http::RateLimitKind;

use crate::error::AppError;

/// What a request that found no slot is told to wait before trying again, in seconds.
const RETRY_AFTER_S: u64 = 5;

/// The answer to a request that found no slot.
pub(crate) fn busy() -> AppError {
    AppError::RateLimited {
        retry_after_s: RETRY_AFTER_S,
        limit: Some(RateLimitKind::ServerBusy),
    }
}

/// Run `work` in one of `slots` and off the async threads. [`busy`] if none frees up within
/// `wait`.
pub(crate) async fn run<T: Send + 'static>(
    slots: &Arc<Semaphore>,
    wait: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let slot = tokio::time::timeout(wait, Arc::clone(slots).acquire_owned())
        .await
        .map_err(|_| busy())?
        .context("slots")?;
    // The slot goes with the work, not with the request: a caller that hangs up doesn't
    // stop work that has begun, so it mustn't free its slot either.
    let done = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    });
    Ok(done.await.context("work in a slot")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(2);

    #[tokio::test]
    async fn a_request_given_up_on_keeps_its_slot_until_its_work_is_done() {
        let slots = Arc::new(Semaphore::new(1));
        let (started, has_started) = tokio::sync::oneshot::channel();
        let (finish, may_finish) = std::sync::mpsc::channel::<()>();
        let (held, given_up) = (Arc::clone(&slots), Duration::from_millis(50));
        let request = tokio::spawn(async move {
            run(&held, WAIT, move || {
                let _ = started.send(());
                let _ = may_finish.recv();
            })
            .await
        });
        has_started.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());

        let busy = run(&slots, given_up, || ()).await;
        assert!(matches!(busy, Err(AppError::RateLimited { .. })));
        finish.send(()).unwrap();
        run(&slots, WAIT, || ()).await.unwrap();
    }
}
