//! Places for what Core Audio's own thread uses and another thread lets go of ([`Places`]).
//!
//! That thread must never be held up, or the whole Mac's sound stutters: here it takes no lock,
//! waits for nobody and allocates or frees nothing. And Core Audio doesn't promise that no call
//! comes after a reader was destroyed: so it's given a key instead of a pointer, and a call that
//! comes late finds that the key opens nothing any more.
#![allow(unsafe_code)] // A cell that several threads reach; `Place` says why that is sound.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// How a [`Place`] stands, in the lowest two bits of its `state`. The rest counts its turns: how
/// often something was put there.
const FREE: usize = 0;
/// One of our threads puts something there, or takes it.
const CHANGING: usize = 1;
const THERE: usize = 2;
const IN_USE: usize = 3;

/// `N` places, and what's in them. There is no more room than that, ever.
pub(super) struct Places<T, const N: usize>([Place<T>; N]);

/// The one rule that all of the `unsafe` here rests on: `what` is touched only by the thread that
/// itself changed `state` to [`CHANGING`] or [`IN_USE`], from another, and until that thread
/// changes it back. As such a change is atomic, one thread alone succeeds. It succeeds with
/// `Acquire` and changes back with `Release`, so each sees all that the one before it did.
struct Place<T> {
    state: AtomicUsize,
    what: UnsafeCell<Option<T>>,
}

// SAFETY: by the rule, one thread at a time reaches `what`, so it only has to be fit to go from
// one thread to another.
unsafe impl<T: Send> Sync for Place<T> {}

impl<T> Place<T> {
    /// `true` if it stood at `from`: then it's this thread's, until it says otherwise.
    fn change(&self, from: usize, to: usize) -> bool {
        let (won, lost) = (Ordering::Acquire, Ordering::Relaxed);
        self.state.compare_exchange(from, to, won, lost).is_ok()
    }
}

/// Says that the place can be used again, also when using it panicked.
struct Using<'a>(&'a AtomicUsize, usize);

impl Drop for Using<'_> {
    fn drop(&mut self) {
        self.0.store(self.1, Ordering::Release);
    }
}

impl<T, const N: usize> Places<T, N> {
    pub(super) const fn new() -> Self {
        Places(
            [const {
                Place {
                    state: AtomicUsize::new(FREE),
                    what: UnsafeCell::new(None),
                }
            }; N],
        )
    }

    /// Puts `what` in a free place, and gives the key to it, which no other ever has. `None` if
    /// there is no room.
    pub(super) fn put(&self, what: T) -> Option<usize> {
        for (at, place) in self.0.iter().enumerate() {
            let state = place.state.load(Ordering::Relaxed);
            if state & 3 != FREE || !place.change(state, state | CHANGING) {
                continue;
            }
            // SAFETY: this thread changed it to `CHANGING`, and back only below.
            unsafe { *place.what.get() = Some(what) };
            let turn = (state >> 2) + 1;
            place.state.store((turn << 2) | THERE, Ordering::Release);
            return Some(turn * N + at);
        }
        None
    }

    /// Has `f` use what `key` opens. If that's gone, or in use this very moment, `f` isn't
    /// called: this never waits.
    pub(super) fn with(&self, key: usize, f: impl FnOnce(&mut T)) {
        let (place, turn) = (&self.0[key % N], key / N);
        let there = (turn << 2) | THERE;
        if !place.change(there, there | IN_USE) {
            return;
        }
        let _using = Using(&place.state, there);
        // SAFETY: this thread changed it to `IN_USE`, and `_using` changes it back after `f`,
        // which can't keep what it's lent.
        if let Some(what) = unsafe { &mut *place.what.get() } {
            f(what);
        }
    }

