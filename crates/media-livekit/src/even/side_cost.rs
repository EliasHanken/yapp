//! What places cost, and what echo cancelling makes of them: measurements, run by hand in a
//! release build. Nothing is played or recorded.
//! `cargo test --release -p yapp-media-livekit --lib even::side_cost -- --ignored --nocapture --test-threads 1`

use std::time::{Duration, Instant};

use livekit::webrtc::native::apm::AudioProcessingModule;
use livekit::webrtc::native::playout_source::PlayoutMix;

use super::side::WIDEST;
use super::side_tests::{Before, says};
use super::tests::{FRAME, RATE, db, plays_at, rms, speech};
use super::*;

const MINUTE: usize = 60 * 100;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ways {
    /// As before there were places.
    Before,
    Off,
    /// Everyone at a place of their own.
    On,
    /// And each on the way to another all the time.
    Moving,
}

/// Ten people who all talk at once, for a minute, a frame each 10 ms as a sound card asks for
/// them. The mix is one part, and echo cancelling (and the rest of the microphone's side,
/// without noise suppression) the other.
#[test]
#[ignore = "a measurement, for a release build; run by hand"]
fn cost_for_ten_people() {
    let said: Vec<_> = (0..10)
        .map(|i| speech(61, -30.0 + f64::from(i), 1.0 + f64::from(i) / 30.0))
        .collect();
    for ways in [
        Ways::Before,
        Ways::Off,
        Ways::On,
        Ways::Moving,
        Ways::Off,
        Ways::On,
    ] {
        let voices = EvenVoices::default();
        voices.set_on(true);
        voices
            .places
            .set_on(ways == Ways::On || ways == Ways::Moving);
        let at = |i: usize| (i as f32 / 4.5 - 1.0) * WIDEST;
        let mix = PlayoutMix::default();
        for (i, said) in said.iter().enumerate() {
            let who = i.to_string();
            voices.places.put(&who, at(i));
            let voice = voices.voice(&who, plays_at(100));
            let voice: Box<dyn PlayoutProcessor> = match ways {
                Ways::Before => Box::new(Before(voice)),
                _ => Box::new(voice),
            };
            mix.add_voice(says(said), voice);
        }
        let mut apm = AudioProcessingModule::new(true, true, true, false);
        let (mut mixing, mut cancelling) = (Vec::new(), Vec::new());
        let began = Instant::now();
        for n in 0..MINUTE {
            if ways == Ways::Moving && n % 20 == 0 {
                for i in 0..10 {
                    voices.places.put(&i.to_string(), at((i + n / 20 * 5) % 10));
                }
            }
            let due = began + Duration::from_millis(10) * n as u32;
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let started = Instant::now();
            let mut played = mix.mix(2);
            mixing.push(started.elapsed());

            let mut mic: Vec<i16> = played.iter().step_by(2).map(|s| s / 8).collect();
            let started = Instant::now();
            apm.process_reverse_stream(&mut played, RATE as i32, 2)
                .unwrap();
            apm.set_stream_delay_ms(0).unwrap();
            apm.process_stream(&mut mic, RATE as i32, 1).unwrap();
            cancelling.push(started.elapsed());
        }
        let wall = began.elapsed();
        let say = |mut times: Vec<Duration>| {
            let share = times.iter().sum::<Duration>().as_secs_f64() / wall.as_secs_f64();
            times.sort();
            format!(
                "{:.3} % of a core (median {:?}, 99th percentile {:?})",
                100.0 * share,
                times[times.len() / 2],
                times[times.len() * 99 / 100]
            )
        };
        println!("{ways:?}, {:.1} s", wall.as_secs_f64());
        println!("  mixing: {}", say(mixing));
        println!("  echo cancelling: {}", say(cancelling));
    }
}

/// A made-up room: how the left and the right speaker reach the microphone.
fn room(seed: u64) -> Vec<f32> {
    let mut random = fastrand::Rng::with_seed(seed);
    let first = 240 + random.usize(0..48);
    let mut way = vec![0.0; 2_880];
    way[first] = 0.25;
    for (i, step) in way.iter_mut().enumerate().skip(first + 40) {
        // 60 dB down after a fifth of a second.
        let fades = 10f32.powf(-3.0 * (i - first) as f32 / 9_600.0);
        *step = (random.f32() - 0.5) * 0.04 * fades;
    }
    way
}

