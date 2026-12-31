//! Which place a sound of yours gets with the media server.
//!
//! Each track is announced, and then arrives: with the offer that names it, whether or not
//! anything of it is sent. LiveKit (1.14) knows the one from the other by the track's own id.
//! One that arrives without having been announced gets the place of any other sound that was,
//! and hasn't arrived, whatever its source; is there none, it's kept, and gets the place of the
//! next one announced. Whoever's place that was is dropped when it arrives. But if the place is
//! gone by then, as the one that took it is, it gets another's in turn. Whose place it is says
//! who may have it.
//!
//! The SDK (0.13) sends a track unannounced when one reconnect cuts short what another began
//! ([`crate::reception`]). Our copy doesn't any more. That makes it rare, and what's for a few
//! is checked all the same: before it goes into a track, it's made sure that this one has its
//! own place ([`crate::call`]'s `aside`). That can only be told while no other sound is
//! announced, which is counted here.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Counts the sounds announced from one side of a call. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub(crate) struct Announcing(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    begun: AtomicU64,
    ended: AtomicU64,
}

/// One is being announced, until this is dropped.
pub(crate) struct UnderWay(Announcing);

impl Announcing {
    /// To be held from before a sound is announced until that's done.
    pub(crate) fn begin(&self) -> UnderWay {
        self.0.begun.fetch_add(1, Ordering::SeqCst);
        UnderWay(self.clone())
    }

    /// How many were so far; `None` while one is.
    pub(crate) fn so_far(&self) -> Option<u64> {
        let ended = self.0.ended.load(Ordering::SeqCst);
        (self.0.begun.load(Ordering::SeqCst) == ended).then_some(ended)
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.0.0.ended.fetch_add(1, Ordering::SeqCst);
    }
}
