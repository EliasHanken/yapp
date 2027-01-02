//! Echo cancelling while the left and the right side play something different (#1320).

use livekit::webrtc::native::apm::AudioProcessingModule;

const RATE: usize = 48_000;
/// 10 ms.
const FRAME: usize = RATE / 100;

fn hiss(seconds: usize, seed: u64) -> Vec<f32> {
    let mut random = fastrand::Rng::with_seed(seed);
    (0..seconds * RATE)
        .map(|_| (random.f32() - 0.5) * 8_000.0)
        .collect()
}

fn dbfs(samples: &[i16]) -> f64 {
    let power: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
    10.0 * (power / samples.len() as f64 / 32_768f64.powi(2) + 1e-12).log10()
}

/// The canceller looks by itself whether the sides differ. Once they did for two seconds, it began
/// anew, and until it had learned the room again all of the echo came through.
#[test]
fn no_echo_comes_through_once_the_sides_differ() {
    const SAME: usize = 4;
    const ALL: usize = 12;
    let (both, left, right) = (hiss(SAME, 1), hiss(ALL - SAME, 2), hiss(ALL - SAME, 3));
    let side = |own: &[f32]| -> Vec<i16> { both.iter().chain(own).map(|s| *s as i16).collect() };
    let (left, right) = (side(&left), side(&right));
    // Each speaker by its own way, a few milliseconds long.
    let late = |played: &[i16], at: usize, by: usize| {
        at.checked_sub(by).map_or(0.0, |at| f32::from(played[at]))
    };
    let mut mic: Vec<i16> = (0..left.len())
        .map(|at| (0.25 * late(&left, at, 300) + 0.2 * late(&right, at, 340)) as i16)
        .collect();
    let echo = dbfs(&mic);

    let mut apm = AudioProcessingModule::new(true, false, true, false);
    for (n, mic) in mic.chunks_mut(FRAME).enumerate() {
        let at = n * FRAME..(n + 1) * FRAME;
        let sides = left[at.clone()].iter().zip(&right[at]);
        let mut played: Vec<i16> = sides.flat_map(|(l, r)| [*l, *r]).collect();
        apm.process_reverse_stream(&mut played, RATE as i32, 2)
            .unwrap();
        apm.set_stream_delay_ms(0).unwrap();
        apm.process_stream(mic, RATE as i32, 1).unwrap();
    }

    // A second to learn that they differ. What stays then is 37 dB below the echo (it was 13).
    let after = &mic[(SAME + 1) * RATE..];
    let left_of_it: Vec<f64> = after.chunks(RATE / 10).map(dbfs).collect();
    let loudest = left_of_it.iter().copied().fold(-120.0, f64::max);
    assert!(
        loudest < echo - 30.0,
        "an echo of {echo:.0} dBFS, and in tenths of a second it left {left_of_it:.0?}"
    );
}
