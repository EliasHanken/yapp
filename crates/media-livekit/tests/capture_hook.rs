//! The capture post-processing hook our webrtc-sys patch adds (third_party/README.md),
//! driven through a standalone audio processing module: the same hook the device
//! module's audio processing runs, without opening a microphone.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::native::capture_processing::{CaptureProcessor, frames_captured};

const RATE: i32 = 48_000;
const FRAME: usize = 480;

/// Multiplies what it is given by `gain`, and notes what it saw.
struct Scale {
    gain: f32,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    format: Option<(i32, i32)>,
    frames: usize,
    peak: f32,
}

impl CaptureProcessor for Scale {
    fn initialize(&mut self, sample_rate_hz: i32, num_channels: i32) {
        self.seen.lock().unwrap().format = Some((sample_rate_hz, num_channels));
    }

    fn process(&mut self, _channel: usize, samples: &mut [f32]) {
        let mut seen = self.seen.lock().unwrap();
        seen.frames += 1;
        assert_eq!(samples.len(), FRAME, "10 ms at 48 kHz");
        for s in samples.iter_mut() {
            seen.peak = seen.peak.max(s.abs());
            *s *= self.gain;
        }
    }
}

fn tone(n: usize) -> Vec<i16> {
    (0..FRAME)
        .map(|i| {
            let t = (n * FRAME + i) as f32 / RATE as f32;
            ((std::f32::consts::TAU * 440.0 * t).sin() * 8_000.0) as i16
        })
        .collect()
}

fn peak(frame: &[i16]) -> i16 {
    frame.iter().map(|s| s.saturating_abs()).max().unwrap()
}

#[test]
fn a_processor_set_in_the_slot_changes_what_comes_out_until_it_is_cleared() {
    let mut apm = AudioProcessingModule::new(false, false, false, false);
    let slot = apm.capture_post_processor();
    let run = |apm: &mut AudioProcessingModule, n| {
        let mut frame = tone(n);
        apm.process_stream(&mut frame, RATE, 1).unwrap();
        frame
    };

    let captured = frames_captured();
    assert!(peak(&run(&mut apm, 0)) > 7_000, "empty, the audio passes");
    assert!(frames_captured() > captured, "and is counted");

    let seen = Arc::new(Mutex::new(Seen::default()));
    slot.set(Box::new(Scale {
        gain: 0.0,
        seen: seen.clone(),
    }));
    let silenced: Vec<i16> = (1..5).flat_map(|n| run(&mut apm, n)).collect();
    assert_eq!(peak(&silenced), 0, "a processor that zeroes silences it");
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.format, Some((RATE, 1)), "told the format first");
        assert_eq!(seen.frames, 4);
        assert!(
            seen.peak > 7_000.0 && seen.peak <= 8_001.0,
            "samples arrive scaled as 16-bit PCM: {}",
            seen.peak
        );
    }

    // Swapped while running: the next frame goes to the new one.
    slot.set(Box::new(Scale {
        gain: 0.5,
        seen: Arc::new(Mutex::new(Seen::default())),
    }));
    let halved = peak(&run(&mut apm, 5));
    assert!((3_500..=4_100).contains(&halved), "{halved}");

    slot.clear();
    assert!(
        peak(&run(&mut apm, 6)) > 7_000,
        "cleared, the audio passes again"
    );
}

#[test]
fn a_processor_that_panics_leaves_the_audio_passing_instead_of_aborting() {
    struct Panics;
    impl CaptureProcessor for Panics {
        fn initialize(&mut self, _: i32, _: i32) {}
        fn process(&mut self, _: usize, _: &mut [f32]) {
            panic!("a bug in a processor");
        }
    }
    let mut apm = AudioProcessingModule::new(false, false, false, false);
    apm.capture_post_processor().set(Box::new(Panics));
    for n in 0..3 {
        let mut frame = tone(n);
        apm.process_stream(&mut frame, RATE, 1).unwrap();
        assert!(peak(&frame) > 7_000);
    }
}

#[test]
fn setting_a_processor_never_holds_up_the_capture_thread() {
    /// Takes its time to set up, as a processor that allocates might.
    struct SlowStart;
    impl CaptureProcessor for SlowStart {
        fn initialize(&mut self, _: i32, _: i32) {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        fn process(&mut self, _: usize, _: &mut [f32]) {}
    }
    let mut apm = AudioProcessingModule::new(false, false, false, false);
    let slot = apm.capture_post_processor();
    // The format is known: a new processor is set up as it is set.
    apm.process_stream(&mut tone(0), RATE, 1).unwrap();
    let setting = std::thread::spawn(move || slot.set(Box::new(SlowStart)));
    std::thread::sleep(std::time::Duration::from_millis(50));
    let started = std::time::Instant::now();
    apm.process_stream(&mut tone(1), RATE, 1).unwrap();
    let took = started.elapsed();
    setting.join().unwrap();
    assert!(
        took < std::time::Duration::from_millis(100),
        "the capture thread waited {took:?} for a processor being set up"
    );
}
