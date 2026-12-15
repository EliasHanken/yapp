//! Gain control after our suppressor: libwebrtc's own (AGC2, adaptive digital), in an
//! audio processing module of its own with nothing else on. Strong turns off the device
//! module's gain control, which runs before our processor; this takes its place, after
//! the noise is gone (docs/research/noise-suppression.md, section 3.1).

use livekit::webrtc::native::apm::AudioProcessingModule;

pub(crate) struct Gain {
    apm: AudioProcessingModule,
    /// One frame as 16-bit PCM, which the module takes.
    pcm: Vec<i16>,
}

impl Gain {
    pub(crate) fn new() -> Self {
        Gain {
            apm: AudioProcessingModule::new(false, true, false, false),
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
