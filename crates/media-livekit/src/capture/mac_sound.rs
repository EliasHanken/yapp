//! The sound of what's shared on macOS, from ScreenCaptureKit: the app whose window is
//! shared, all of it (macOS gives no less), or for a whole display everything this computer
//! plays. Never what this app plays ([`config`]): that's the call, and others would hear
//! themselves.
//!
//! A stream of its own on the filter the picture has, with no picture: so nothing is heard
//! before the person asks for it, and turning it on or off never touches the picture. It
//! needs no permission that the picture doesn't.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime};
use objc2_foundation::{NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCStream, SCStreamConfiguration, SCStreamOutput, SCStreamOutputType,
};
use yapp_client_core::call::CaptureEnd;

use super::mac::{StreamDelegate, begin};
use super::mac_running::{self, Known, LetGo};
use super::sound::{CHANNELS, SoundOut, SoundSource};
use super::{Capture, CaptureError};
use crate::headless::SAMPLE_RATE;

/// `'lpcm'`, and its flags for numbers with a fraction and for each channel by itself
/// (CoreAudioTypes).
const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
const IS_FLOAT: u32 = 1;
const IS_BIG_ENDIAN: u32 = 1 << 1;
const EACH_CHANNEL_BY_ITSELF: u32 = 1 << 5;

/// The sound of what a filter holds.
pub(super) struct FilterSound(pub(super) Retained<SCContentFilter>);

// SAFETY: an SCContentFilter is immutable once made, and ScreenCaptureKit takes it on any
// thread.
unsafe impl Send for FilterSound {}
unsafe impl Sync for FilterSound {}

/// What the stream is to deliver: 48 kHz in stereo, without this app's own sound. A picture
/// has to be asked for too: as small and as seldom as can be, and nobody takes it.
fn config() -> Retained<SCStreamConfiguration> {
    // SAFETY: plain setters on a fresh configuration.
    unsafe {
        let config = SCStreamConfiguration::new();
        config.setCapturesAudio(true);
        config.setExcludesCurrentProcessAudio(true);
        config.setSampleRate(SAMPLE_RATE as isize);
        config.setChannelCount(CHANNELS as isize);
        config.setWidth(2);
        config.setHeight(2);
        config.setMinimumFrameInterval(CMTime::new(1, 1));
        config.setShowsCursor(false);
        config
    }
}

impl SoundSource for FilterSound {
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError> {
        // SAFETY: a plain getter. The rule that can't break: no sound rather than our own.
        if !unsafe { config().excludesCurrentProcessAudio() } {
            let why = "this app's own sound can't be left out";
            return Err(CaptureError::Failed(why.into()));
        }
        let (filter, ended) = (FilterSound(self.0.clone()), out.clone());
        mac_running::run(
            move |known| filter.stream(&config(), &out, known),
            move |why| ended.ended(why),
        )
    }
}

impl FilterSound {
    /// A stream of it as `config` says, into `out`.
    fn stream(
        &self,
        config: &SCStreamConfiguration,
        out: &SoundOut,
        known: Known,
    ) -> Result<Capture, CaptureError> {
        let for_delegate = out.clone();
        let delegate = StreamDelegate::new(move |why| for_delegate.ended(why));
        // SAFETY: standard ScreenCaptureKit set-up with valid objects, as for the picture.
        unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &self.0,
                config,
                Some(ProtocolObject::from_ref(&*delegate)),
            );
            let let_go = known(Retained::as_ptr(&stream) as usize);
            delegate.goes_by(&let_go);
            let output = SoundOutput::new(out.clone(), let_go);
            let queue = DispatchQueue::new("dev.yapp.share.sound", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Audio,
                    Some(&queue),
                )
                .map_err(|e| CaptureError::Failed(e.localizedDescription().to_string()))?;
            begin(&stream)?;
            Ok(Capture::new(Running {
                stream,
                _output: output,
                _delegate: delegate,
                _queue: queue,
            }))
        }
    }
}

/// A stream capturing; stopped when dropped.
struct Running {
    stream: Retained<SCStream>,
    _output: Retained<SoundOutput>,
    _delegate: Retained<StreamDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: SCStream is thread safe (it is driven from its own queues); the output and
// delegate only hold a `SoundOut`, which is `Send + Sync`; dispatch queues are thread safe.
unsafe impl Send for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: stopping a stream we started; no completion handler.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

pub struct OutputIvars {
    out: SoundOut,
    let_go: LetGo,
    /// Sound came in a form we can't read: said once.
    unreadable: AtomicBool,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappShareSoundOutput"]
    #[ivars = OutputIvars]
    struct SoundOutput;

    unsafe impl NSObjectProtocol for SoundOutput {}

    unsafe impl SCStreamOutput for SoundOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind != SCStreamOutputType::Audio || self.ivars().let_go.is() {
                return;
            }
            let OutputIvars {
                out, unreadable, ..
            } = self.ivars();
            match read(sample) {
                Some(samples) => out.sound(samples),
                None if !unreadable.swap(true, Ordering::Relaxed) => {
                    out.ended(CaptureEnd::Failed("its sound is in an unknown form".into()));
                }
                None => {}
            }
        }
    }
);

