//! YAPP's call engine for LiveKit (ADR-0009): client-core's
//! [`CallEngine`](yapp_client_core::call::CallEngine) port on the LiveKit Rust SDK.
//!
//! Client-core decides when to connect, to which room, what to send and on which devices;
//! this crate only carries that out. A call publishes one microphone track and plays
//! everyone else's. Mute mutes that track; deafen stops fetching and playing others'
//! tracks.
//!
//! Audio comes from one of two places:
//! - [`LiveKitEngine::devices`]: the microphone and speakers, through libwebrtc's own
//!   device module (`PlatformAudio`). Echo cancellation and automatic gain run on what
//!   it captures, and noise suppression as the call's preset says. This is what the
//!   desktop app uses.
//! - [`LiveKitEngine::headless`]: no devices, for bots and tests. What it says and hears
//!   are functions ([`Headless`]); nothing here touches a microphone, so no OS permission
//!   prompt appears.
//!
//! Noise suppression ([`noise`]): Off, Standard (libwebrtc's suppressor) or Strong
//! (DeepFilterNet3 after echo cancellation, with RNNoise and then Standard to fall back
//! on), switched live during a call.
//!
//! Devices ([`devices`]): listed without opening them, switched during a call (a switch
//! finishing late leaves the microphone as mute and hang-up left it), and listed again
//! every couple of seconds while a call is up, since the SDK doesn't pass on libwebrtc's
//! own device-change notice. On Windows, going back to the system default after a pick
//! takes a restart of the app, and says so (`CallError::RestartNeeded`). When the devices won't open (permission denied,
//! none there), the connect fails with [`CallError::Devices`] and the call waits in
//! `CallState::NoDevices` instead of reopening them every few seconds.
//!
//! Everyone equally loud (`even`): each person's voice evened out as it is played, before
//! it is mixed with the others'.
//!
//! Direct connections (`direct`): between two people, a voice can also go straight from
//! one computer to the other, beside the media server's copy, and each side changes
//! between the two while both play. Client-core says when.
//!
//! Playout (`playout`): on macOS, started again when an output's channel count or
//! sample rate changes under a call (a Bluetooth headset moving between its music and
//! call profiles), which libwebrtc's device module mostly doesn't follow by itself.
//!
//! "Test my mic" ([`monitor`]): the microphone through a call's own noise suppression
//! chain, played back live, outside a call.
//!
//! How a call is doing ([`stats`]) comes from libwebrtc's own stats, read when
//! client-core asks (about once a second during a call).
//!
//! Who is speaking: the others as LiveKit reports them (judged every 100 ms with the
//! settings in docs/self-hosting.md), and you from your microphone's level, read here
//! every 100 ms ([`meter`]), which lights your ring within about 0.15 s.
//!
//! Muting shuts a [`gate`] first, so from then on the microphone's sound is silence on
//! this device, before the media server hears of it. It keeps the track published.
//! libwebrtc (LiveKit's fork) then also stops capturing once every track it sends is
//! muted, which should turn the OS's "microphone in use" indicator off while muted, at
//! the cost of restarting capture on unmute. While it sends another sound, as your share's,
//! it goes on capturing: then from no microphone, as the device is closed unless a
//! microphone track is open (`call/microphone.rs`). Not yet seen on a real Mac. Why not
//! unpublish instead, and per-person volume (not in the SDK): see "Microphone indicator"
//! and "Per-person volume" in docs/research/livekit-spike.md.
//!
//! Screen sharing (M2b slice 2): your share captured by a [`capture::ScreenSource`]
//! (ScreenCaptureKit on macOS, the SDK's capturer elsewhere; generated frames for
//! headless calls) and published as one H.264 `screen_share` track, tuned for text
//! (`share`). Others' shares are received only while watched; on macOS their frames
//! reach the UI as the decoder's own `CVPixelBuffer`s ([`pixel_buffer`]); elsewhere as
//! BGRA, converted from the decoder's I420 before the UI hears of the frame.
//!
//! Camera (camera plan slice 3): your camera from a [`capture::CameraSource`] (this
//! platform's, [`capture::cameras`], with devices: AVFoundation on macOS, Media
//! Foundation on Windows, none yet on Linux; a [`capture::TestCamera`] for headless calls, or given with
//! [`LiveKitEngine::with_cameras`]), through one stage to
//! a simulcast `camera` track ([`camera`]). Others' cameras are received only while
//! watched, at the size they're drawn, as shares are.
//!
//! Joining fast: what the first call in a run would wait for is done before one
//! ([`CallEngine::get_ready`]), and signalling's connection is ours, so it can be opened on
//! the click (`signalling`).
//!
//! A shared terminal's text ([`packets`]) goes as data, to the people it's addressed to.

