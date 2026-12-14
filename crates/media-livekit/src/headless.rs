//! Calls without audio devices, for bots and tests: what is sent comes from a function,
//! and what is heard goes to one. Audio here is 48 kHz mono, 16-bit, in 10 ms frames.

use std::f64::consts::TAU;
use std::sync::Arc;

use futures_util::StreamExt as _;
use livekit::prelude::RemoteAudioTrack;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use tokio::task::JoinHandle;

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
}

/// How much of what was heard is a tone at `hz`, from 0 (none of it) to 1 (nothing
/// else): for a bot or test to tell who it hears, as [`Headless::tone`] says them.
///
/// Measured in 100 ms blocks (each one frequency bin of the block's discrete Fourier
/// transform, 10 Hz wide, against all of the block's power), and the median block taken:
/// so silence, dropouts and the phase jumps a jitter buffer leaves don't count against
/// it, and tones 50 Hz or more apart don't count for each other. Silence is 0.
pub fn tone_share(samples: &[i16], hz: f64) -> f64 {
    const BLOCK: usize = SAMPLE_RATE as usize / 10;
    let step = TAU * hz / f64::from(SAMPLE_RATE);
    let mut shares: Vec<f64> = samples
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .filter_map(|block| {
            let (mut re, mut im, mut power) = (0.0, 0.0, 0.0);
            for (i, &sample) in block.iter().enumerate() {
                let (x, angle) = (f64::from(sample), step * i as f64);
                re += x * angle.cos();
                im -= x * angle.sin();
                power += x * x;
            }
            // A sine of amplitude A over N samples: |X|² = (AN/2)², power = A²N/2.
            (power > 0.0).then(|| 2.0 * (re * re + im * im) / (BLOCK as f64 * power))
        })
        .collect();
    if shares.is_empty() {
        return 0.0;
    }
    shares.sort_by(f64::total_cmp);
    shares[shares.len() / 2].min(1.0)
}

/// Sends `say`'s frames into `source` at real time (`capture_frame` waits while its
/// queue is full), until the source goes away.
pub(crate) fn speak(source: NativeAudioSource, say: Say) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut samples = vec![0i16; SAMPLES_PER_FRAME];
        for n in 0u64.. {
            say(n, &mut samples);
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

    fn said(say: &Say, frames: u64) -> Vec<i16> {
        let mut out = vec![0; SAMPLES_PER_FRAME * frames as usize];
        for (n, frame) in out.chunks_mut(SAMPLES_PER_FRAME).enumerate() {
            say(n as u64, frame);
        }
        out
    }

    #[test]
    fn a_tone_is_found_at_its_own_pitch_and_not_at_its_neighbours() {
        let heard = said(&Headless::tone(550.0), 50);
        assert!(tone_share(&heard, 550.0) > 0.95);
        assert!(tone_share(&heard, 440.0) < 0.05);
        assert!(tone_share(&heard, 660.0) < 0.05);
        assert_eq!(
            tone_share(&vec![0; heard.len()], 550.0),
            0.0,
            "silence is no tone"
        );
    }

    #[test]
    fn a_tone_with_gaps_and_jumps_in_it_is_still_found() {
        // What loss concealment and a jitter buffer leave of a tone: dropouts, and the
        // phase jumping where audio was stretched or cut.
        let mut heard = said(&Headless::tone(660.0), 50);
        for (i, block) in heard.chunks_mut(SAMPLES_PER_FRAME * 3).enumerate() {
            if i % 4 == 0 {
                block.fill(0);
            }
        }
        heard.drain(1_000..1_137);
        heard.drain(9_000..9_311);
        assert!(tone_share(&heard, 660.0) > 0.7);
        assert!(tone_share(&heard, 550.0) < 0.1);
    }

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