fn through(way: &[f32], played: &[i16]) -> Vec<f32> {
    let mut heard = vec![0.0; played.len()];
    let steps: Vec<_> = way.iter().enumerate().filter(|(_, w)| **w != 0.0).collect();
    for (i, heard) in heard.iter_mut().enumerate() {
        *heard = (steps.iter())
            .filter(|(late, _)| *late <= i)
            .map(|(late, by)| **by * f32::from(played[i - late]))
            .sum();
    }
    heard
}

/// How much quieter the echo of what's played comes back out, in five made-up rooms, with
/// nobody talking on this side. Through speakers, which places aren't for: headphones let
/// next to no echo out.
#[test]
#[ignore = "a measurement, for a release build; run by hand"]
fn what_echo_cancelling_makes_of_it() {
    const SECONDS: usize = 60;
    let (ann, bo) = (speech(SECONDS, -22.0, 1.0), speech(SECONDS, -22.0, 1.3));
    // They take turns of four seconds.
    let turns = |said: &[i16], mine: usize| -> Vec<i16> {
        let in_turn = |at: usize| at / (4 * RATE) % 2 == mine;
        (said.iter().enumerate())
            .map(|(at, s)| if in_turn(at) { *s } else { 0 })
            .collect()
    };
    let (ann, bo) = (turns(&ann, 0), turns(&bo, 1));
    for (what, places) in [
        ("as today", None),
        ("both 30° to the left", Some((-30.0, -30.0))),
        ("one 30° to each side", Some((-30.0, 30.0))),
        ("one 10° to each side", Some((-10.0, 10.0))),
    ] {
        let voices = EvenVoices::default();
        voices.places.set_on(places.is_some());
        let (left, right) = places.unwrap_or_default();
        voices.places.put("ann", left);
        voices.places.put("bo", right);
        let mix = PlayoutMix::default();
        for (who, said) in [("ann", &ann), ("bo", &bo)] {
            mix.add_voice(says(said), Box::new(voices.voice(who, plays_at(100))));
        }
        let played: Vec<i16> = (0..SECONDS * 100).flat_map(|_| mix.mix(2)).collect();
        println!("{what}");
        for seed in 0..5 {
            let (echo, rest) = cancelled(&played, seed);
            let of = |from: usize, to: usize| {
                let seconds = from * RATE..to * RATE;
                let (echo, rest) = (&echo[seconds.clone()], &rest[seconds]);
                let level = |s: &[i16]| db(rms(s) + 1e-6);
                let mut less: Vec<f64> = (echo.chunks(RATE).zip(rest.chunks(RATE)))
                    .map(|(echo, rest)| level(echo) - level(rest))
                    .collect();
                less.sort_by(f64::total_cmp);
                let loudest = rest.chunks(RATE).map(level).fold(-120.0, f64::max);
                format!(
                    "echo {:.0} dBFS, a median of {:.0} dB less, and what's left is at most {loudest:.0} dBFS",
                    level(echo),
                    less[less.len() / 2],
                )
            };
            println!("  room {seed}, seconds 1 to 20: {}", of(0, 20));
            println!("          seconds 21 to 60: {}", of(20, SECONDS));
        }
    }
}

/// The echo of `played` in a microphone, and what echo cancelling leaves of it.
fn cancelled(played: &[i16], seed: u64) -> (Vec<i16>, Vec<i16>) {
    let side = |ear: usize| -> Vec<i16> { played[ear..].iter().step_by(2).copied().collect() };
    let left = through(&room(2 * seed), &side(0));
    let right = through(&room(2 * seed + 1), &side(1));
    let mut random = fastrand::Rng::with_seed(seed);
    let echo: Vec<i16> = (left.iter().zip(&right))
        // A little of the room's own noise.
        .map(|(l, r)| (l + r + random.f32() * 8.0 - 4.0).round() as i16)
        .collect();
    let mut apm = AudioProcessingModule::new(true, false, true, false);
    let mut rest = echo.clone();
    for (played, mic) in (played.chunks(2 * FRAME)).zip(rest.chunks_mut(FRAME)) {
        apm.process_reverse_stream(&mut played.to_vec(), RATE as i32, 2)
            .unwrap();
        apm.set_stream_delay_ms(0).unwrap();
        apm.process_stream(mic, RATE as i32, 1).unwrap();
    }
    (echo, rest)
}
