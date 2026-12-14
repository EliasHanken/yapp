//! The tests' tone detector (tests/support/tone.rs) tells tones apart, also when a
//! jitter buffer and loss concealment have been at them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/tone.rs"]
mod tone;

use tone::tone_share;
use yapp_media_livekit::{Headless, SAMPLES_PER_FRAME, Say};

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
