//! How loud a voice goes out, whatever the preset: right from its first second, no louder
//! in a pause, lifted when the microphone is quiet, and the same when the preset changes.
//! Recorded speech (tests/fixtures/) over and over; the clock stands still.
#![allow(clippy::unwrap_used)]

use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::native::capture_processing::CaptureProcessor as _;
use yapp_client_core::call::NoiseSuppression::{self, Off, Standard, Strong};

use super::clock::TestClock;
use super::near::Near;
use super::resample::Resampler;
use super::tests::{PanicsAt, db, fixture, offloaded_dfn3, power};
use super::{CaptureNoise, FRAME, IN_A_CALL, NoiseControl, RECORDED, Running, chain};

/// One saying of the sentence, in samples: the fixture's loud second.
const SAID: usize = FRAME * 90;
/// How loud a voice at an ordinary microphone is, and at a very quiet one, in dBFS.
const ORDINARY: f64 = -26.0;
pub(crate) const QUIET: f64 = -40.0;
/// People talking a few steps away, at an ordinary microphone.
const OTHERS: f64 = -46.0;

/// A microphone's chain as a device call runs it: libwebrtc's part (without echo
/// cancellation: nothing plays), then our processor.
struct Mic {
    /// Without and with libwebrtc's suppressor.
    webrtc: [AudioProcessingModule; 2],
    processor: CaptureNoise,
    control: NoiseControl,
    preset: NoiseSuppression,
}

impl Mic {
    /// With `dfn3` false Strong runs its fallback, as on a computer that's too busy.
    fn new(preset: NoiseSuppression, dfn3: bool) -> Mic {
        let clock = TestClock::still();
        let (mut processor, control) = CaptureNoise::with_clock(Some(IN_A_CALL), clock.clone());
        processor.initialize(48_000, 1);
        if dfn3 {
            control.offer_dfn3(Ok(offloaded_dfn3(clock)));
        }
        let mut mic = Mic {
            webrtc: [false, true].map(|ns| AudioProcessingModule::new(false, false, true, ns)),
            processor,
            control,
            preset,
        };
        mic.choose(preset);
        mic
    }

    fn choose(&mut self, preset: NoiseSuppression) {
        self.preset = preset;
        self.control.want(chain(preset).ml);
    }

    fn send(&mut self, heard: &[f32]) -> Vec<f32> {
        let webrtc = &mut self.webrtc[usize::from(chain(self.preset).webrtc_noise_suppression)];
        let mut sent = Vec::with_capacity(heard.len());
        for frame in heard.chunks(FRAME) {
            let mut pcm: Vec<i16> = frame.iter().map(|s| s.round() as i16).collect();
            webrtc.process_stream(&mut pcm, 48_000, 1).unwrap();
            let mut frame: Vec<f32> = pcm.iter().map(|s| f32::from(*s)).collect();
            self.processor.process_frame(&mut frame);
            sent.extend(frame);
        }
        sent
    }

    /// Says `sentence` `times` over: how much louder each comes out than it went in, in
    /// dB. The delay doesn't matter, as it repeats.
    fn say(&mut self, sentence: &[f32], times: usize) -> Vec<f64> {
        (0..times)
            .map(|_| loudness(&self.send(sentence)) - loudness(sentence))
            .collect()
    }
}

