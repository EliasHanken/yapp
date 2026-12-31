//! Your microphone's sound for something on this computer that isn't the call
//! ([`yapp_client_core::call::OwnVoice`]): what [`crate::gate`] takes out of the call, with the
//! echo of the others and the noise around you taken out already.
//!
//! The [`Tap`] is with the gate, on the thread that captures, and never waits. The [`Ear`] is with
//! whoever listens. Nothing goes in while nobody does, and nobody gets what was said before.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rtrb::{Consumer, Producer, RingBuffer};

/// So much waits for whoever listens: two seconds at 48 kHz. The system may take that long to
/// begin with them.
const ROOM: usize = 96_000;
/// The microphone's samples go up to this, and an [`Ear`]'s to 1.
const LOUDEST: f32 = 32_768.0;
/// Pieces a second: each is 10 ms.
const PIECES: usize = 100;

/// Whether anyone listens, and how many samples are a second.
#[derive(Debug, Default)]
struct Shared {
    open: AtomicBool,
    rate: AtomicU32,
}

/// Where the sound goes in.
pub(crate) struct Tap {
    shared: Arc<Shared>,
    into: Producer<f32>,
}

/// Where it comes out. Cheap to clone: all clones are the same one.
#[derive(Clone)]
pub(crate) struct Ear {
    shared: Arc<Shared>,
    from: Arc<Mutex<Consumer<f32>>>,
}

/// One of each, shut.
pub(crate) fn ear() -> (Tap, Ear) {
    let (into, from) = RingBuffer::new(ROOM);
    let shared = Arc::<Shared>::default();
    let tap = Tap {
        shared: shared.clone(),
        into,
    };
    let from = Arc::new(Mutex::new(from));
    (tap, Ear { shared, from })
}

impl Tap {
    /// One 10 ms piece of what you say. Real-time safe. A piece there's no room for is lost whole.
    pub(crate) fn hear(&mut self, piece: &[f32]) {
        if !self.shared.open.load(Ordering::Acquire) {
            return;
        }
        let rate = u32::try_from(piece.len() * PIECES).unwrap_or_default();
        self.shared.rate.store(rate, Ordering::Release);
        if let Ok(room) = self.into.write_chunk_uninit(piece.len()) {
            room.fill_from_iter(piece.iter().map(|s| (s / LOUDEST).clamp(-1.0, 1.0)));
        }
    }
}

impl Ear {
    /// From here on what you say is kept for [`Self::take`].
    pub(crate) fn open(&self) {
        self.forget();
        self.shared.open.store(true, Ordering::Release);
    }

    /// Nothing more goes in, and what's left is gone.
    pub(crate) fn shut(&self) {
        self.shared.open.store(false, Ordering::Release);
        self.forget();
    }

    fn forget(&self) {
        self.take(&mut Vec::new());
    }

    /// Appends what came since the last time to `into`, and says how many of it are a second.
    /// `None` if nothing did.
    pub(crate) fn take(&self, into: &mut Vec<f32>) -> Option<u32> {
        let mut from = self.from.lock().unwrap_or_else(PoisonError::into_inner);
        let there = from.slots();
        let chunk = from.read_chunk(there).ok()?;
        into.extend(chunk);
        (there > 0).then(|| self.shared.rate.load(Ordering::Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIECE: [f32; 480] = [16_384.0; 480];

    #[test]
    fn it_keeps_nothing_while_nobody_listens_and_nothing_from_before() {
        let (mut tap, ear) = ear();
        let mut got = Vec::new();
        tap.hear(&PIECE);
        assert_eq!(ear.take(&mut got), None);
        ear.open();
        tap.hear(&PIECE);
        assert_eq!(ear.take(&mut got), Some(48_000));
        assert_eq!(got, [0.5; 480]);
        tap.hear(&PIECE);
        ear.shut();
        tap.hear(&PIECE);
        ear.open();
        assert_eq!(ear.take(&mut got), None, "nor what was left");
    }

    #[test]
    fn whoever_listens_late_gets_the_first_two_seconds() {
        let (mut tap, ear) = ear();
        ear.open();
        (0..300).for_each(|_| tap.hear(&PIECE));
        let mut got = Vec::new();
        ear.take(&mut got);
        assert_eq!(got.len(), ROOM);
    }
}
