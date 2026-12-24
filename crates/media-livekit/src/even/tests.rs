//! What evening out must do, on recorded speech (the noise suppression tests' fixture)
//! and generated noise.

use super::leveller::Leveller;
use super::limiter::CEILING;
use super::*;
use crate::noise::tests::fixture;

const RATE: usize = 48_000;
const FRAME: usize = RATE / 100;

fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

fn rms(samples: &[i16]) -> f64 {
    let power: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
    (power / samples.len() as f64).sqrt() / 32_768.0
}

/// How loud the speech in `samples` is, in dBFS: over the frames within 20 dB of the
/// loudest, so pauses don't count.
fn loudness(samples: &[i16]) -> f64 {
    let frames: Vec<f64> = samples.chunks(FRAME).map(rms).collect();
    let loudest = frames.iter().copied().fold(0.0, f64::max);
    let spoken: Vec<f64> = frames.into_iter().filter(|r| *r > loudest / 10.0).collect();
    db((spoken.iter().map(|r| r * r).sum::<f64>() / spoken.len() as f64).sqrt())
}

/// Someone speaking for `seconds`, that loud. `pitch` over 1 is a higher, faster voice.
fn speech(seconds: usize, dbfs: f64, pitch: f64) -> Vec<i16> {
    // The recording's first second is silence.
    let said = fixture("keyboard-clean.wav").split_off(RATE);
    let said: Vec<i16> = (0..(said.len() as f64 / pitch) as usize)
        .map(|i| said[(i as f64 * pitch) as usize] as i16)
        .collect();
    let scale = 10f64.powf((dbfs - loudness(&said)) / 20.0);
    let scaled: Vec<i16> = said
        .iter()
        .map(|s| (f64::from(*s) * scale).clamp(-32_768.0, 32_767.0) as i16)
        .collect();
    scaled
        .iter()
        .copied()
        .cycle()
        .take(seconds * RATE)
        .collect()
}

/// White noise from a small generator (xorshift), that loud.
fn noise(seconds: usize, dbfs: f64) -> Vec<i16> {
    let mut state = 0x9E37_79B9_u32;
    // A uniform spread's RMS is its peak over √3.
    let peak = 10f64.powf(dbfs / 20.0) * 3f64.sqrt() * 32_768.0;
    (0..seconds * RATE)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            ((f64::from(state) / f64::from(u32::MAX) * 2.0 - 1.0) * peak) as i16
        })
        .collect()
}

