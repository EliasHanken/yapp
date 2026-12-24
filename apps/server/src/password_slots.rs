//! How many passwords are hashed or checked at once, in the whole process. Argon2 takes
//! 19 MiB and a core each time, on purpose, so without a bound enough sign-ins at once
//! would take all of a small host's memory. Every Argon2 call a request makes goes
//! through [`run`]; one that finds no free slot within [`WAIT`] is told to try again.
//!
//! Wait for a slot before opening a transaction, never inside one: whoever waits must
//! hold no row lock and no pool connection ([`crate::account::check_password`]).

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::error::AppError;
use crate::slots;

#[cfg(feature = "testing")]
pub mod waiting;

/// How long a request waits for a slot: well under the app's own timeout, and long enough
/// for dozens of checks to go first.
pub const WAIT: Duration = Duration::from_secs(2);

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
    slots::run(&SLOTS, how_long(), work).await
}

/// [`WAIT`], unless a test has everyone be patient.
fn how_long() -> Duration {
    #[cfg(feature = "testing")]
    if waiting::is_patient() {
        return Duration::MAX;
    }
    WAIT
}