mod announcing;
mod arriving;
mod asides;
mod awake;
mod call;
mod camera;
pub mod capture;
pub mod clips;
#[cfg(target_os = "macos")]
mod core_audio;
mod devices;
mod direct;
mod ear;
mod even;
mod gate;
mod headless;
#[cfg(any(target_os = "windows", test))]
mod lost;
mod meter;
pub mod neteq;
mod noise;
mod own_volumes;
mod packets;
mod playout;
mod quieter;
mod receiving;
mod reception;
mod rights;
mod sent;
mod share;
mod signalling;
pub mod soundboard;
pub mod speech;
mod stats;
mod taking_out;
mod unheard;
pub mod videos;

use std::fmt;
use std::sync::Arc;

use livekit::rtc_engine::lk_runtime::LkRuntime;
use yapp_client_core::call::{
    AudioDeviceLists, BoxFuture, CallControls, CallEngine, CallError, CallEvents, Camera,
    Connected, DeviceSelection, MediaPass, OnlySoundSupport, OpenCamera, PersonVolumes,
    PreviewRequest, ProgramSound, ShareSource, ShareSupport,
};
use yapp_protocol::http::MediaEngine;

pub use headless::{Headless, Hear, Pace, SAMPLE_RATE, SAMPLES_PER_FRAME, Say};
pub use noise::monitor::{Monitor, MonitorFeed, MonitorPlayback, meter, monitor};
pub use share::ShareSize;

/// On Windows the graphics chip encodes what you share, where it's good at it (`share::chip`).
/// With `false` it never does. Goes for the whole app, and at once. Elsewhere nothing changes.
pub fn encode_shares_on_chip(on: bool) {
    #[cfg(target_os = "windows")]
    share::chip::use_chip(on);
    #[cfg(not(target_os = "windows"))]
    let _ = on;
}
#[cfg(target_os = "macos")]
pub use share::{PixelBuffer, pixel_buffer};
#[cfg(feature = "testing")]
pub use signalling::trust;

use crate::camera::Cameras;
use crate::capture::{CameraSource, ScreenSource, TestCamera, TestPattern};
use crate::even::EvenVoices;

/// Connects calls to a LiveKit server.
#[derive(Clone)]
pub struct LiveKitEngine {
    audio: Audio,
    /// What shares capture.
    screens: Arc<dyn ScreenSource>,
    /// How large shares are sent, where the server allows it.
    share_size: ShareSize,
    /// What the camera opens, if this engine has one.
    cameras: Option<Cameras>,
    /// Makes everyone equally loud. Here rather than in a call, so a call that connects
    /// again remembers how loud each person is.
    voices: Arc<EvenVoices>,
    /// Gets the sound of others' shares instead of the speakers, for tests and walks.
    share_ear: Option<Hear>,
    #[cfg(test)]
    share_witness: Option<arriving::witness::Witness>,
}

/// Where a call's audio comes from and goes to.
#[derive(Clone)]
enum Audio {
    Devices,
    Headless(Headless),
}

impl LiveKitEngine {
    /// Calls with the microphone and speakers, with echo cancellation, automatic gain and
    /// the call's noise suppression.
    /// Shares capture with this platform's capturer ([`capture::platform`]), and the
    /// camera opens this platform's cameras ([`capture::cameras`]), if it has them.
    pub fn devices() -> Self {
        LiveKitEngine {
            audio: Audio::Devices,
            screens: capture::platform(),
            share_size: ShareSize::default(),
            cameras: capture::cameras().map(Cameras::new),
            voices: Arc::default(),
            share_ear: None,
            #[cfg(test)]
            share_witness: None,
        }
    }

    /// Calls without devices: `audio` says what is sent and gets what is heard. Shares
    /// send a [`TestPattern`], and the camera a [`TestCamera`].
    pub fn headless(audio: Headless) -> Self {
        LiveKitEngine {
            audio: Audio::Headless(audio),
            screens: Arc::new(TestPattern::default()),
            share_size: ShareSize::default(),
            cameras: Some(Cameras::new(Arc::new(TestCamera::default()))),
            voices: Arc::default(),
            share_ear: None,
            #[cfg(test)]
            share_witness: None,
        }
    }

    /// The camera opens from `cameras` (a [`TestCamera`] in dev builds, to walk the app
    /// without hardware).
    pub fn with_cameras(mut self, cameras: Arc<dyn CameraSource>) -> Self {
        self.cameras = Some(Cameras::new(cameras));
        self
    }

    /// `witness` sees what's played of others' shares.
    #[cfg(test)]
    pub(crate) fn with_share_witness(mut self, witness: arriving::witness::Witness) -> Self {
        self.share_witness = Some(witness);
        self
    }

    /// `hear` gets the sound of others' shares instead of the speakers, at your volume:
    /// silence while it isn't to be heard, and nothing at all of a share not received. Apart
    /// from [`Headless::hear`], which gets voices.
    pub fn with_share_ear(mut self, hear: Hear) -> Self {
        self.share_ear = Some(hear);
        self
    }

    /// Whether calls open the microphone and the speakers.
    pub fn has_devices(&self) -> bool {
        matches!(self.audio, Audio::Devices)
    }

