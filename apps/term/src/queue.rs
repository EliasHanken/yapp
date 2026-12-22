//! From the thread that passes output through to the one that reads it into the grid.
//!
//! The person's terminal comes first. It waits for the grid only while there is more
//! unread output than [`MOST`], and never longer than [`PATIENCE`]: then the sharing ends
//! and the terminal goes on without it. Output can't be left out instead, since a grid that
//! missed a piece would show viewers something that isn't there.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_terminal::local::Tell;

use crate::grid::Size;

/// Unread output kept, in bytes.
const MOST: usize = 4 << 20;
/// How long the terminal may ever wait.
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
    finished: bool,
    ended: Option<End>,
}

/// See the module.
#[derive(Default)]
pub struct Queue {
    inside: Mutex<Inside>,
    changed: Condvar,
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
        let give_up = Instant::now() + PATIENCE;
        let size = size(&event);
        let mut q = self.lock();
        while q.ended.is_none() && q.size > 0 && q.size + size > MOST {
            let left = give_up.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.end(q, End::Behind);
                return;
            }
            q = self
                .changed
                .wait_timeout(q, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if q.ended.is_none() {
            q.size += size;
            q.events.push_back(event);
            drop(q);
            self.changed.notify_all();
        }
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
        self.lock().ended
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
