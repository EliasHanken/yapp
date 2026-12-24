//! Some pictures take time or memory to look at: a GIF is read to its end, with a byte for
//! each pixel, and a photo with much beside it is kept while it's measured. So a few of
//! those are looked at at once in the whole process, and one of each person's: whoever
//! sends many waits for their own, and others go in between.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use anyhow::Context as _;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use yapp_domain::UserId;

use crate::error::AppError;
use crate::slots;

/// How long an upload waits for its turn. One within the limits takes well under a
/// tenth of a second, so dozens go first.
const WAIT: Duration = Duration::from_secs(4);
/// Looked at at once: about 100 MB at most.
const AT_ONCE: usize = 2;

static TURNS: LazyLock<Turns> = LazyLock::new(|| Turns::new(AT_ONCE));

/// Run `look`, which looks at one picture of `user`'s, in its turn and off the async threads.
/// `RateLimited` if that doesn't come in time.
pub(crate) async fn run<T: Send + 'static>(
    user: UserId,
    look: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    TURNS.run(user, WAIT, look).await
}

struct Turns {
    all: Arc<Semaphore>,
    /// Whoever has one looked at or waiting.
    people: Mutex<HashMap<UserId, Weak<Semaphore>>>,
}

impl Turns {
    fn new(at_once: usize) -> Turns {
        Turns {
            all: Arc::new(Semaphore::new(at_once)),
            people: Mutex::default(),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        user: UserId,
        wait: Duration,
        look: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, AppError> {
        let until = Instant::now() + wait;
        // Their own first, so that each person waits in the line for all only once.
        let own = tokio::time::timeout_at(until, self.of(user).acquire_owned())
            .await
            .map_err(|_| slots::busy())?
            .context("a person's turn")?;
        let left = until.saturating_duration_since(Instant::now());
        let work = move || {
            let _own = own;
            look()
        };
        slots::run(&self.all, left, work).await
    }

    fn of(&self, user: UserId) -> Arc<Semaphore> {
        let mut people = self.people.lock().unwrap_or_else(PoisonError::into_inner);
        people.retain(|_, own| own.strong_count() > 0);
        if let Some(own) = people.get(&user).and_then(Weak::upgrade) {
            return own;
        }
        let own = Arc::new(Semaphore::new(1));
        people.insert(user, Arc::downgrade(&own));
        own
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(50);

    /// Something of `user`'s that's read until the sender is dropped.
    async fn reading(turns: &Arc<Turns>, user: UserId) -> std::sync::mpsc::Sender<()> {
        let (finish, may_finish) = std::sync::mpsc::channel::<()>();
        let (started, has_started) = tokio::sync::oneshot::channel();
        let turns = Arc::clone(turns);
        tokio::spawn(async move {
            let read = move || {
                let _ = started.send(());
                let _ = may_finish.recv();
            };
            turns.run(user, WAIT, read).await
        });
        has_started.await.unwrap();
        finish
    }

    fn is_busy(answer: Result<(), AppError>) -> bool {
        matches!(answer, Err(AppError::RateLimited { .. }))
    }

    #[tokio::test]
    async fn one_person_has_one_read_at_a_time_and_others_go_on() {
        let turns = Arc::new(Turns::new(2));
        let (one, two) = (UserId::new(), UserId::new());
        let first = reading(&turns, one).await;
        assert!(is_busy(turns.run(one, SHORT, || ()).await), "their second");
        turns.run(two, SHORT, || ()).await.unwrap();
        drop(first);
        turns.run(one, WAIT, || ()).await.unwrap();
    }

    #[tokio::test]
    async fn a_few_are_read_at_once_and_nobody_is_kept() {
        let turns = Arc::new(Turns::new(2));
        let first = reading(&turns, UserId::new()).await;
        let second = reading(&turns, UserId::new()).await;
        let third = UserId::new();
        assert!(is_busy(turns.run(third, SHORT, || ()).await));
        drop((first, second));
        turns.run(third, WAIT, || ()).await.unwrap();
        // The third needs only one of the two to have ended. Both have once every slot is
        // free, which each gives back last.
        let _all = turns.all.acquire_many(2).await.unwrap();
        let _ = turns.of(third);
        assert_eq!(turns.people.lock().unwrap().len(), 1, "only who's there");
    }
}
