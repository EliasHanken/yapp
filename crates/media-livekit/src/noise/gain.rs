//! Gain control, last in every preset's chain: libwebrtc's own (AGC2, adaptive digital),
//! in an audio processing module of its own with nothing else on. It takes the place of
//! the device module's, which runs before our processor (docs/research/noise-suppression.md,
//! section 3.1).
//!
//! It can't tell the person at the microphone from others in the room: it lifts whatever
//! speech it hears, so in every pause it brings the others up. So it starts at nothing
//! and gives no more than a quiet microphone needs. In a call the listener's own levelling
//! (`crate::even`) does the rest, up to 12 dB more. Measured:
//! docs/research/only-your-voice.md.

use livekit::webrtc::native::apm::AudioProcessingModule;

/// The most a call lifts a microphone, in dB: with the listener's levelling, enough for a
/// very quiet one (-40 dBFS). Less lifts the people around you less, but on a desk Strong
/// takes a few dB of a voice too, and a quiet person must still be heard.
pub(crate) const IN_A_CALL: f32 = 12.0;
/// The most a recording lifts it: whoever plays it has no levelling to do the rest.
pub(crate) const RECORDED: f32 = 20.0;
/// Where it starts, in dB: a voice isn't too loud before the gain has heard it.
const AT_FIRST: f32 = 0.0;

pub(crate) struct Gain {
    apm: AudioProcessingModule,
    /// One frame as 16-bit PCM, which the module takes.
    pcm: Vec<i16>,
}

impl Gain {
    /// Gives at most `most` dB.
    pub(crate) fn new(most: f32) -> Self {
        Gain {
            apm: AudioProcessingModule::gain_control(AT_FIRST, most),
            pcm: Vec::with_capacity(super::FRAME),
        }
    }

    /// Levels one 10 ms mono frame at `rate`, scaled as 16-bit PCM, in place. A frame the
    /// module refuses passes as it is.
    pub(crate) fn process(&mut self, samples: &mut [f32], rate: u32) {
        if samples.len() > self.pcm.capacity() {
            return;
        }
        self.pcm.clear();
        self.pcm.extend(
            samples
                .iter()
                .map(|s| s.round().clamp(-32_768.0, 32_767.0) as i16),
        );
        if self
            .apm
            .process_stream(&mut self.pcm, rate as i32, 1)
            .is_ok()
        {
            for (s, p) in samples.iter_mut().zip(&self.pcm) {
                *s = f32::from(*p);
            }
        }
    }
}
