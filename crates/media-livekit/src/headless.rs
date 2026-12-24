//! Calls without audio devices, for bots and tests: what is sent comes from a function,
//! and what is heard goes to one. Audio here is 48 kHz mono, 16-bit, in 10 ms frames.

use std::f64::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::prelude::RemoteAudioTrack;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use tokio::task::JoinHandle;
use tokio::time::interval;

use crate::gate::Gated;
use crate::noise::clock::{self, SharedClock};

pub const SAMPLE_RATE: u32 = 48_000;
pub const SAMPLES_PER_FRAME: usize = (SAMPLE_RATE / 100) as usize;

/// Fills frame number `n` (from 0) of what is sent.
pub type Say = Arc<dyn Fn(u64, &mut [i16]) + Send + Sync>;
/// Gets each frame heard, with who sent it (their identity in the room).
pub type Hear = Arc<dyn Fn(&str, &[i16]) + Send + Sync>;

/// Audio for a call without devices.
#[derive(Clone)]
pub struct Headless {
    pub say: Say,
    pub hear: Option<Hear>,
    pub pace: Pace,
}

/// How a headless call hands what it says to libwebrtc.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pace {
    /// Up to 100 ms queued ahead, as fast as libwebrtc takes it: steady for bots and
    /// tests on a busy machine, but the queue is that much more delay. Noise suppression
    /// takes the time it needs, too: Strong never gives way to a lighter suppressor
    /// because the machine was busy.
    #[default]
    Queued,
    /// One frame each 10 ms, straight in with no queue, as a microphone hands them
    /// over: for measuring delay (tests/mouth_to_ear.rs). A late tick sends its frames
    /// back to back, as a microphone's buffer would.
    Live,
}

impl Pace {
    /// How much the call's audio source queues, in ms.
    pub(crate) fn queue_ms(self) -> u32 {
        match self {
            Pace::Queued => 100,
            Pace::Live => 0,
        }
    }

    /// The time the noise suppression's budget goes by.
    pub(crate) fn clock(self) -> SharedClock {
        match self {
            Pace::Queued => clock::untimed(),
            Pace::Live => clock::system(),
        }
    }
}

impl Headless {
    /// A steady sine tone at `hz`, about a quarter of full scale.
    pub fn tone(hz: f64) -> Say {
        Arc::new(move |n, frame| {
            let start = n * SAMPLES_PER_FRAME as u64;
            for (i, sample) in frame.iter_mut().enumerate() {
                let t = (start + i as u64) as f64 / f64::from(SAMPLE_RATE);
                // In range: |sin| <= 1, so this stays within ±8000.
                *sample = ((TAU * hz * t).sin() * 8_000.0) as i16;
            }
        })
    }

    /// Something like speech, for trying the app without a microphone: a voice's overtones
    /// in syllables, and a breath after every few.
    #[cfg(any(test, debug_assertions, feature = "testing"))]
    pub fn speech() -> Say {
        Arc::new(|n, frame| {
            let start = n * SAMPLES_PER_FRAME as u64;
            for (i, sample) in frame.iter_mut().enumerate() {
                let t = (start + i as u64) as f64 / f64::from(SAMPLE_RATE);
                let voice: f64 = (1..=5)
                    .map(|n| (TAU * 140.0 * f64::from(n) * t).sin() / f64::from(n))
                    .sum();
                let syllable = (TAU * 2.2 * t).sin().max(0.0);
                let breath = if t % 3.0 < 2.3 { 1.0 } else { 0.0 };
                // In range: the overtones add up to less than 2.3.
                *sample = (voice * syllable * breath * 6_500.0) as i16;
            }
        })
    }
}

/// Sends `say`'s frames into `source` at real time, through `processor` as a microphone's
/// would go, until the source goes away. [`Pace::Queued`]: `capture_frame` waits while
/// the source's queue is full. [`Pace::Live`]: a frame each 10 ms, into a source
/// without a queue.
pub(crate) fn speak(
    source: NativeAudioSource,
    say: Say,
    pace: Pace,
    mut processor: Gated,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut samples = vec![0i16; SAMPLES_PER_FRAME];
        let mut scaled = vec![0f32; SAMPLES_PER_FRAME];
        let mut tick = (pace == Pace::Live).then(|| interval(Duration::from_millis(10)));
        for n in 0u64.. {
            if let Some(tick) = tick.as_mut() {
                tick.tick().await;
            }
            say(n, &mut samples);
            for (f, s) in scaled.iter_mut().zip(&samples) {
                *f = f32::from(*s);
            }
            processor.process_frame(&mut scaled);
            for (s, f) in samples.iter_mut().zip(&scaled) {
                // In range after the clamp.
                *s = f.round().clamp(-32_768.0, 32_767.0) as i16;
            }
            let frame = AudioFrame {
                data: samples.as_slice().into(),
                sample_rate: SAMPLE_RATE,
                num_channels: 1,
                samples_per_channel: SAMPLES_PER_FRAME as u32,
            };
            if source.capture_frame(&frame).await.is_err() {
                return;
            }
        }
    })
}

/// Hands each frame of `track` to `hear`, until the track ends.
pub(crate) fn listen(track: &RemoteAudioTrack, identity: String, hear: Hear) -> JoinHandle<()> {
    let mut stream = NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
    tokio::spawn(async move {
        while let Some(frame) = stream.next().await {
            hear(&identity, &frame.data);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_continues_smoothly_from_frame_to_frame() {
        let tone = Headless::tone(440.0);
        let (mut a, mut b) = (vec![0; SAMPLES_PER_FRAME], vec![0; SAMPLES_PER_FRAME]);
        tone(0, &mut a);
        tone(1, &mut b);
        let step = (TAU * 440.0 / f64::from(SAMPLE_RATE)).sin() * 8_000.0;
        let jump = (i32::from(b[0]) - i32::from(a[SAMPLES_PER_FRAME - 1])).abs();
        assert!(
            f64::from(jump) <= step.abs() + 1.0,
            "no click between frames"
        );
        assert!(a.iter().any(|s| *s > 7_000) && a.iter().any(|s| *s < -7_000));
    }
}
