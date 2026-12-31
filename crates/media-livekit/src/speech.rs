//! Text out of speech with what this system has for it
//! ([`yapp_client_core::speech::SpeechToText`]), and only on this computer. macOS has something;
//! Windows and Linux don't (docs/research/speech-to-text.md).

#[cfg(target_os = "macos")]
mod mac;
#[cfg(any(target_os = "macos", test))]
mod so_far;

use yapp_client_core::speech::Speech;

/// This system's, if YAPP can use one. Whether it can begin is its own to say.
pub fn speech() -> Option<Speech> {
    #[cfg(target_os = "macos")]
    return Some(std::sync::Arc::new(mac::MacSpeech::default()));
    #[cfg(not(target_os = "macos"))]
    None
}
