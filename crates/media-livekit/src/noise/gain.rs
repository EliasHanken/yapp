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
    rate: u32,
    /// One frame as 16-bit PCM, which the module takes.
    pcm: Vec<i16>,
}

impl Gain {
    /// Gives at most `most` dB, once it's [configured](Self::configure).
    pub(crate) fn new(most: f32) -> Self {
        Gain {
            apm: AudioProcessingModule::gain_control(AT_FIRST, most),
            rate: 0,
            pcm: Vec::new(),
        }
    }

    /// The audio is at `rate` from now on. Allocates: not per frame.
    pub(crate) fn configure(&mut self, rate: u32) {
        self.rate = rate;
        self.pcm = vec![0; (rate / 100) as usize];
        if !self.pcm.is_empty() {
            // The module sets itself up on its first frame at a rate: here, on silence,
            // not on the audio thread.
            let _ = self.apm.process_stream(&mut self.pcm, rate as i32, 1);
        }
    }

    /// Levels one 10 ms mono frame, scaled as 16-bit PCM, in place. A frame that isn't
    /// 10 ms, or that the module refuses, passes as it is. So does one it panics on.
    pub(crate) fn process(&mut self, samples: &mut [f32]) {
        if samples.len() != self.pcm.len() || samples.is_empty() {
            return;
        }
        for (p, s) in self.pcm.iter_mut().zip(samples.iter()) {
            *p = s.round().clamp(-32_768.0, 32_767.0) as i16;
        }
        if self
            .apm
            .process_stream(&mut self.pcm, self.rate as i32, 1)
            .is_ok()
        {
            for (s, p) in samples.iter_mut().zip(&self.pcm) {
                *s = f32::from(*p);
            }
        }
    }

    /// One that panics on every 48 kHz frame: the module refuses to take 10 ms at
    /// 48 kHz for 44.1 kHz.
    #[cfg(test)]
    pub(crate) fn that_panics() -> Self {
        let mut gain = Gain::new(IN_A_CALL);
        gain.configure(48_000);
        gain.rate = 44_100;
        gain
    }
}
