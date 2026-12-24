#![allow(clippy::unwrap_used)]

use std::f32::consts::TAU;
use std::time::Duration;

use livekit::webrtc::native::opus::OpusEncoder;
use livekit::webrtc::native::playout_source::PlayoutMix;
use yapp_ogg_opus::Writer;

use super::even::Loudness;
use super::*;

const RATE: usize = 48_000;
const FRAME: usize = RATE / 50;

/// `sound` as a file in the soundboard.
fn file(sound: &[f32]) -> Vec<u8> {
    let mut encoder = OpusEncoder::new(64_000).unwrap();
    let delay = encoder.lookahead().unwrap();
    let mut pcm: Vec<i16> = sound.iter().map(|s| (s * 32_767.0) as i16).collect();
    pcm.resize(
        (sound.len() + usize::from(delay)).next_multiple_of(FRAME),
        0,
    );
    let mut file = Writer::new(delay);
    let mut packet = [0; 1_500];
    for frame in pcm.as_chunks::<FRAME>().0 {
        let size = encoder.encode(frame, &mut packet).unwrap();
        file.push(&packet[..size]).unwrap();
    }
    file.finish(sound.len() as u64).unwrap()
}

fn tone(seconds: f32, peak: f32) -> Vec<f32> {
    (0..(seconds * RATE as f32) as usize)
        .map(|i| (TAU * 440.0 * i as f32 / RATE as f32).sin() * peak)
        .collect()
}

fn square(seconds: f32) -> Vec<f32> {
    tone(seconds, 1.0).iter().map(|s| s.signum()).collect()
}

fn even(sound: &[f32]) -> EvenSound {
    EvenSound::read(&file(sound)).unwrap()
}

fn db(power: f32) -> f32 {
    10.0 * power.log10()
}

fn loud(sound: &EvenSound) -> f32 {
    db(Loudness::of(sound.samples()).usual)
}

fn peak(sound: &EvenSound) -> f32 {
    db((sound.samples().iter()).fold(0.0f32, |peak, s| peak.max(s * s)))
}

#[test]
fn a_file_made_as_loud_as_can_be_plays_no_louder_than_a_whisper() {
    let blast = even(&square(1.0));
    let whisper = even(&tone(1.0, 0.003));
    // A second of sound in two of silence is heard by the second.
    let mut alone = vec![0.0; RATE];
    alone.extend(tone(1.0, 0.3));
    alone.extend(vec![0.0; RATE]);
    for (what, sound) in [
        ("a blast", &blast),
        ("a whisper", &whisper),
        ("one with pauses", &even(&alone)),
    ] {
        let loud = loud(sound);
        assert!((loud - -28.0).abs() < 1.0, "{what}: {loud} dBFS");
        assert!(peak(sound) < -9.9, "{what}");
    }
}

#[test]
fn a_burst_in_a_quieter_sound_stays_under_the_voices_too() {
    for burst in [0.05, 0.1] {
        let mut sound = tone(burst, 0.5);
        // 9 dB less: just loud enough to count, so nearly all of what is measured.
        sound.extend(tone(4.0, 0.5 * 10.0f32.powf(-9.0 / 20.0)));
        let loudest = db(Loudness::of(even(&sound).samples()).loudest);
        assert!((loudest - -25.0).abs() < 0.5, "{burst} s: {loudest} dBFS");
    }
}

#[test]
fn one_that_is_mostly_peak_is_held_down_by_it() {
    // Three samples of full scale in a row, each fifth of a second.
    let claps: Vec<f32> = (0..RATE)
        .map(|i| if i % (RATE / 5) < 3 { 1.0 } else { 0.0 })
        .collect();
    let claps = even(&claps);
    assert!((peak(&claps) - -10.0).abs() < 0.1);
    assert!(loud(&claps) < -28.0);
}

#[test]
fn silence_stays_silent_and_its_noise_stays_faint() {
    assert!(even(&vec![0.0; RATE]).samples().iter().all(|s| *s == 0.0));
    let hiss = even(&tone(1.0, 0.000_1));
    assert!(loud(&hiss) < -40.0, "{}", loud(&hiss));
}

#[test]
fn what_is_too_long_or_no_sound_is_refused() {
    let whole = even(&tone(5.0, 0.3));
    let length = whole.length();
    assert!(length <= Duration::from_secs(5) && length > Duration::from_millis(4_980));
    assert!(EvenSound::read(&file(&tone(5.1, 0.3))).is_err());
    assert!(EvenSound::read(b"OggS, or so it says").is_err());
    let mut cut = file(&tone(1.0, 0.3));
    cut.truncate(cut.len() / 2);
    assert!(EvenSound::read(&cut).is_err());
}