/// Every chain a microphone can go through: the presets, and Strong's fallback.
fn every_chain() -> [(&'static str, Mic); 4] {
    [
        ("Off", Mic::new(Off, true)),
        ("Standard", Mic::new(Standard, true)),
        ("Strong", Mic::new(Strong, true)),
        ("Strong's fallback", Mic::new(Strong, false)),
    ]
}

/// In dBFS.
pub(crate) fn loudness(audio: &[f32]) -> f64 {
    db(power(audio, std::slice::from_ref(&(0..audio.len()))) / f64::from(32_768.0_f32).powi(2))
}

/// The sentence at `level` dBFS.
pub(crate) fn sentence(level: f64) -> Vec<f32> {
    let clean = fixture("keyboard-clean.wav");
    let said = &clean[FRAME * 150..FRAME * 150 + SAID];
    let gain = 10_f64.powf((level - loudness(said)) / 20.0) as f32;
    said.iter().map(|s| s * gain).collect()
}

#[test]
fn an_ordinary_voice_starts_as_loud_as_it_goes_on() {
    for (name, mut mic) in every_chain() {
        let gains = mic.say(&sentence(ORDINARY), 15);
        let (first, settled) = (gains[0], gains[14]);
        eprintln!("{name}: {first:.1} dB at first, {settled:.1} dB settled");
        assert!(
            gains.iter().all(|g| (g - settled).abs() <= 6.0),
            "{name}: {gains:.1?}"
        );
        assert!(first <= settled + 1.0, "{name} starts loud: {gains:.1?}");
    }
}

#[test]
fn before_you_speak_the_people_around_you_arent_lifted() {
    for (name, mut mic) in every_chain() {
        let first = mic.say(&sentence(OTHERS), 1)[0];
        assert!(first <= 6.0, "{name}: {first:.1} dB");
    }
}

#[test]
fn a_pause_lifts_the_people_around_you_only_so_far() {
    for (name, mut mic) in every_chain() {
        mic.say(&sentence(ORDINARY), 10);
        let gains = mic.say(&sentence(OTHERS), 20);
        eprintln!("{name}: others {:.1} dB louder after 18 s", gains[19]);
        assert!(gains.iter().all(|g| *g <= 12.5), "{name}: {gains:.1?}");
    }
}

#[test]
fn a_quiet_microphone_is_lifted() {
    for (name, mut mic) in every_chain() {
        let gains = mic.say(&sentence(QUIET), 10);
        assert!(gains[9] >= 9.0, "{name}: {gains:.1?}");
    }
}

/// "Test my mic", the meter and voice messages run at the microphone's own rate.
#[test]
fn a_quiet_microphone_is_lifted_at_its_own_rate() {
    let said = sentence(QUIET);
    for rate in [16_000, 44_100, 88_200, 96_000] {
        let frame = (rate / 100) as usize;
        let mut resampler = Resampler::new(48_000, rate).unwrap();
        let mut voice = vec![0.0; SAID / FRAME * frame];
        for (said, heard) in said.chunks(FRAME).zip(voice.chunks_mut(frame)) {
            resampler.process(said, heard);
        }
        let (mut processor, _control) =
            CaptureNoise::with_clock(Some(IN_A_CALL), TestClock::still());
        processor.initialize(rate as i32, 1);
        let mut out = voice.clone();
        for _ in 0..10 {
            out.copy_from_slice(&voice);
            out.chunks_mut(frame)
                .for_each(|f| processor.process_frame(f));
        }
        let lifted = loudness(&out) - loudness(&voice);
        eprintln!("{rate} Hz: {lifted:.1} dB");
        assert!(lifted >= 9.0, "{rate} Hz: {lifted:.1} dB");
    }
}

/// Nobody's levelling comes after a recording's.
#[test]
fn a_quiet_microphone_is_lifted_further_in_a_recording() {
    let voice = sentence(QUIET);
    let (mut processor, _control) = CaptureNoise::with_clock(Some(RECORDED), TestClock::still());
    let mut out = voice.clone();
    for _ in 0..15 {
        out.copy_from_slice(&voice);
        out.chunks_mut(FRAME)
            .for_each(|f| processor.process_frame(f));
    }
    let lifted = loudness(&out) - QUIET;
    assert!(lifted >= 14.0, "{lifted:.1} dB");
}

#[test]
fn changing_the_preset_doesnt_change_how_loud_you_are() {
    let voice = sentence(ORDINARY);
    let mut mic = Mic::new(Strong, true);
    let mut before = *mic.say(&voice, 12).last().unwrap();
    assert_eq!(mic.control.running(), Running::Dfn3);
    for preset in [Standard, Off, Strong, Off, Standard, Strong] {
        mic.choose(preset);
        // The first one holds the suppressor's own start.
        let after = mic.say(&voice, 2)[1];
        assert!(
            // A suppressor takes a little of a voice itself.
            (after - before).abs() <= 2.0,
            "to {preset:?}: {before:.1} dB, then {after:.1} dB"
        );
        before = after;
    }
}

#[test]
fn a_panic_in_the_suppressor_leaves_a_quiet_voice_lifted() {
    let (voice, times) = (sentence(QUIET), 10);
    let mut mic = Mic::new(Strong, false);
    let panics = PanicsAt(times * SAID / FRAME);
    mic.processor = mic.processor.with_light(Box::new(panics));
    let before = *mic.say(&voice, times).last().unwrap();
    assert_eq!(mic.control.running(), Running::Rnnoise);
    let after = mic.say(&voice, 2);
    assert_eq!(mic.control.running(), Running::GaveUp);
    assert!(
        after.iter().all(|a| (a - before).abs() <= 2.0),
        "{before:.1} dB, then {after:.1?}"
    );
}

#[test]
fn a_panic_in_the_volume_stops_only_the_volume() {
    let mut mic = Mic::new(Strong, false);
    let changes_nothing = Box::new(PanicsAt(usize::MAX));
    let processor = mic.processor.with_light(changes_nothing);
    mic.processor = processor.with_near(Near::that_panics());
    for (n, said) in sentence(ORDINARY).chunks(FRAME).take(10).enumerate() {
        let mut frame = said.to_vec();
        mic.processor.process_frame(&mut frame);
        assert_eq!(frame, said, "frame {n} passes as it was before the volume");
        assert_eq!(mic.control.running(), Running::Rnnoise, "frame {n}");
    }
}
