//! A soundboard's sound for a call to play. Which are played, and how loud, is decided in
//! [`crate::soundboard`]; how it is played, by the engine.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// One playing of a sound.
#[derive(Clone)]
pub struct SoundToPlay {
    /// An Ogg Opus file, which may be anyone's bytes.
    pub file: Arc<[u8]>,
    /// From 0 to 1, on top of making it as loud as every other sound.
    pub volume: f32,
    /// It ends early when this says so.
    pub stop: StopSound,
}

/// The same playing, not just the same sound.
impl PartialEq for SoundToPlay {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.stop.0, &other.stop.0)
    }
}

impl Eq for SoundToPlay {}

impl fmt::Debug for SoundToPlay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoundToPlay")
            .field("bytes", &self.file.len())
            .field("volume", &self.volume)
            .field("stopped", &self.stop.is_stopped())
            .finish()
    }
}

/// Ends a sound that plays, from any thread. Clones end the same one.
#[derive(Debug, Clone, Default)]
pub struct StopSound(Arc<AtomicBool>);

impl StopSound {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Real-time safe.
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Where a sound plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundRoute {
    /// Among the voices, where echo cancellation knows of it.
    Call,
    /// Nowhere yet: nobody else is heard in the call, so it plays nothing. The app plays
    /// it on the speakers itself ([`crate::ClientEvent::PlaySound`]).
    Speakers,
}