#[test]
fn it_plays_at_its_volume_until_its_end_or_is_stopped_without_a_click() {
    let sound = even(&tone(1.0, 0.3));
    let play = |volume, stop: &StopSound, blocks: usize| {
        let mut sounding = Sounding::new(sound.clone(), volume, stop.clone());
        let mut out = vec![0.0; 2 * 480 * blocks];
        out.chunks_mut(2 * 480)
            .for_each(|block| sounding.play(block, 2));
        let left: Vec<f32> = out.chunks(2).map(|frame| frame[0]).collect();
        assert!(out.chunks(2).all(|frame| frame[0] == frame[1]));
        (left, sounding)
    };
    let never = StopSound::default();
    let (full, whole) = play(1.0, &never, 110);
    assert!(whole.is_over());
    let (half, _) = play(0.5, &never, 110);
    assert!(
        full.iter()
            .zip(&half)
            .all(|(f, h)| (f * 0.5 - h).abs() < 1e-6)
    );

    let stop = StopSound::default();
    let (_, mut sounding) = play(1.0, &stop, 50);
    stop.stop();
    let mut after = vec![0.0; 480];
    sounding.play(&mut after, 1);
    assert!(after[..100].iter().any(|s| s.abs() > 0.01), "fades");
    let biggest_step = after.windows(2).map(|w| (w[1] - w[0]).abs());
    assert!(biggest_step.fold(0.0, f32::max) < 0.01, "no click");
    assert!(after[240..].iter().all(|s| *s == 0.0), "within 5 ms");
    assert!(sounding.is_over());

    let (nothing, _) = play(1.0, &stop, 5);
    assert!(nothing.iter().all(|s| *s == 0.0), "stopped before it began");
}

#[test]
fn speakers_at_another_rate_play_the_same() {
    let sound = even(&tone(1.0, 0.3));
    for rate in [44_100, 16_000] {
        let there = sound.at_rate(rate).unwrap();
        assert_eq!(there.rate(), rate);
        assert!(there.length().abs_diff(sound.length()) < Duration::from_millis(1));
        assert!((loud(&there) - loud(&sound)).abs() < 1.0);
    }
    assert!(sound.at_rate(12_345).is_err());
}

fn to_play(volume: f32) -> SoundToPlay {
    SoundToPlay {
        file: file(&tone(1.0, 0.3)).into(),
        volume,
        stop: StopSound::default(),
    }
}

/// Says, as it's taken out, whether the count of what was played was held meanwhile.
struct TakenOut(Arc<Mutex<Option<bool>>>);

impl PlayoutSource for TakenOut {
    fn fill(&mut self, _: &mut [i16]) -> bool {
        true
    }
}

impl Drop for TakenOut {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = Some(PLAYED.try_lock().is_err());
    }
}

fn sounds(mix: &PlayoutMix) -> bool {
    (0..5).any(|_| mix.mix(1).iter().any(|s| *s != 0))
}

/// One test for all of it: calls share the count of what was played.
#[tokio::test(start_paused = true)]
async fn a_calls_sound_is_in_its_mix_until_it_ends_is_stopped_or_the_call_is_over() {
    let mix = PlayoutMix::default();
    let slot = mix.playout_source();
    let call = CallSounds::with(slot.clone(), || true);
    let play = async |call: &CallSounds, sound: &SoundToPlay| {
        call.clone().play(sound.clone()).await.unwrap()
    };
    let sound = to_play(1.0);
    assert_eq!(play(&call, &sound).await, SoundRoute::Speakers);
    assert!(!sounds(&mix), "nobody is heard: not here");

    mix.set_received(true);
    assert_eq!(play(&call, &sound).await, SoundRoute::Call);
    assert!(sounds(&mix));
    sound.stop.stop();
    sounds(&mix);
    assert!(!sounds(&mix), "stopped");

    // One stopped before it was read leaves the next one playing.
    play(&call, &to_play(1.0)).await;
    play(&call, &sound).await;
    assert!(sounds(&mix));

    // By the clock too, should nobody ask for the rest of it.
    assert_eq!(play(&call, &to_play(1.0)).await, SoundRoute::Call);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!sounds(&mix), "over");

    // The rest of one isn't kept for whoever comes next.
    assert_eq!(play(&call, &to_play(1.0)).await, SoundRoute::Call);
    assert!(sounds(&mix));
    mix.set_received(false);
    mix.set_received(true);
    assert!(!sounds(&mix), "the last one left meanwhile");

    let bad = SoundToPlay {
        file: Arc::from(*b"no sound"),
        ..to_play(1.0)
    };
    assert!(call.clone().play(bad).await.is_err());

    // Nobody's next sound can come between looking whose is in the slot and clearing it.
    let held = Arc::new(Mutex::new(None));
    assert!(slot.set(Box::new(TakenOut(held.clone()))));
    let last = *played();
    call.take_out(last);
    assert_eq!(*held.lock().unwrap(), Some(true));

    // The next call's sound isn't the last one's to end.
    let next = CallSounds::with(slot.clone(), || true);
    play(&call, &to_play(1.0)).await;
    play(&next, &to_play(1.0)).await;
    call.end();
    assert!(sounds(&mix));
    next.end();
    assert!(!sounds(&mix), "its own is");
    assert_eq!(play(&next, &to_play(1.0)).await, SoundRoute::Speakers);
    assert!(!sounds(&mix), "none starts in a call that's over");

    // Alone in one, while the last one's voices are still in the mix.
    let alone = CallSounds::with(slot, || false);
    assert_eq!(play(&alone, &to_play(1.0)).await, SoundRoute::Speakers);
    assert!(!sounds(&mix), "not among them");
}
