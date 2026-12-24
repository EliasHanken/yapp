//! Ends this program when a game takes too long or too much.
//!
//! Wasmtime limits what a game uses while it runs, but not what it takes to compile one, and
//! a small file can ask for a lot there. So a thread of its own looks at the clock and at the
//! memory of the whole program, whatever the others are doing.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use yapp_box_game::link::End;

use crate::{explain, system};

/// The most the whole program may use. Pong takes about a tenth of it.
const MAX_MEMORY: u64 = 512 * 1024 * 1024;
const LOOK: Duration = Duration::from_millis(20);

/// When what is being done has to be done, and what to say if it isn't.
static LIMIT: Mutex<Option<(Instant, End)>> = Mutex::new(None);

fn limit() -> MutexGuard<'static, Option<(Instant, End)>> {
    LIMIT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Start looking.
pub fn stand() {
    thread::spawn(|| {
        loop {
            thread::sleep(LOOK);
            if system::memory() > MAX_MEMORY {
                explain("more memory than the box has");
                system::leave(End::TooBig);
            }
            if let Some((until, end)) = *limit()
                && Instant::now() > until
            {
                explain("out of time");
                system::leave(end);
            }
        }
    });
}

/// Do `what`, and end the program with `end` if it takes longer than `most`.
pub fn within<T>(most: Duration, end: End, what: impl FnOnce() -> T) -> T {
    *limit() = Some((Instant::now() + most, end));
    let done = what();
    *limit() = None;
    done
}