/// A steady hum, that loud.
fn hum(seconds: usize, hz: f64, dbfs: f64) -> Vec<i16> {
    let peak = 10f64.powf(dbfs / 20.0) * 2f64.sqrt() * 32_768.0;
    (0..seconds * RATE)
        .map(|i| ((std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin() * peak) as i16)
        .collect()
}

/// Someone typing: the fixture's keyboard without the speech.
fn typing(seconds: usize) -> Vec<i16> {
    let (noisy, clean) = (fixture("keyboard-noisy.wav"), fixture("keyboard-clean.wav"));
    let typed: Vec<i16> = noisy
        .iter()
        .zip(&clean)
        .map(|(n, c)| (n - c) as i16)
        .collect();
    typed.iter().copied().cycle().take(seconds * RATE).collect()
}

fn play(leveller: &mut Leveller, on: bool, samples: &[i16]) -> Vec<i16> {
    let mut out = samples.to_vec();
    for frame in out.chunks_mut(FRAME) {
        leveller.process(on, RATE as u32, 1, frame);
    }
    out
}

/// A leveller that knows someone who speaks this loud.
fn knows(dbfs: f64) -> Leveller {
    let mut leveller = Leveller::default();
    play(&mut leveller, true, &speech(20, dbfs, 1.0));
    leveller
}

/// The gain at each sample loud enough to tell it from rounding, in dB, with its place.
fn gains(input: &[i16], output: &[i16]) -> Vec<(usize, f64)> {
    input
        .iter()
        .zip(output)
        .enumerate()
        .filter(|(_, (i, _))| i.unsigned_abs() > 1_500)
        .map(|(at, (i, o))| (at, db(f64::from(*o) / f64::from(*i))))
        .collect()
}

/// The largest change of the gain from one sample to the next, in dB.
fn largest_step(input: &[i16], output: &[i16]) -> f64 {
    gains(input, output)
        .windows(2)
        .filter(|w| w[1].0 == w[0].0 + 1)
        .map(|w| (w[1].1 - w[0].1).abs())
        .fold(0.0, f64::max)
}

#[test]
fn a_quiet_and_a_loud_speaker_end_within_2_db_of_each_other() {
    let (quiet, loud) = (speech(24, -34.0, 1.0), speech(24, -14.0, 1.3));
    assert!(loudness(&loud) - loudness(&quiet) > 17.0, "far apart");
    let mut levellers = [Leveller::default(), Leveller::default()];
    let quiet = play(&mut levellers[0], true, &quiet);
    let loud = play(&mut levellers[1], true, &loud);
    let last = |out: &[i16]| loudness(&out[out.len() - 6 * RATE..]);
    let apart = last(&loud) - last(&quiet);
    println!(
        "quiet {:.1} dBFS, loud {:.1} dBFS",
        last(&quiet),
        last(&loud)
    );
    assert!(apart.abs() < 2.0, "{apart:.1} dB apart");
}

#[test]
fn noise_alone_is_left_exactly_as_it_is() {
    for (what, heard) in [
        ("a fan", noise(10, -45.0)),
        ("a loud fan", noise(10, -25.0)),
        ("mains hum", hum(10, 100.0, -40.0)),
        ("typing", typing(10)),
    ] {
        let mut leveller = Leveller::default();
        let out = play(&mut leveller, true, &heard);
        assert!(out == heard, "{what}: {:.1} dB", leveller.gain_db());
    }
}

#[test]
fn noise_after_someone_spoke_isnt_turned_up_further() {
    let mut leveller = Leveller::default();
    // They are still being turned up when they stop.
    play(&mut leveller, true, &speech(12, -36.0, 1.0));
    let learned = leveller.gain_db();
    assert!((1.0..10.0).contains(&learned), "{learned:.1} dB");
    for (what, heard) in [
        ("silence", vec![0; 10 * RATE]),
        ("a fan", noise(10, -45.0)),
        ("typing", typing(10)),
    ] {
        play(&mut leveller, true, &heard);
        let moved = leveller.gain_db() - learned;
        assert!(moved.abs() < 0.5, "{what} moved it by {moved:.2} dB");
    }
}

/// Their own app turns the people around them down, but doesn't silence them.
#[test]
fn someone_further_off_in_the_pauses_isnt_turned_up() {
    let mut leveller = knows(-28.0);
    let theirs = leveller.gain_db();
    play(&mut leveller, true, &speech(15, -42.0, 1.2));
    assert!((leveller.gain_db() - theirs).abs() < 0.5);
    // Nobody louder for some minutes: they talk like that now.
    play(&mut leveller, true, &speech(600, -42.0, 1.0));
    assert!(leveller.gain_db() > 11.0, "{} dB", leveller.gain_db());
}

/// The people around someone were heard before they were.
#[test]
fn whoever_turns_out_much_too_loud_is_turned_down_within_two_seconds() {
    let mut leveller = knows(-40.0);
    assert!(leveller.gain_db() > 11.0);
    play(&mut leveller, true, &speech(4, -16.0, 1.0));
    assert!(leveller.gain_db() < 1.0, "{} dB", leveller.gain_db());
}

#[test]
fn a_very_quiet_speaker_is_still_turned_up_within_their_first_minute() {
    let mut leveller = Leveller::default();
    play(&mut leveller, true, &speech(60, -44.0, 1.0));
    assert!(leveller.gain_db() > 11.0, "{} dB", leveller.gain_db());
}

#[test]
fn a_shout_after_a_boost_doesnt_clip() {
    let mut leveller = knows(-40.0);
    assert!(leveller.gain_db() > 11.0, "turned up as far as it goes");
    let shout = speech(3, -14.0, 1.0);
    let peak = |s: &[i16]| f32::from(s.iter().map(|s| s.saturating_abs()).max().unwrap());
    assert!(peak(&shout) > 20_000.0, "loud enough to clip");
    let out = play(&mut leveller, true, &shout);
    let ceiling = CEILING.max(peak(&shout) / 32_768.0) * 32_768.0 + 1.0;
    assert!(peak(&out) <= ceiling, "{} over {ceiling}", peak(&out));
    // Held back smoothly, not cut flat at the ceiling.
    let flat = out
        .iter()
        .zip(&shout)
        .filter(|(o, i)| f32::from(o.saturating_abs()) >= CEILING * 32_767.0 && o != i)
        .count();
    let share = flat as f64 / out.len() as f64;
    println!("{:.4}% of samples at the ceiling", share * 100.0);
    assert!(share < 0.001, "{share}");
}

#[test]
fn the_volume_never_jumps() {
    // Learning, turned off, and on again, while they speak.
    let said = speech(4, -26.0, 1.0);
    let mut leveller = Leveller::default();
    let mut out = play(&mut leveller, true, &said);
    let input: Vec<i16> = said.iter().copied().cycle().take(3 * said.len()).collect();
    assert!(leveller.gain_db() > 1.0);
    out.extend(play(&mut leveller, false, &said));
    out.extend(play(&mut leveller, true, &said));
    let step = largest_step(&input, &out);
    println!("largest step {step:.3} dB a sample");
    assert!(step < 0.05, "{step:.3} dB from one sample to the next");
}

#[test]
fn off_leaves_every_sample_as_it_came() {
    let said = speech(6, -36.0, 1.0);
    let mut leveller = Leveller::default();
    assert!(play(&mut leveller, false, &said) == said);
    // Turned off while someone is turned up: as it comes again within 0.3 s.
    let mut leveller = knows(-40.0);
    let out = play(&mut leveller, false, &said);
    let settled = 3 * RATE / 10;
    assert!(out[..settled] != said[..settled], "eased back, not cut");
    assert!(out[settled..] == said[settled..]);
}

#[test]
fn both_channels_and_every_rate_get_the_same_volume() {
    let mut leveller = knows(-36.0);
    let learned = leveller.gain_db();
    for (rate, channels) in [(48_000, 2), (16_000, 1), (32_000, 2), (8_000, 1)] {
        let every = RATE / rate;
        let said = speech(1, -36.0, 1.0);
        let mut heard: Vec<i16> = said
            .iter()
            .step_by(every)
            .flat_map(|s| std::iter::repeat_n(*s, channels))
            .collect();
        let before = heard.clone();
        for frame in heard.chunks_mut(rate / 100 * channels) {
            leveller.process(true, rate as u32, channels, frame);
        }
        for pair in heard.chunks(channels) {
            assert!(pair.iter().all(|s| *s == pair[0]), "the channels agree");
        }
        let gain = loudness(&heard) - loudness(&before);
        assert!(
            (gain - f64::from(learned)).abs() < 1.0,
            "{gain} dB at {rate}"
        );
    }
}

#[test]
fn someone_who_mutes_or_connects_again_keeps_their_volume() {
    let voices = EvenVoices::default();
    voices.set_on(true);
    voices.enter("lounge");
    let hear = |identity: &str, said: &[i16]| {
        let mut heard = said.to_vec();
        // A new track each time, as after connecting again.
        let mut voice = voices.voice(identity, plays_at(100));
        for frame in heard.chunks_mut(FRAME) {
            voice.process(RATE as i32, 1, frame);
        }
        // Skips the easing in; the first words are what is asked about.
        loudness(&heard[..RATE]) - loudness(&said[..RATE])
    };
    let said = speech(20, -36.0, 1.0);
    assert!(hear("ann", &said) < 6.0, "not known yet");
    assert!(hear("ann", &said) > 10.0, "the same person, on a new track");
    voices.enter("lounge");
    assert!(hear("ann", &said) > 10.0, "you connected again");
    assert!(hear("bob", &said) < 6.0, "each person has their own");
    voices.enter("other room");
    assert!(hear("ann", &said) < 6.0, "another call starts afresh");
}

fn plays_at(percent: u8) -> Arc<AtomicU8> {
    Arc::new(AtomicU8::new(percent))
}

/// `samples` through `voice`, as the playout thread hands them over.
fn heard_through(voice: &mut Voice, samples: &[i16]) -> Vec<i16> {
    let mut out = samples.to_vec();
    for frame in out.chunks_mut(FRAME) {
        voice.process(RATE as i32, 1, frame);
    }
    out
}

/// A voice that isn't evened out, so only your own volume for it is heard.
fn as_it_comes(at: &Arc<AtomicU8>) -> Voice {
    EvenVoices::default().voice("ann", at.clone())
}

#[test]
fn your_own_volume_for_someone_turns_only_them_and_100_leaves_every_sample() {
    let said = speech(2, -26.0, 1.0);
    assert!(heard_through(&mut as_it_comes(&plays_at(100)), &said) == said);
    for (percent, by) in [(50, -6.0), (25, -12.0), (200, 6.0)] {
        let out = heard_through(&mut as_it_comes(&plays_at(percent)), &said);
        let turned = loudness(&out) - loudness(&said);
        assert!((turned - by).abs() < 0.3, "{turned:.2} dB at {percent} %");
    }
}

#[test]
fn someone_muted_for_you_is_silent_from_their_first_sample() {
    let said = speech(1, -20.0, 1.0);
    let out = heard_through(&mut as_it_comes(&plays_at(0)), &said);
    assert!(out.iter().all(|s| *s == 0));
}

/// Evened out first, and your own choice on top: or evening out would undo it.
#[test]
fn your_own_volume_stands_after_evening_out() {
    let voices = EvenVoices::default();
    voices.set_on(true);
    let said = speech(24, -34.0, 1.0);
    let last = |percent| {
        let out = heard_through(&mut voices.voice("ann", plays_at(percent)), &said);
        loudness(&out[out.len() - 6 * RATE..])
    };
    let (usual, half, twice) = (last(100), last(50), last(200));
    assert!((usual + 22.0).abs() < 2.0, "evened out: {usual:.1} dBFS");
    assert!((half - usual + 6.0).abs() < 0.5, "{half:.1} dBFS");
    assert!((twice - usual - 6.0).abs() < 0.7, "{twice:.1} dBFS");
}

#[test]
fn moving_the_volume_while_they_talk_doesnt_click() {
    // Steady, so every step from one sample to the next is the volume's.
    let said = vec![8_000; 4 * FRAME];
    let at = plays_at(200);
    let mut voice = as_it_comes(&at);
    let mut out = heard_through(&mut voice, &said);
    for percent in [0, 200, 100, 150] {
        at.store(percent, Ordering::Relaxed);
        out.extend(heard_through(&mut voice, &said));
        assert_eq!(*out.last().unwrap(), 80 * i16::from(percent));
    }
    let steps = out.windows(2).map(|w| w[0].abs_diff(w[1]));
    // All the way in one frame of 480 samples.
    assert!(steps.max() <= Some(34), "a jump");
}

#[test]
fn twice_as_loud_never_clips() {
    let shout = speech(3, -14.0, 1.0);
    let peak = |s: &[i16]| f32::from(s.iter().map(|s| s.saturating_abs()).max().unwrap());
    assert!(peak(&shout) > 20_000.0, "loud enough to clip");
    let out = heard_through(&mut as_it_comes(&plays_at(200)), &shout);
    let ceiling = CEILING.max(peak(&shout) / 32_768.0) * 32_768.0 + 1.0;
    assert!(peak(&out) <= ceiling, "{} over {ceiling}", peak(&out));
    let flat = out
        .iter()
        .zip(&shout)
        .filter(|(o, i)| f32::from(o.saturating_abs()) >= CEILING * 32_767.0 && o != i)
        .count();
    let share = flat as f64 / out.len() as f64;
    assert!(share < 0.001, "held back smoothly, not cut flat: {share}");
}

#[test]
fn only_voices_are_evened_out() {
    assert!(is_voice(TrackSource::Microphone));
    assert!(
        !is_voice(TrackSource::ScreenshareAudio),
        "a film keeps its quiet scenes"
    );
    assert!(!is_voice(TrackSource::Unknown));
}

/// What evening out ten people costs of the 10 ms there are to play a frame:
/// `cargo test --release -p yapp-media-livekit --lib even::tests::cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, for a release build; run by hand"]
fn cost_for_ten_people() {
    let voices: Vec<_> = (0..10)
        .map(|i| speech(10, -40.0 + 2.5 * f64::from(i), 1.0))
        .collect();
    let mut levellers: Vec<_> = (0..10).map(|_| Leveller::default()).collect();
    let mut times = Vec::new();
    for at in (0..10 * RATE).step_by(FRAME) {
        let mut frames: Vec<_> = voices.iter().map(|v| v[at..at + FRAME].to_vec()).collect();
        let started = std::time::Instant::now();
        for (leveller, frame) in levellers.iter_mut().zip(&mut frames) {
            leveller.process(true, RATE as u32, 1, frame);
        }
        times.push(started.elapsed());
        std::hint::black_box(&frames);
    }
    times.sort();
    println!(
        "ten people, one 10 ms frame each: median {:?}, 99th percentile {:?}, most {:?}",
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        times[times.len() - 1]
    );
}