impl SoundOutput {
    fn new(out: SoundOut, let_go: LetGo) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars {
            out,
            let_go,
            unreadable: AtomicBool::new(false),
        });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// How the numbers of a piece of sound lie.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Form {
    rate: u32,
    channels: usize,
    /// Left, right, left, right, or else all of the left and then all of the right.
    in_turn: bool,
}

/// The sound in `sample`, as [`SoundOut::sound`] takes it; `None` if it isn't in a form asked
/// for.
fn read(sample: &CMSampleBuffer) -> Option<Vec<i16>> {
    // SAFETY: plain getters on a sample buffer ScreenCaptureKit handed us, valid for this
    // call; the description belongs to the format, which is held meanwhile.
    let form = unsafe {
        let format = sample.format_description()?;
        let said = CMAudioFormatDescriptionGetStreamBasicDescription(&format);
        let said = said.as_ref()?;
        let flags = said.mFormatFlags;
        let floats = said.mFormatID == LINEAR_PCM
            && flags & IS_FLOAT != 0
            && flags & IS_BIG_ENDIAN == 0
            && said.mBitsPerChannel == 32;
        floats.then_some(Form {
            rate: said.mSampleRate as u32,
            channels: said.mChannelsPerFrame as usize,
            in_turn: flags & EACH_CHANNEL_BY_ITSELF == 0,
        })?
    };
    // SAFETY: as above; `bytes` has room for all that is copied.
    let bytes = unsafe {
        // Silence may come without any data.
        let Some(data) = sample.data_buffer() else {
            return Some(Vec::new());
        };
        let mut bytes = vec![0u8; data.data_length()];
        let to = NonNull::new(bytes.as_mut_ptr())?;
        if !bytes.is_empty() && data.copy_data_bytes(0, bytes.len(), to.cast()) != 0 {
            return None;
        }
        bytes
    };
    in_stereo(&bytes, form)
}

/// `bytes`, numbers from -1 to 1 lying as `form` says, as left and right in turn. One
/// channel goes to both sides. `None` for a form that wasn't asked for.
fn in_stereo(bytes: &[u8], form: Form) -> Option<Vec<i16>> {
    if form.rate != SAMPLE_RATE || !(1..=CHANNELS).contains(&form.channels) {
        return None;
    }
    let all: Vec<i16> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|number| f32::from_ne_bytes(*number))
        // In range: a number past the end stays at the end, and one that is none is 0.
        .map(|sample| (sample * 32_767.0).round() as i16)
        .collect();
    let each = all.len() / form.channels;
    let right = form.channels - 1;
    let at = |n, channel| match form.in_turn {
        true => all[n * form.channels + channel],
        false => all[channel * each + n],
    };
    Some((0..each).flat_map(|n| [at(n, 0), at(n, right)]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: [f32; 3] = [0.0, 0.5, 1.0];
    const RIGHT: [f32; 3] = [-0.5, -1.0, 0.0];
    const BOTH: [i16; 6] = [0, -16_384, 16_384, -32_767, 32_767, 0];

    fn bytes(samples: impl IntoIterator<Item = f32>) -> Vec<u8> {
        samples.into_iter().flat_map(f32::to_ne_bytes).collect()
    }

    fn form(channels: usize, in_turn: bool) -> Form {
        Form {
            rate: SAMPLE_RATE,
            channels,
            in_turn,
        }
    }

    #[test]
    fn left_and_right_come_in_turn_however_they_lay() {
        let apart = bytes(LEFT.into_iter().chain(RIGHT));
        assert_eq!(in_stereo(&apart, form(2, false)), Some(BOTH.to_vec()));
        let turns = bytes(LEFT.into_iter().zip(RIGHT).flat_map(|(l, r)| [l, r]));
        assert_eq!(in_stereo(&turns, form(2, true)), Some(BOTH.to_vec()));
    }

    #[test]
    fn one_channel_goes_to_both_sides_and_too_loud_stays_as_loud_as_can_be() {
        let loud = bytes([0.5, 2.0, -3.0]);
        let both = vec![16_384, 16_384, 32_767, 32_767, -32_768, -32_768];
        assert_eq!(in_stereo(&loud, form(1, false)), Some(both.clone()));
        assert_eq!(in_stereo(&loud, form(1, true)), Some(both));
        assert_eq!(in_stereo(&[], form(2, false)), Some(Vec::new()));
    }

    #[test]
    fn a_form_that_wasnt_asked_for_isnt_guessed_at() {
        let other_rate = Form {
            rate: 44_100,
            ..form(2, false)
        };
        assert_eq!(in_stereo(&bytes(LEFT), other_rate), None);
        assert_eq!(in_stereo(&bytes(LEFT), form(6, true)), None);
        assert_eq!(in_stereo(&bytes(LEFT), form(0, true)), None);
    }

    /// Making the configuration captures nothing.
    #[test]
    fn what_this_app_plays_is_always_left_out() {
        let config = config();
        // SAFETY: plain getters.
        unsafe {
            assert!(config.excludesCurrentProcessAudio());
            assert!(config.capturesAudio());
            assert_eq!(config.sampleRate(), 48_000);
            assert_eq!(config.channelCount(), 2);
        }
    }
}
