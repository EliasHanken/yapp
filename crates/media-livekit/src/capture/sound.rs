//! Where the sound of a screen share comes from: one small interface, [`SoundSource`],
//! beside the one for its picture ([`super::OpenSource`]). It's captured only once the person
//! turns it on for that share, and apart from the picture, so neither can stop the other.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_client_core::call::{CaptureEnd, SoundOf, Unheard};

use super::{Capture, CaptureError};
use crate::headless::SAMPLE_RATE;

/// Left and right.
pub const CHANNELS: usize = 2;

/// How much libwebrtc takes ahead, in ms. Sound comes as it's played, so there's hardly ever
/// that much waiting: this is how far it may fall behind.
const QUEUE_MS: u32 = 100;

/// Pieces waiting for libwebrtc, each some 20 ms. Any that come on top of it are dropped.
const WAITING: usize = 10;

/// 10 ms, as libwebrtc takes it.
const FRAME: usize = SAMPLE_RATE as usize / 100 * CHANNELS;

/// The sound that can go with a share.
#[derive(Clone)]
pub struct ShareSound {
    /// What it's the sound of, to tell the person.
    pub of: SoundOf,
    pub source: Arc<dyn SoundSource>,
}

/// Captures the sound of what is shared.
pub trait SoundSource: Send + Sync {
    /// Capture it into `out` until the [`Capture`] is dropped. If it stops by itself, say so
    /// with [`SoundOut::ended`]. May block (call it off the async workers). Must never bring
    /// up a permission prompt (on macOS the sound of a program does, for that is the only way
    /// to be asked there), and never capture anything this app plays: others in the call would
    /// hear themselves. If that can't be ruled out, it fails.
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError>;
}

/// Where a capture sends its sound. Cheap to clone.
#[derive(Clone)]
pub struct SoundOut {
    to: mpsc::Sender<Vec<i16>>,
    ended: Arc<dyn Fn(CaptureEnd) + Send + Sync>,
    unheard: Arc<dyn Fn(Option<Unheard>) + Send + Sync>,
    said_ended: Arc<AtomicBool>,
}

impl SoundOut {
    /// Sound goes to the first of what's returned, through the task that is second, until
    /// that is aborted; `ended` hears once if capture stops by itself.
    pub(crate) fn new(
        ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
    ) -> (Self, NativeAudioSource, JoinHandle<()>) {
        let options = AudioSourceOptions::default();
        let source = NativeAudioSource::new(options, SAMPLE_RATE, CHANNELS as u32, QUEUE_MS);
        let (out, pieces) = SoundOut::channel(ended);
        let feeding = yapp_client_core::spawning::spawn(feed(pieces, source.clone()));
        (out, source, feeding)
    }

    /// Sound goes to what's returned; `ended` hears once if capture stops by itself.
    pub fn channel(
        ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
    ) -> (Self, mpsc::Receiver<Vec<i16>>) {
        let (to, pieces) = mpsc::channel(WAITING);
        let out = SoundOut {
            to,
            ended: Arc::new(ended),
            unheard: Arc::new(|_| {}),
            said_ended: Arc::default(),
        };
        (out, pieces)
    }

    /// `unheard` hears why there is nothing to hear, each time that changes, where the capture
    /// can tell.
    pub fn with_unheard(self, unheard: impl Fn(Option<Unheard>) + Send + Sync + 'static) -> Self {
        SoundOut {
            unheard: Arc::new(unheard),
            ..self
        }
    }

    /// Send some sound, captured now: 48 kHz, left and right in turn, of any length. Never
    /// waits.
    pub fn sound(&self, samples: Vec<i16>) {
        if self.to.try_send(samples).is_err() {
            tracing::trace!("a piece of a share's sound was dropped");
        }
    }

    /// There is nothing to hear for that reason, or for none that's known any more.
    pub fn unheard(&self, why: Option<Unheard>) {
        (self.unheard)(why);
    }

    /// Capture stopped by itself. Said once, however often called.
    pub fn ended(&self, why: CaptureEnd) {
        if !self.said_ended.swap(true, Ordering::SeqCst) {
            (self.ended)(why);
        }
    }
}

impl fmt::Debug for SoundOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SoundOut")
    }
}

/// Hands what comes to `source`, 10 ms at a time.
async fn feed(mut pieces: mpsc::Receiver<Vec<i16>>, source: NativeAudioSource) {
    let mut left = Vec::new();
    while let Some(piece) = pieces.recv().await {
        left.extend(piece);
        let (frames, rest) = left.as_chunks::<FRAME>();
        let whole = left.len() - rest.len();
        for data in frames {
            let frame = AudioFrame {
                data: data.as_slice().into(),
                sample_rate: SAMPLE_RATE,
                num_channels: CHANNELS as u32,
                samples_per_channel: (FRAME / CHANNELS) as u32,
            };
            if source.capture_frame(&frame).await.is_err() {
                return;
            }
        }
        left.drain(..whole);
    }
}
