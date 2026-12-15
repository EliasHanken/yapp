//! Telling who is heard by their tone ([`yapp_media_livekit::Headless::tone`]). Its own
//! tests are in tests/tone.rs.

use yapp_media_livekit::SAMPLE_RATE;

/// 100 ms: each block is one frequency bin 10 Hz wide.
const BLOCK: usize = SAMPLE_RATE as usize / 10;

/// How much of what was heard is a tone at `hz`, from 0 (none of it) to 1 (nothing
/// else).
///
/// Measured in 100 ms blocks (the power in `hz`'s bin, by Goertzel's algorithm, against
/// all of the block's power), and the median block taken: so silence, dropouts and the
/// phase jumps a jitter buffer leaves don't count against it, and tones 50 Hz or more
/// apart don't count for each other. Silence is 0.
pub fn tone_share(samples: &[i16], hz: f64) -> f64 {
    let coefficient = 2.0 * (std::f64::consts::TAU * hz / f64::from(SAMPLE_RATE)).cos();
    let mut shares: Vec<f64> = samples
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .filter_map(|block| {
            let (mut s1, mut s2, mut power) = (0.0f64, 0.0f64, 0.0f64);
            for &sample in block {
                let x = f64::from(sample);
                let s0 = x + coefficient * s1 - s2;
                s2 = s1;
                s1 = s0;
                power += x * x;
            }
            // |X|², the bin's power; for a sine of amplitude A over N samples that is
            // (AN/2)², and all the block's power A²N/2.
            let bin = s1 * s1 + s2 * s2 - coefficient * s1 * s2;
            (power > 0.0).then(|| 2.0 * bin / (BLOCK as f64 * power))
        })
        .collect();
    if shares.is_empty() {
        return 0.0;
    }
    shares.sort_by(f64::total_cmp);
    shares[shares.len() / 2].min(1.0)
}
