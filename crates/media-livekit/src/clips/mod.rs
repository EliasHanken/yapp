//! Voice messages' sound (docs/plans/2026-12-22-voice-messages.md): recording one from
//! the microphone ([`recorder`]) and playing one back ([`Player`]). Neither opens a
//! device: whoever does hands over what the microphone heard, and asks for what the
//! speakers play. Everything stays in memory.

mod player;
mod recorder;
#[cfg(test)]
mod tests;

pub use player::{Player, Speakers};
pub use recorder::{Recorded, Recorder, recorder};

/// 20 ms, the frame voice messages are made of.
const FRAME: usize = yapp_ogg_opus::RATE as usize / 50;
/// 16-bit samples, and the -1 to 1 devices work with.
const PCM: f32 = 32_768.0;