    /// Takes out what `key` opens, once nobody uses it: from then on the key opens nothing, and
    /// what was there is the caller's to let go of. `None` if it's gone. For our own threads, as
    /// it may wait, though never from within [`Self::with`].
    pub(super) fn take(&self, key: usize) -> Option<T> {
        let (place, turn) = (&self.0[key % N], (key / N) << 2);
        while !place.change(turn | THERE, turn | CHANGING) {
            if place.state.load(Ordering::Relaxed) & !1 != turn | THERE {
                return None;
            }
            // For as long as one piece of sound takes to be passed on; the next comes only
            // some milliseconds later.
            std::thread::sleep(Duration::from_micros(100));
        }
        // SAFETY: this thread changed it to `CHANGING`, and back only below.
        let what = unsafe { (*place.what.get()).take() };
        place.state.store(turn | FREE, Ordering::Release);
        what
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    use super::*;

    const LONG: Duration = Duration::from_secs(10);
    const A_MOMENT: Duration = Duration::from_millis(50);

    #[test]
    fn whats_put_there_is_found_by_its_key_until_its_taken() {
        let places: Places<Vec<i32>, 2> = Places::new();
        let one = places.put(vec![1]).expect("room");
        let two = places.put(vec![2]).expect("room");
        assert!(places.put(vec![3]).is_none(), "full");
        places.with(one, |it| it.push(10));
        places.with(two, |it| it.push(20));
        assert_eq!(places.take(one), Some(vec![1, 10]));
        assert_eq!(places.take(one), None, "once");
        // The place is given anew, and the old key isn't its key.
        let three = places.put(vec![3]).expect("room");
        assert_ne!(three, one);
        places.with(one, |_| panic!("it's gone"));
        places.with(0, |_| panic!("no key"));
        places.with(usize::MAX, |_| panic!("no key"));
        assert_eq!(places.take(three), Some(vec![3]));
        assert_eq!(places.take(two), Some(vec![2, 20]));
    }

    /// Who uses it never waits for another who does, and who takes it waits until it's free.
    #[test]
    fn using_it_never_waits_and_taking_it_does() {
        let places: Arc<Places<Vec<i32>, 2>> = Arc::new(Places::new());
        let key = places.put(vec![]).expect("room");
        let (inside, is_inside) = channel();
        let (go, may_go) = channel::<()>();
        let there = places.clone();
        let using = std::thread::spawn(move || {
            there.with(key, |it| {
                inside.send(()).unwrap();
                may_go.recv_timeout(LONG).expect("let go on");
                it.push(1);
            });
        });
        is_inside.recv_timeout(LONG).expect("it uses it");
        let (took, taken) = channel();
        let there = places.clone();
        let second = std::thread::spawn(move || {
            there.with(key, |_| panic!("in use"));
            took.send(None).unwrap();
            took.send(there.take(key)).unwrap();
        });
        assert_eq!(taken.recv_timeout(LONG), Ok(None), "passed over");
        let waits = taken.recv_timeout(A_MOMENT);
        assert_eq!(waits, Err(RecvTimeoutError::Timeout), "still in use");
        go.send(()).unwrap();
        assert_eq!(taken.recv_timeout(LONG), Ok(Some(vec![1])), "whole");
        using.join().unwrap();
        second.join().unwrap();
    }

    /// Letting go of it is for who took it: here it says on which thread it went.
    #[test]
    fn it_goes_where_it_was_taken_with_calls_coming_all_the_while() {
        struct Tells(Arc<std::sync::Mutex<Vec<std::thread::ThreadId>>>, [u64; 8]);
        impl Drop for Tells {
            fn drop(&mut self) {
                self.0.lock().unwrap().push(std::thread::current().id());
            }
        }
        static PLACES: Places<Tells, 2> = Places::new();
        let went = Arc::default();
        let newest = Arc::new(AtomicUsize::new(0));
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let calls: Vec<_> = (0..2)
            .map(|_| {
                let (newest, over) = (newest.clone(), over.clone());
                std::thread::spawn(move || {
                    while !over.load(Ordering::Relaxed) {
                        PLACES.with(newest.load(Ordering::Relaxed), |it| {
                            it.1.iter_mut().for_each(|n| *n += 1);
                            assert!(it.1.iter().all(|n| *n == it.1[0]), "one at a time");
                        });
                        // Core Audio leaves far longer between two.
                        std::thread::sleep(Duration::from_micros(10));
                    }
                })
            })
            .collect();
        for _ in 0..500 {
            let key = PLACES.put(Tells(Arc::clone(&went), [0; 8])).expect("room");
            newest.store(key, Ordering::Relaxed);
            std::thread::yield_now();
            drop(PLACES.take(key).expect("it's there"));
        }
        over.store(true, Ordering::Relaxed);
        calls.into_iter().for_each(|call| call.join().unwrap());
        let went = went.lock().unwrap();
        assert_eq!(went.len(), 500, "each let go of, once");
        assert!(went.iter().all(|on| *on == std::thread::current().id()));
    }
}
