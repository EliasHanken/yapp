#![allow(clippy::unwrap_used)]

use std::f32::consts::TAU;
use std::time::Duration;

use yapp_client_core::call::NoiseSuppression::Off;
use yapp_ogg_opus::{Recording, Writer};
use yapp_protocol::voice_messages::{LONGEST, MAX_BYTES, Waveform};

use super::recorder::waveform;
use super::{FRAME, Player, Recorded, Speakers, read, recorder};

/// A tone of `seconds` at `rate`, `peak` loud, in and out twice a second as speech is.
fn tone(seconds: f32, rate: u32, peak: f32) -> Vec<f32> {
    (0..(seconds * rate as f32) as usize)
        .map(|i| {
            let t = i as f32 / rate as f32;
            (TAU * 300.0 * t).sin() * (TAU * 2.0 * t).sin().abs() * peak
        })
        .collect()
}

/// `sound` recorded from a microphone at `rate` with `channels`, in blocks as a device
/// gives them.
fn record(sound: &[f32], rate: u32, channels: usize) -> Option<Recorded> {
    record_and_meter(sound, rate, channels).0
}

/// [`record`], and the loudest a call would have sent of it.
fn record_and_meter(sound: &[f32], rate: u32, channels: usize) -> (Option<Recorded>, f32) {
    let (mut recorder, mut feed) = recorder(Off, rate).unwrap();
    let mut loudest: f32 = 0.0;
    for block in sound.chunks(512) {
        let frames: Vec<f32> = (block.iter())
            .flat_map(|s| std::iter::repeat_n(*s, channels))
            .collect();
        loudest = loudest.max(feed.hear(&frames, channels));
        recorder.take().unwrap();
    }
    (recorder.finish().unwrap(), loudest)
}

/// All of `file` as speakers at `rate` play it.
fn play(file: &[u8], rate: u32) -> Vec<f32> {
    let (mut player, mut speakers) = Player::new(read(file).unwrap(), rate, 1.0).unwrap();
    rest_of(&mut player, &mut speakers, rate)
}

/// What still plays, on speakers at `rate`.
fn rest_of(player: &mut Player, speakers: &mut Speakers, rate: u32) -> Vec<f32> {
    let mut heard = Vec::new();
    while !player.is_finished() {
        player.decode_ahead();
        let mut out = [9.0; 1024];
        speakers.play(&mut out, 2);
        assert!(out.chunks(2).all(|frame| frame[0] == frame[1]), "both ears");
        heard.extend(out.iter().step_by(2));
        assert!(heard.len() < rate as usize * 400, "it never ends");
    }
    heard
}

fn peak(sound: &[f32]) -> f32 {
    sound.iter().fold(0.0, |most, s| most.max(s.abs()))
}

#[test]
fn what_was_said_is_what_plays() {
    // A desk microphone, a headset in call mode, and two channels.
    for (rate, channels) in [(48_000, 1), (16_000, 1), (44_100, 2)] {
        let (recorded, sent) = record_and_meter(&tone(1.5, rate, 0.3), rate, channels);
        let recorded = recorded.unwrap();
        let off = recorded.length.as_secs_f32() - 1.5;
        assert!(off.abs() < 0.03, "{rate} Hz: {:?}", recorded.length);
        let read = Recording::read(&recorded.file, LONGEST).unwrap();
        assert_eq!(read.length().as_millis(), recorded.length.as_millis());
        for speakers in [48_000, 44_100] {
            let heard = play(&recorded.file, speakers);
            let loudest = peak(&heard);
            assert!(
                (loudest - sent).abs() < 0.15,
                "{rate} Hz: {loudest}, not {sent}"
            );
            let seconds = heard.len() as f32 / speakers as f32;
            assert!(
                (seconds - 1.5).abs() < 0.06,
                "on {speakers} Hz: {seconds} s"
            );
        }
    }
}

#[test]
fn the_end_is_there_to_the_last_sample() {
    // Not a whole number of frames, with a click near the end.
    let mut sound = vec![0.0; 48_000 + 480];
    sound[48_000 + 300..][..60].fill(0.6);
    let recorded = record(&sound, 48_000, 1).unwrap();
    assert_eq!(recorded.length, Duration::from_millis(1_010));
    assert!(peak(&play(&recorded.file, 48_000)[48_000..]) > 0.1);
}

#[test]
fn a_recording_ends_by_itself_after_five_minutes_and_fits() {
    assert_eq!(LONGEST, Duration::from_secs(300));
    let (mut recorder, mut feed) = recorder(Off, 48_000).unwrap();
    let second = tone(1.0, 48_000, 0.5);
    for _ in 0..302 {
        for block in second.chunks(4_800) {
            feed.hear(block, 1);
            recorder.take().unwrap();
        }
    }
    assert!(recorder.is_full());
    assert_eq!(recorder.length(), LONGEST);
    let recorded = recorder.finish().unwrap().unwrap();
    assert_eq!(recorded.length, LONGEST);
    assert_eq!(yapp_ogg_opus::check(&recorded.file, LONGEST), Ok(LONGEST));
    assert!((recorded.file.len() as u64) < MAX_BYTES);
}

