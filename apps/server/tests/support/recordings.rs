//! Recordings as an app would upload them, for tests of what the server makes of them.
//! Their packets only look like Opus's: the server has no codec. Included with `#[path]`.
#![allow(dead_code, clippy::unwrap_used)]

use yapp_ogg_opus::Writer;

pub const RATE: u64 = 48_000;
/// The encoder's delay, as libopus has it.
pub const DELAY: u16 = 312;

/// A recording of `samples`, in packets of 20 ms and `size` bytes.
pub fn recording_of(samples: u64, size: usize) -> Vec<u8> {
    let mut packet = vec![0; size];
    packet[0] = 31 << 3;
    let mut file = Writer::new(DELAY);
    for _ in 0..(samples + u64::from(DELAY)).div_ceil(960) {
        file.push(&packet).unwrap();
    }
    file.finish(samples).unwrap()
}

pub fn recording(samples: u64) -> Vec<u8> {
    recording_of(samples, 80)
}
