//! Your own voice in a call, kept from everyone in it, and given to a program on this computer
//! instead, as when you ask a bot aloud ([`crate::ask`]). Two things: the call may go on hearing
//! nothing of you when nothing listens to you any more.

use std::sync::Arc;

/// The way to it, for as long as the call lasts.
pub trait OwnVoice: Send + Sync {
    /// Keep it from the call. From the moment this returns nobody there hears you, by any way: not
    /// the room, nor whom you talk aside to, nor somebody directly. The microphone doesn't open
    /// for it, and you stay muted if you are.
    ///
    /// The call hears you again a moment after the last of it is dropped, and of the
    /// [`TakenVoice`]s it gave, so the end of a word doesn't slip out. Nothing that was said
    /// meanwhile gets there.
    fn withhold(&self) -> Arc<dyn Withheld>;
}

/// Your voice while the call doesn't have it.
pub trait Withheld: Send + Sync {
    /// Whoever has this hears you from now on, alone, also while you're muted; an earlier one
    /// hears nothing more. `None` if you may not speak in the call, or it's over.
    fn listen(&self) -> Option<Box<dyn TakenVoice>>;
}

/// What you say, for one who listens. Dropped, nothing listens any more.
pub trait TakenVoice: Send {
    /// Appends what you said since this was last asked to `into`: mono, from -1 to 1, with the
    /// others' voices and the noise around you taken out as for a call. How many of them make a
    /// second; `None` while there's nothing yet, as when the microphone is still opening. Not
    /// asked for long, the newest of it is lost.
    fn said(&mut self, into: &mut Vec<f32>) -> Option<u32>;
}