/// What the app's tests begin with is a recording as any other.
#[test]
fn a_pretended_beginning_counts_and_plays() {
    let (mut recorder, mut feed) = recorder(Off, 48_000).unwrap();
    let before = LONGEST - Duration::from_secs(1);
    recorder.pretend_recorded(before).unwrap();
    assert_eq!(recorder.length(), before);
    for block in tone(1.2, 48_000, 0.5).chunks(4_800) {
        assert!(!recorder.is_full() || recorder.length() == LONGEST);
        feed.hear(block, 1);
        recorder.take().unwrap();
    }
    assert!(recorder.is_full());
    let recorded = recorder.finish().unwrap().unwrap();
    assert_eq!(yapp_ogg_opus::check(&recorded.file, LONGEST), Ok(LONGEST));
}

#[test]
fn nothing_heard_is_no_recording() {
    assert!(record(&[], 48_000, 1).is_none());
}

#[test]
fn the_drawing_follows_the_sound() {
    // Loud for the first half, then nothing.
    let drawn = waveform(&[&[0.4; 100][..], &[0.0; 100]].concat());
    assert_eq!(drawn.levels()[..32], [Waveform::LOUDEST; 32]);
    assert_eq!(drawn.levels()[32..], [0; 32]);
    // Quieter speech next to louder is still seen, and one packet fills every part.
    let quiet = waveform(&[0.4, 0.04]);
    assert!((3..8).contains(&quiet.levels()[63]), "{quiet:?}");
    assert_eq!(waveform(&[0.4]).levels(), &[Waveform::LOUDEST; 64]);
    // A silent room isn't drawn as speech.
    assert!(waveform(&[0.0005; 200]).levels().iter().all(|l| *l <= 3));
    assert_eq!(waveform(&[]), Waveform::FLAT);
}

/// A stranger's file, right in form, with a packet the decoder refuses or that isn't what
/// it was: the rest plays, and nothing moves.
#[test]
fn a_packet_that_cannot_be_decoded_is_silence_of_its_length() {
    let mut file = Writer::new(0);
    // Two of 60 ms and nothing in them, as silence is sent.
    for _ in 0..10 {
        file.push(&[3 << 3 | 1]).unwrap();
    }
    let file = file.finish(10 * 5_760).unwrap();
    let heard = play(&file, 48_000);
    assert!(heard.len() >= 57_600, "{}", heard.len());
    assert!(peak(&heard) < 0.01);
}

#[test]
fn speakers_play_silence_until_there_is_sound_and_say_how_far_they_are() {
    let recorded = record(&tone(1.0, 48_000, 0.3), 48_000, 1).unwrap();
    let (mut player, mut speakers) =
        Player::new(read(&recorded.file).unwrap(), 48_000, 1.0).unwrap();
    let mut out = [1.0; FRAME];
    speakers.play(&mut out, 1);
    assert_eq!(out, [0.0; FRAME], "nothing decoded yet");
    assert_eq!(player.position(), Duration::ZERO, "and that isn't progress");
    player.decode_ahead();
    for _ in 0..5 {
        speakers.play(&mut out, 1);
    }
    assert_eq!(player.position(), Duration::from_millis(100));
    assert!(!player.is_finished());
}

#[test]
fn what_is_no_recording_is_not_played() {
    assert!(read(b"not a file").is_err());
    let recorded = record(&tone(0.5, 48_000, 0.3), 48_000, 1).unwrap();
    let cut_short = &recorded.file[..recorded.file.len() / 2];
    assert!(read(cut_short).is_err());
    let recording = read(&recorded.file).unwrap();
    let speakers = Player::new(recording, 47_900, 1.0);
    assert!(speakers.is_err(), "no such speakers");
}

/// A second of nothing, a second of a tone, and another of nothing.
fn tone_in_the_middle() -> Vec<u8> {
    let quiet = vec![0.0; 48_000];
    let sound = [&quiet[..], &tone(1.0, 48_000, 0.5), &quiet].concat();
    record(&sound, 48_000, 1).unwrap().file
}

