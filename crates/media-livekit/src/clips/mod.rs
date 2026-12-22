//! Voice messages' sound (docs/plans/2026-12-22-voice-messages.md): recording one from
//! the microphone ([`recorder`]) and playing one back ([`Player`]), from anywhere in it and
//! as fast as you like. Neither opens a
//! device: whoever does hands over what the microphone heard, and asks for what the
//! speakers play. Everything stays in memory.

mod player;
mod recorder;
mod tempo;
#[cfg(test)]
mod tests;

pub use player::{Player, Speakers};
pub use recorder::{Recorded, Recorder, recorder};
pub use yapp_ogg_opus::Recording;
use yapp_protocol::voice_messages::LONGEST;

/// The voice message in `file`, which may be anyone's bytes: refused if it isn't one, or
/// is longer than one may be.
pub fn read(file: &[u8]) -> Result<Recording, String> {
    Recording::read(file, LONGEST).map_err(|e| e.to_string())
}

/// 20 ms, the frame voice messages are made of.
const FRAME: usize = yapp_ogg_opus::RATE as usize / 50;
/// 16-bit samples, and the -1 to 1 devices work with.
const PCM: f32 = 32_768.0;
