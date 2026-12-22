//! The time the capture processor and DFN3's hand-over go by: the system's in a call;
//! in tests one they set, so what they check doesn't depend on how fast the machine is
//! or how it schedules threads.

use std::sync::Arc;
use std::time::Instant;

pub(crate) trait Clock {
    fn now(&self) -> Instant;
}

/// A clock the processor, its control and DFN3's thread share.
pub(crate) type SharedClock = Arc<dyn Clock + Send + Sync>;

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

impl<C: Clock + ?Sized> Clock for Arc<C> {
    fn now(&self) -> Instant {
        (**self).now()
    }
}

pub(crate) fn system() -> SharedClock {
    Arc::new(SystemClock)
}

/// Time that stands still, for audio nothing waits on (a queue ahead of libwebrtc): no
/// frame is ever late, so a suppressor is never given up as too slow for the machine, and
/// every result of DFN3's is waited for.
pub(crate) fn untimed() -> SharedClock {
    struct Still(Instant);
    impl Clock for Still {
        fn now(&self) -> Instant {
            self.0
        }
    }
    Arc::new(Still(Instant::now()))
}

#[cfg(test)]
pub(crate) use test_clock::TestClock;

#[cfg(test)]
mod test_clock {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::*;

    /// Time the test moves, shareable across threads.
    pub(crate) struct TestClock {
        start: Instant,
        /// Nanoseconds since `start`.
        at: AtomicU64,
        /// How far each look moves it on, in nanoseconds.
        step: AtomicU64,
    }

    impl TestClock {
        /// Time that moves only when the test moves it. No frame is ever over its budget,
        /// and DFN3's hand-over waits for every result as it does in a burst (its wait
        /// never runs out), so what comes out is the model's on any machine.
        pub(crate) fn still() -> Arc<TestClock> {
            TestClock::stepping(Duration::ZERO)
        }

        /// Time that the test moves, and that each look moves on by `step`, as it goes on
        /// while a thread spins: a wait for a result that never comes still ends.
        pub(crate) fn stepping(step: Duration) -> Arc<TestClock> {
            Arc::new(TestClock {
                start: Instant::now(),
                at: AtomicU64::new(0),
                step: AtomicU64::new(nanos(step)),
            })
        }

        pub(crate) fn advance(&self, by: Duration) {
            self.at.fetch_add(nanos(by), Ordering::SeqCst);
        }

        /// Each look moves it on by `step` from now on: zero stands it still.
        pub(crate) fn set_step(&self, step: Duration) {
            self.step.store(nanos(step), Ordering::SeqCst);
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            let at = self
                .at
                .fetch_add(self.step.load(Ordering::SeqCst), Ordering::SeqCst);
            self.start + Duration::from_nanos(at)
        }
    }

    fn nanos(d: Duration) -> u64 {
        u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
    }
}