#[test]
fn it_plays_from_where_you_say() {
    let file = tone_in_the_middle();
    for rate in [48_000, 44_100] {
        let (mut player, mut speakers) = Player::new(read(&file).unwrap(), rate, 1.0).unwrap();
        // Before anything played, forward, back, and past the end.
        for (to, seconds, loud_from) in [
            (2_100, 0.9, None),
            (1_250, 1.75, Some(0.0)),
            (500, 2.5, Some(0.5)),
        ] {
            player.decode_ahead();
            player.seek(Duration::from_millis(to)).unwrap();
            assert_eq!(player.position(), Duration::from_millis(to));
            let heard = rest_of(&mut player, &mut speakers, rate);
            assert!(player.position() > Duration::from_millis(2_980));
            // What fills the block while the old sound is let go of is silence.
            let length = heard.len() as f32 / rate as f32;
            assert!((length - seconds).abs() < 0.05, "from {to}: {length} s");
            let from = heard.iter().position(|s| s.abs() > 0.1);
            let from = from.map(|at| at as f32 / rate as f32);
            match (from, loud_from) {
                (None, None) => {}
                (Some(is), Some(should)) => assert!((is - should).abs() < 0.06, "{to}: {is}"),
                other => panic!("from {to}: {other:?}"),
            }
        }
        player.seek(Duration::from_secs(60)).unwrap();
        assert!(peak(&rest_of(&mut player, &mut speakers, rate)) < 0.01);
        assert_eq!(player.position(), Duration::from_secs(3));
    }
}

/// From the middle of the tone to the silence after it: none of what was ready is heard.
#[test]
fn what_was_decoded_ahead_is_not_heard_after_a_jump() {
    let recording = read(&tone_in_the_middle()).unwrap();
    let (mut player, mut speakers) = Player::new(recording, 48_000, 1.0).unwrap();
    player.seek(Duration::from_millis(1_200)).unwrap();
    player.decode_ahead();
    let mut out = [0.0; 480];
    speakers.play(&mut out, 1);
    assert!(peak(&out) > 0.01);
    player.seek(Duration::from_millis(2_200)).unwrap();
    // It fades out.
    speakers.play(&mut out[..240], 1);
    for _ in 0..20 {
        speakers.play(&mut out, 1);
        assert!(peak(&out) < 0.01);
        player.decode_ahead();
    }
}

/// The most the sound moves from one sample to the next, `last` having come before it.
fn steepest(last: f32, sound: &[f32]) -> f32 {
    let before = std::iter::once(&last).chain(sound);
    let steps = before.zip(sound).map(|(a, b)| (b - a).abs());
    steps.fold(0.0, f32::max)
}

/// Cut off where the sound is loud, it would click: also where it begins in the middle.
#[test]
fn a_jump_and_a_stop_do_not_click() {
    let recording = read(&tone_in_the_middle()).unwrap();
    let (mut player, mut speakers) = Player::new(recording, 48_000, 1.0).unwrap();
    let until_loud = |player: &mut Player, speakers: &mut Speakers| {
        let mut last = [0.0];
        for _ in 0..48_000 {
            player.decode_ahead();
            speakers.play(&mut last, 1);
            if last[0].abs() > 0.2 {
                return last[0];
            }
        }
        panic!("it never gets loud");
    };
    // A tone of 300 Hz this loud moves by 0.02.
    let smooth = 0.05;
    let mut out = [0.0; 480];
    player.seek(Duration::from_millis(1_200)).unwrap();
    let last = until_loud(&mut player, &mut speakers);
    // To silence, and to somewhere as loud.
    player.seek(Duration::from_millis(2_200)).unwrap();
    player.decode_ahead();
    speakers.play(&mut out, 1);
    assert!(steepest(last, &out) < smooth, "{}", steepest(last, &out));
    player.seek(Duration::from_millis(1_376)).unwrap();
    player.decode_ahead();
    speakers.play(&mut out, 1);
    assert!(steepest(0.0, &out) < smooth, "{}", steepest(0.0, &out));

    let last = until_loud(&mut player, &mut speakers);
    speakers.stop();
    speakers.play(&mut out, 1);
    assert!(steepest(last, &out) < smooth, "{}", steepest(last, &out));
    assert!(peak(&out[240..]) < 1e-4, "and then nothing");
    speakers.play(&mut out, 1);
    assert_eq!(peak(&out), 0.0);
}

/// Stopped before the speakers were open: not a sound.
#[test]
fn stopped_before_it_began_it_is_silent() {
    let recording = read(&tone_in_the_middle()).unwrap();
    let (mut player, mut speakers) = Player::new(recording, 48_000, 1.0).unwrap();
    player.seek(Duration::from_millis(1_376)).unwrap();
    player.decode_ahead();
    speakers.stop();
    let mut out = [1.0; 480];
    speakers.play(&mut out, 1);
    assert_eq!(peak(&out), 0.0);
}

#[test]
fn faster_takes_less_time_and_says_where_it_is_in_the_recording() {
    let recording = read(&tone_in_the_middle()).unwrap();
    let (mut player, mut speakers) = Player::new(recording, 48_000, 2.0).unwrap();
    player.decode_ahead();
    speakers.play(&mut [0.0; 4_800], 1);
    assert_eq!(player.position(), Duration::from_millis(200));
    player.set_speed(1.0);
    player.seek(Duration::from_secs(1)).unwrap();
    player.set_speed(1.5);
    let heard = rest_of(&mut player, &mut speakers, 48_000);
    let seconds = heard.len() as f32 / 48_000.0;
    assert!((seconds - 2.0 / 1.5).abs() < 0.05, "{seconds}");
    assert_eq!(player.position(), Duration::from_secs(3));
}
