//! What comes from the tap, on its way to the call.
//!
//! It comes on Core Audio's own thread, which must never be held up: no lock, no waiting, nothing
//! allocated or freed there. So that thread only puts it in a ring of a fixed size and wakes
//! ([`Came::hears`]) a thread of ours, which gives it the form the call takes and sends it on
//! ([`HandingOn`]). If ours is held up for longer than the ring is long, the rest is left out.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::Thread;

use rtrb::{Consumer, RingBuffer};

use super::form::{Forming, left_and_right};
use super::{Hear, Part};
use crate::capture::sound::{CHANNELS, SoundOut};

/// The loudest that nobody could hear: less than a 16-bit sample's smallest step.
const SILENCE: f32 = 1.0 / 32_768.0;

/// How many samples may wait: 400 ms at 48 kHz, and 100 ms at the highest rate there is.
const WAITING: usize = 48_000 * CHANNELS * 2 / 5;

/// What came, counted, and what of it waits to be handed on.
#[derive(Default)]
pub(super) struct Came {
    pub(super) pieces: AtomicU64,
    /// Those with something to hear.
    pub(super) loud: AtomicU64,
    /// The rate they come at.
    pub(super) rate: AtomicU32,
    /// One came in a form we can't take.
    pub(super) unreadable: AtomicBool,
    /// Never touched by the thread it comes on.
    waiting: Mutex<Option<Waiting>>,
    hands_on: OnceLock<Thread>,
    over: AtomicBool,
}

struct Waiting {
    /// Left and right in turn, always both.
    samples: Consumer<f32>,
    forming: Forming,
}

impl Came {
    /// Hears a new reader. What waits from the one before it is forgotten.
    pub(super) fn hears(self: &Arc<Self>) -> Hear {
        let (mut ring, samples) = RingBuffer::new(WAITING);
        *self.waiting.lock().unwrap_or_else(PoisonError::into_inner) = Some(Waiting {
            samples,
            forming: Forming::default(),
        });
        let came = self.clone();
        Box::new(move |parts: &[Part<'_>]| {
            came.pieces.fetch_add(1, Ordering::Relaxed);
            let mut samples = parts.iter().flat_map(|part| part.samples);
            if samples.any(|sample| sample.abs() > SILENCE) {
                came.loud.fetch_add(1, Ordering::Relaxed);
            }
            let Some(both) = left_and_right(parts) else {
                return came.unreadable.store(true, Ordering::Relaxed);
            };
            // All of it or none, so left stays left.
            let count = both.size_hint().0 * CHANNELS;
            if let Ok(room) = ring.write_chunk_uninit(count) {
                room.fill_from_iter(both.flatten());
            }
            if let Some(thread) = came.hands_on.get() {
                thread.unpark();
            }
        })
    }

    /// Sends on to `out` what waits.
    pub(super) fn hand_on(&self, out: &SoundOut) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(Waiting { samples, forming }) = &mut *waiting else {
            return;
        };
        let Ok(chunk) = samples.read_chunk(samples.slots()) else {
            return;
        };
        let rate = self.rate.load(Ordering::Relaxed);
        // The ring's end may lie between the two.
        let (first, second) = chunk.as_slices();
        for piece in [first, second].into_iter().filter(|p| !p.is_empty()) {
            match forming.take(rate, piece) {
                Some(formed) if formed.is_empty() => {}
                Some(formed) => out.sound(formed),
                None => self.unreadable.store(true, Ordering::Relaxed),
            }
        }
        chunk.commit_all();
    }
}

/// The thread that hands on, until this is dropped.
pub(super) struct HandingOn(Arc<Came>);

impl HandingOn {
    pub(super) fn begin(came: &Arc<Came>, out: SoundOut) -> std::io::Result<Self> {
        let theirs = came.clone();
        let thread = std::thread::Builder::new()
            .name("yapp-program-hand-on".into())
            .spawn(move || {
                while !theirs.over.load(Ordering::Acquire) {
                    theirs.hand_on(&out);
                    // Woken by the next piece, or already if one came meanwhile.
                    std::thread::park();
                }
            })?;
        let _ = came.hands_on.set(thread.thread().clone());
        // Nobody could wake it before this, and something may wait.
        thread.thread().unpark();
        Ok(HandingOn(came.clone()))
    }
}

impl Drop for HandingOn {
    fn drop(&mut self) {
        self.0.over.store(true, Ordering::Release);
        if let Some(thread) = self.0.hands_on.get() {
            thread.unpark();
        }
    }
}