    /// Shares capture with `screens` instead.
    pub fn with_screens(mut self, screens: Arc<dyn ScreenSource>) -> Self {
        self.screens = screens;
        self
    }

    /// Shares are sent in `size` at most, where the server allows it, and no larger than somebody
    /// watching can use. Nothing in the app asks for another than the default yet.
    pub fn with_share_size(mut self, size: ShareSize) -> Self {
        self.share_size = size;
        self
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
            .field("screens", &self.screens)
            .field("share_size", &self.share_size)
            .field("cameras", &self.cameras)
            .field("share_ear", &self.share_ear.is_some())
            .finish()
    }
}

impl CallEngine for LiveKitEngine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        let devices = matches!(self.audio, Audio::Devices);
        Box::pin(async move {
            if !devices {
                return Ok(AudioDeviceLists::default());
            }
            tokio::task::spawn_blocking(devices::list)
                .await
                .map_err(|e| CallError::Devices(format!("listing them stopped: {e}")))?
        })
    }

    fn share_support(&self) -> ShareSupport {
        self.screens.support()
    }

    fn has_camera(&self) -> bool {
        self.cameras.is_some()
    }

    fn allow_camera(&self) -> BoxFuture<'static, Result<(), CallError>> {
        match self.cameras.clone() {
            Some(cameras) => Box::pin(camera::allow(cameras.source)),
            None => Box::pin(async { Err(CallError::Camera("this app has no camera".into())) }),
        }
    }

    fn cameras(&self) -> BoxFuture<'static, Result<Vec<Camera>, CallError>> {
        match self.cameras.clone() {
            Some(cameras) => Box::pin(camera::listed(cameras.source)),
            None => Box::pin(async { Ok(Vec::new()) }),
        }
    }

    fn preview_camera(
        &self,
        request: PreviewRequest,
    ) -> BoxFuture<'static, Result<Box<dyn OpenCamera>, CallError>> {
        match self.cameras.clone() {
            Some(cameras) => {
                let finders = camera::effects::finders();
                Box::pin(camera::own_view(cameras, finders, request))
            }
            None => Box::pin(async { Err(CallError::Camera("this app has no camera".into())) }),
        }
    }

    fn share_sources(&self) -> BoxFuture<'_, Result<Vec<ShareSource>, CallError>> {
        let screens = self.screens.clone();
        Box::pin(async move {
            // Listing asks the window server: not on an async worker.
            tokio::task::spawn_blocking(move || screens.sources())
                .await
                .map_err(|e| CallError::Share(format!("listing them stopped: {e}")))?
                .map_err(|e| CallError::Share(e.to_string()))
        })
    }

    fn only_sound_support(&self) -> OnlySoundSupport {
        self.screens.programs_support()
    }

    fn program_sounds(&self) -> BoxFuture<'_, Result<Vec<ProgramSound>, CallError>> {
        let screens = self.screens.clone();
        Box::pin(async move {
            // Listing asks the system about each: not on an async worker.
            tokio::task::spawn_blocking(move || screens.programs())
                .await
                .map_err(|e| CallError::Share(format!("listing them stopped: {e}")))?
                .map_err(|e| CallError::Share(e.to_string()))
        })
    }

    fn get_ready(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {
            let made = tokio::task::spawn_blocking(|| {
                signalling::make_ready();
                // Let go of again: the first factory in a process takes libwebrtc a tenth of
                // a second, those after it a millisecond. Making one touches no audio device:
                // the platform's audio module is made for a `PlatformAudio` alone
                // (`AdmProxy::EnsurePlatformAdmCreated`, third_party/webrtc-sys).
                drop(LkRuntime::instance());
            });
            let _ = made.await;
        })
    }

    fn expect_call(&self, url: Option<&str>) {
        signalling::expect_call(url);
    }

    fn connect(
        &self,
        pass: MediaPass,
        controls: CallControls,
        people: PersonVolumes,
        devices: DeviceSelection,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        let engine = self.clone();
        Box::pin(async move {
            let (call, (input, output)) =
                call::LiveKitCall::connect(engine, pass, controls, people, devices, events).await?;
            Ok(Connected {
                call: Box::new(call),
                input,
                output,
            })
        })
    }
}

#[cfg(test)]
mod ready_tests {
    use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;

    use super::*;

    /// Getting ready mustn't make the platform's audio module, which would wake the audio
    /// system for everyone who signs in: while there's none, the factory knows no devices
    /// (`AdmProxy::PlayoutDevices`), whatever this machine has.
    #[tokio::test]
    async fn getting_ready_makes_no_audio_module() {
        let held = LkRuntime::instance();
        LiveKitEngine::devices().get_ready().await;
        assert_eq!(held.pc_factory().playout_devices(), 0);
        assert_eq!(held.pc_factory().recording_devices(), 0);
        assert!(!held.pc_factory().playout_is_initialized());
        assert!(!held.pc_factory().recording_is_initialized());
    }
}
