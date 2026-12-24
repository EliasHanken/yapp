//! How many passwords are hashed or checked at once, in the whole process. Argon2 takes
//! 19 MiB and a core each time, on purpose, so without a bound enough sign-ins at once
//! would take all of a small host's memory. Every Argon2 call a request makes goes
//! through [`run`]; one that finds no free slot within [`WAIT`] is told to try again.
//!
//! Wait for a slot before opening a transaction, never inside one: whoever waits must
//! hold no row lock and no pool connection ([`crate::account::check_password`]).

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::Context as _;
use tokio::sync::Semaphore;

use crate::error::AppError;

#[cfg(feature = "testing")]
pub mod waiting;

/// How long a request waits for a slot: well under the app's own timeout, and long enough
/// for dozens of checks to go first.
pub const WAIT: Duration = Duration::from_secs(2);

/// What a request that found no slot is told to wait before trying again, in seconds.
const RETRY_AFTER_S: u64 = 5;

static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(at_once())));

/// How many run at once: one for each core, 2 to 4, so 76 MiB at most. More would finish
/// no sooner, and only take more memory.
pub fn at_once() -> usize {
    std::thread::available_parallelism()
        .map_or(2, usize::from)
        .clamp(2, 4)
}

/// The slots themselves, for tests to hold.
#[cfg(feature = "testing")]
pub fn slots() -> Arc<Semaphore> {
    Arc::clone(&SLOTS)
}

/// Run `work`, which hashes or checks passwords one after another, in a slot and off the
/// async threads. `RateLimited` if none frees up in time.
pub(crate) async fn run<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    #[cfg(feature = "testing")]
    let _asked = waiting::Asked::now();
    run_in(&SLOTS, how_long(), work).await
}

/// [`WAIT`], unless a test has everyone be patient.
fn how_long() -> Duration {
    #[cfg(feature = "testing")]
    if waiting::is_patient() {
        return Duration::MAX;
    }
    WAIT
}

async fn run_in<T: Send + 'static>(
    slots: &Arc<Semaphore>,
    wait: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let slot = tokio::time::timeout(wait, Arc::clone(slots).acquire_owned())
        .await
        .map_err(|_| AppError::RateLimited {
            retry_after_s: RETRY_AFTER_S,
            limit: None,
        })?
        .context("password slots")?;
    // The slot goes with the work, not with the request: a caller that hangs up doesn't
    // stop a check that has begun, so it mustn't free its slot either.
    let done = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    });
    Ok(done.await.context("password task")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_given_up_on_keeps_its_slot_until_its_work_is_done() {
        let slots = Arc::new(Semaphore::new(1));
        let (started, has_started) = tokio::sync::oneshot::channel();
        let (finish, may_finish) = std::sync::mpsc::channel::<()>();
        let (held, given_up) = (Arc::clone(&slots), Duration::from_millis(50));
        let request = tokio::spawn(async move {
            run_in(&held, WAIT, move || {
                let _ = started.send(());
                let _ = may_finish.recv();
            })
            .await
        });
        has_started.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());

        let busy = run_in(&slots, given_up, || ()).await;
        assert!(matches!(busy, Err(AppError::RateLimited { .. })));
        finish.send(()).unwrap();
        run_in(&slots, WAIT, || ()).await.unwrap();
    }
}
