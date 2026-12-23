//! From the thread that passes output through to the one that reads it into the grid.
//!
//! The person's terminal comes first. It waits for the grid only while there is more
//! unread output than [`MOST`], and not longer than [`PATIENCE`] in all until the grid has
//! caught up: then the sharing ends and the terminal goes on without it. Output can't be
//! left out instead, since a grid that missed a piece would show viewers something that
//! isn't there.
//!
//! What the app tells waits its turn here, so that a yes counts from the right place in the
//! output. A stop or a pause counts at once too ([`Queue::hushes`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_terminal::local::Tell;

use crate::grid::Size;

/// Unread output kept, in bytes.
const MOST: usize = 4 << 20;
/// How long the terminal may wait, all its waits together, until everything is read.
const PATIENCE: Duration = Duration::from_secs(1);
/// What an entry counts besides its output.
const ENTRY: usize = 64;

/// What the sharing hears of.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// A program printed this.
    Output(Vec<u8>),
    /// The terminal has another size.
    Resize(Size),
    /// The app says something.
    Tell(Tell),
}

/// Why sharing ended before the shell did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The person said no in the app.
    Declined,
    /// It was stopped in the app.
    Stopped,
    /// The app closed, or stopped listening.
    AppGone,
    /// The grid couldn't keep up.
    Behind,
    /// A mistake in here.
    Broken,
}

/// What [`Queue::next`] comes back with.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// The next event.
    Event(Event),
    /// None came in time.
    Due,
    /// The shell ended, and everything before that was handed out.
    Finished,
    /// Sharing ended before the shell.
    Closed,
}

#[derive(Default)]
struct Inside {
    events: VecDeque<Event>,
    size: usize,
    /// How long the terminal has waited since everything was read.
    waited: Duration,
    finished: bool,
    ended: Option<End>,
    /// It was shared at some time.
    shared: bool,
    /// The app's last word on it was to share nothing.
    stopped: bool,
}

/// See the module.
#[derive(Default)]
pub struct Queue {
    inside: Mutex<Inside>,
    changed: Condvar,
    hushes: AtomicU64,
}

/// Whether nothing made before `event` may leave after it.
pub fn hushes(event: &Event) -> bool {
    matches!(event, Event::Tell(tell) if tell.hushes())
}

fn size(event: &Event) -> usize {
    ENTRY
        + match event {
            Event::Output(bytes) => bytes.len(),
            Event::Resize(_) | Event::Tell(_) => 0,
        }
}

impl Queue {
    /// Adds an event, unless sharing is over.
    pub fn push(&self, event: Event) {
        if hushes(&event) {
            self.hushes.fetch_add(1, Ordering::SeqCst);
        }
        // What the app tells comes on a thread that nothing waits for.
        let holds_up = !matches!(event, Event::Tell(_));
        let size = size(&event);
        let mut q = self.lock();
        match event {
            Event::Tell(Tell::Stop) => q.stopped = true,
            Event::Tell(Tell::Share) => (q.shared, q.stopped) = (true, false),
            _ => {}
        }
        while q.ended.is_none() && q.size > 0 && q.size + size > MOST {
            if !holds_up {
                q = self.changed.wait(q).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let left = PATIENCE.saturating_sub(q.waited);
            if left.is_zero() {
                self.end(q, End::Behind);
                return;
            }
            let began = Instant::now();
            q = self
                .changed
                .wait_timeout(q, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            q.waited += began.elapsed();
        }
        if q.ended.is_none() {
            q.size += size;
            q.events.push_back(event);
            drop(q);
            self.changed.notify_all();
        }
    }

    /// How many stops and pauses the app has told, also those still waiting in here.
    pub fn hushes(&self) -> u64 {
        self.hushes.load(Ordering::SeqCst)
    }

    /// The next event, waiting for it until `due`, or however long it takes.
    pub fn next(&self, due: Option<Instant>) -> Next {
        let mut q = self.lock();
        loop {
            if q.ended.is_some() {
                return Next::Closed;
            }
            if let Some(event) = q.events.pop_front() {
                q.size -= size(&event);
                if q.events.is_empty() {
                    q.waited = Duration::ZERO;
                }
                drop(q);
                self.changed.notify_all();
                return Next::Event(event);
            }
            if q.finished {
                return Next::Finished;
            }
            q = match due.map(|d| d.saturating_duration_since(Instant::now())) {
                Some(Duration::ZERO) => return Next::Due,
                Some(left) => {
                    self.changed
                        .wait_timeout(q, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self.changed.wait(q).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    /// The shell has ended: nothing more comes.
    pub fn finish(&self) {
        self.lock().finished = true;
        self.changed.notify_all();
    }

    /// Ends the sharing, unless it or the shell has ended already.
    pub fn close(&self, why: End) {
        let q = self.lock();
        if q.ended.is_none() && !q.finished {
            self.end(q, why);
        }
    }

    /// Why sharing ended before the shell did, if it did.
    pub fn ended(&self) -> Option<End> {
        let q = self.lock();
        // The app hangs up after a stop, too.
        match q.ended {
            Some(End::AppGone) if q.stopped => Some(match q.shared {
                true => End::Stopped,
                false => End::Declined,
            }),
            ended => ended,
        }
    }

    fn end(&self, mut q: MutexGuard<'_, Inside>, why: End) {
        q.ended = Some(why);
        q.events = VecDeque::new();
        q.size = 0;
        drop(q);
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, Inside> {
        // Nothing in here can leave it half changed.
        self.inside.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_reader_that_hangs_costs_the_terminal_one_second_once() {
        let queue = Queue::default();
        let began = Instant::now();
        for _ in 0..200 {
            queue.push(Event::Output(vec![b'x'; 65_536]));
        }
        assert!(began.elapsed() < PATIENCE * 3 / 2, "{:?}", began.elapsed());
        assert_eq!(queue.ended(), Some(End::Behind));
        assert_eq!(queue.next(None), Next::Closed);
    }

    #[test]
    fn a_reader_that_is_slow_costs_the_terminal_no_more_than_one_that_hangs() {
        let queue = std::sync::Arc::new(Queue::default());
        let slow = queue.clone();
        let reader = std::thread::spawn(move || {
            while slow.next(None) != Next::Closed {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let mut waited = Duration::ZERO;
        for _ in 0..500 {
            let began = Instant::now();
            queue.push(Event::Output(vec![b'x'; 65_536]));
            waited += began.elapsed();
        }
        assert!(waited < PATIENCE * 3 / 2, "{waited:?}");
        assert_eq!(queue.ended(), Some(End::Behind));
        reader.join().unwrap();
    }

    #[test]
    fn output_in_tiny_pieces_has_the_same_ceiling() {
        let queue = Queue::default();
        while queue.lock().size + ENTRY < MOST {
            queue.push(Event::Output(vec![b'x']));
        }
        assert!(queue.lock().events.len() <= MOST / ENTRY);
    }

    #[test]
    fn everything_before_the_shells_end_is_handed_out() {
        let queue = Queue::default();
        queue.push(Event::Output(b"last words".to_vec()));
        queue.finish();
        queue.close(End::AppGone);
        assert_eq!(
            queue.next(None),
            Next::Event(Event::Output(b"last words".to_vec()))
        );
        assert_eq!(queue.next(None), Next::Finished);
        assert_eq!(queue.ended(), None);
    }
}
