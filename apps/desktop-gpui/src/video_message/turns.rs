//! One video is decoded at a time, whatever was pressed or held down meanwhile: the next
//! waits for its turn.
//!
//! The system may never come back from decoding one. After [`GIVES_WAY_WITHIN`] the next
//! takes over from it, or a single video would lock all of them. But what hangs keeps its
//! thread and its memory, so that happens only [`MOST_STUCK`] times: from then on videos
//! don't play until one of them comes back, or YAPP is started again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::playing::CantShow;

/// How long the one before has to be done, once another waits. Less than another waits for
/// something to happen (`STUCK_AFTER`).
const GIVES_WAY_WITHIN: Duration = Duration::from_secs(2);
const MOST_STUCK: usize = 3;
/// How soon one that waits notices that nobody watches it any more.
const LOOKS_AGAIN: Duration = Duration::from_millis(20);

pub(super) struct Turns {
    turns: Mutex<Given>,
    given_back: Condvar,
    gives_way_within: Duration,
}

#[derive(Default)]
struct Given {
    /// Whose turn it is.
    now: Option<u64>,
    /// Those passed over, which haven't come back.
    stuck: Vec<u64>,
    next: u64,
}

impl Default for Turns {
    fn default() -> Turns {
        Turns {
            turns: Mutex::default(),
            given_back: Condvar::new(),
            gives_way_within: GIVES_WAY_WITHIN,
        }
    }
}

/// Given back when dropped.
pub(super) struct Turn {
    turns: Arc<Turns>,
    number: u64,
}

impl Turns {
    fn given(&self) -> MutexGuard<'_, Given> {
        // Nothing here is left half done by a panic.
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a turn; `None` once it's `stopped`.
    pub(super) fn take(self: &Arc<Turns>, stopped: &AtomicBool) -> Result<Option<Turn>, CantShow> {
        let since = Instant::now();
        let mut given = self.given();
        loop {
            if stopped.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if let Some(before) = given.now
                && since.elapsed() >= self.gives_way_within
            {
                if given.stuck.len() >= MOST_STUCK {
                    let why = "others hang and won't stop. Start YAPP again";
                    return Err(CantShow::Failed(why.into()));
                }
                log::warn!("decoding a video hangs: the next takes over");
                given.stuck.push(before);
                given.now = None;
            }
            if given.now.is_none() {
                let number = given.next;
                given.next += 1;
                given.now = Some(number);
                return Ok(Some(Turn {
                    turns: self.clone(),
                    number,
                }));
            }
            given = match self.given_back.wait_timeout(given, LOOKS_AGAIN) {
                Ok((given, _)) => given,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut given = self.turns.given();
        given.stuck.retain(|n| *n != self.number);
        given.now.take_if(|n| *n == self.number);
        drop(given);
        self.turns.given_back.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static GOES_ON: AtomicBool = AtomicBool::new(false);

    fn quick() -> Arc<Turns> {
        Arc::new(Turns {
            gives_way_within: Duration::from_millis(60),
            ..Turns::default()
        })
    }

    #[test]
    fn the_next_waits_until_it_is_given_back() {
        let turns = Arc::new(Turns::default());
        let first = turns.take(&GOES_ON).expect("a turn").expect("not stopped");
        let next = {
            let turns = turns.clone();
            std::thread::spawn(move || turns.take(&GOES_ON).map(|turn| turn.is_some()))
        };
        std::thread::sleep(Duration::from_millis(50));
        assert!(!next.is_finished());
        drop(first);
        assert_eq!(next.join().expect("joined"), Ok(true));
    }

    #[test]
    fn stopped_it_waits_no_longer() {
        let turns = Arc::new(Turns::default());
        let _first = turns.take(&GOES_ON).expect("a turn");
        assert!(matches!(turns.take(&AtomicBool::new(true)), Ok(None)));
    }

    /// One that hangs doesn't lock the others, nor do they pile up behind it.
    #[test]
    fn only_so_many_that_hang_are_passed_over() {
        let turns = quick();
        let mut hang: Vec<Turn> = (0..=MOST_STUCK)
            .map(|_| turns.take(&GOES_ON).expect("a turn").expect("not stopped"))
            .collect();
        let refused = turns.take(&GOES_ON).map(|turn| turn.is_some());
        assert!(matches!(refused, Err(CantShow::Failed(_))), "{refused:?}");
        // One came back after all, but not the last: that one can be passed over now.
        drop(hang.remove(0));
        assert!(matches!(turns.take(&GOES_ON), Ok(Some(_))));
    }
}
