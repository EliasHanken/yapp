//! YAPP's call engine for LiveKit (ADR-0009): client-core's
//! [`CallEngine`](yapp_client_core::call::CallEngine) port on the LiveKit Rust SDK.
//!
//! Client-core decides when to connect, to which room and what to send; this crate only
//! carries that out. A call publishes one microphone track and plays everyone else's.
//! Mute mutes that track (it stays published, so unmuting is instant); deafen stops
//! fetching and playing others' tracks.
//!
//! Audio comes from one of two places:
//! - [`LiveKitEngine::devices`]: the microphone and speakers, through libwebrtc's own
//!   device module (`PlatformAudio`). Echo cancellation, noise suppression and automatic
//!   gain run on what it captures, all on. This is what the desktop app uses.
//! - [`LiveKitEngine::headless`]: no devices, for bots and tests. What it says and hears
//!   are functions ([`Headless`]); nothing here touches a microphone, so no OS permission
//!   prompt appears.
//!
//! For slice 3b: device choice belongs on [`LiveKitEngine`] (`PlatformAudio` lists
//! devices and switches them while running), and per-person volume on the call. The SDK
//! has no per-person volume: see "Per-person volume" in docs/research/livekit-spike.md.
//! When the devices won't open (permission denied, none there), the connect fails with
//! [`CallError::Devices`] and the call waits in `CallState::NoDevices` instead of
//! reopening them every few seconds: 3b shows why, and calls `ClientHandle::retry_call`
//! once the user granted permission or picked a device. And while muted the track stays
//! published, so the OS's "microphone in use" indicator stays on; whether muting should
//! unpublish instead (indicator off, unmuting takes a moment) is 3b's call.

mod call;
mod headless;

use std::fmt;

use yapp_client_core::call::{
    BoxFuture, Call, CallControls, CallEngine, CallError, CallEvents, MediaPass,
};
use yapp_protocol::http::MediaEngine;

pub use headless::{Headless, Hear, SAMPLE_RATE, SAMPLES_PER_FRAME, Say};

/// Connects calls to a LiveKit server.
pub struct LiveKitEngine {
    audio: Audio,
}

/// Where a call's audio comes from and goes to.
#[derive(Clone)]
enum Audio {
    Devices,
    Headless(Headless),
}

impl LiveKitEngine {
    /// Calls with the microphone and speakers, with echo cancellation, noise suppression
    /// and automatic gain.
    pub fn devices() -> Self {
        LiveKitEngine {
            audio: Audio::Devices,
        }
    }

    /// Calls without devices: `audio` says what is sent and gets what is heard.
    pub fn headless(audio: Headless) -> Self {
        LiveKitEngine {
            audio: Audio::Headless(audio),
        }
    }
}

impl fmt::Debug for LiveKitEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let audio = match self.audio {
            Audio::Devices => "devices",
            Audio::Headless(_) => "headless",
        };
        f.debug_struct("LiveKitEngine")
            .field("audio", &audio)
            .finish()
    }
}

impl CallEngine for LiveKitEngine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn connect(
        &self,
        pass: MediaPass,
        controls: CallControls,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Box<dyn Call>, CallError>> {
        let audio = self.audio.clone();
        Box::pin(async move {
            let call = call::LiveKitCall::connect(audio, pass, controls, events).await?;
            let call: Box<dyn Call> = Box::new(call);
            Ok(call)
        })
    }
}
