//! Shared parts of the screen sharing spike: LiveKit passes, the time code the test window
//! draws and the watcher reads back, and the numbers both sides report.
//!
//! The test window draws a row of [`CELLS`] black or white cells across its top: the low
//! 40 bits of the wall clock in milliseconds when that frame was drawn, then an 8-bit check.
//! The watcher samples the same cells in the luma plane of each received frame, so the
//! delay it reports covers drawing, compositing, capture, encoding, the SFU, decoding and
//! (in a window) drawing again. Both processes run on one Mac and share its clock.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// The LiveKit this spike starts (docs/research/screen-capture.md): dev key, loopback only.
pub const DEFAULT_URL: &str = "ws://127.0.0.1:37890";
pub const API_KEY: &str = "devkey";
pub const API_SECRET: &str = "secret";
pub const ROOM: &str = "screen-capture-spike";

/// Cells in the time code: 40 bits of time, 8 bits of check.
pub const CELLS: usize = 48;
/// The time code's band, as fractions of the frame (so scaling doesn't matter).
pub const BAND_LEFT: f32 = 0.02;
pub const BAND_RIGHT: f32 = 0.98;
pub const BAND_TOP: f32 = 0.06;
pub const BAND_BOTTOM: f32 = 0.16;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_millis() as u64
}

/// The cells for time `ms`: `true` is white.
pub fn encode(ms: u64) -> [bool; CELLS] {
    let value = ms & ((1 << 40) - 1);
    let check = checksum(value);
    let word = value | (u64::from(check) << 40);
    let mut cells = [false; CELLS];
    for (i, cell) in cells.iter_mut().enumerate() {
        *cell = (word >> i) & 1 == 1;
    }
    cells
}

/// The time read from `cells`, completed with the high bits of `now_ms`. `None` if the
/// check fails (a frame torn mid-update, or one that isn't the test window).
pub fn decode(cells: &[bool; CELLS], now_ms: u64) -> Option<u64> {
    let mut word = 0u64;
    for (i, &cell) in cells.iter().enumerate() {
        if cell {
            word |= 1 << i;
        }
    }
    let value = word & ((1 << 40) - 1);
    let check = (word >> 40) as u8;
    if check != checksum(value) {
        return None;
    }
    let high = now_ms & !((1 << 40) - 1);
    let mut ms = high | value;
    // The 40-bit counter wraps every 35 years; handle it anyway.
    if ms > now_ms + 60_000 {
        ms = ms.wrapping_sub(1 << 40);
    }
    Some(ms)
}

fn checksum(value: u64) -> u8 {
    value.to_le_bytes()[..5].iter().fold(0xA5u8, |acc, b| acc.rotate_left(3) ^ b)
}

/// The centre of cell `i`, as fractions of the frame's width and height.
pub fn cell_center(i: usize) -> (f32, f32) {
    let w = (BAND_RIGHT - BAND_LEFT) / CELLS as f32;
    (BAND_LEFT + w * (i as f32 + 0.5), (BAND_TOP + BAND_BOTTOM) / 2.0)
}

/// Read the time code from an 8-bit luma plane.
pub fn read_luma(plane: &[u8], stride: usize, width: usize, height: usize) -> [bool; CELLS] {
    let mut cells = [false; CELLS];
    for (i, cell) in cells.iter_mut().enumerate() {
        let (fx, fy) = cell_center(i);
        let cx = (fx * width as f32) as usize;
        let cy = (fy * height as f32) as usize;
        // Average a small square, which shrugs off compression noise at cell centres.
        let (mut sum, mut n) = (0u32, 0u32);
        for y in cy.saturating_sub(2)..=(cy + 2).min(height - 1) {
            for x in cx.saturating_sub(2)..=(cx + 2).min(width - 1) {
                if let Some(&v) = plane.get(y * stride + x) {
                    sum += u32::from(v);
                    n += 1;
                }
            }
        }
        *cell = n > 0 && sum / n > 128;
    }
    cells
}

/// A LiveKit access token (HS256 JWT) for `identity` in `room`.
pub fn token(identity: &str, room: &str, publish: bool) -> String {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let header = b64.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let now = now_ms() / 1000;
    let claims = serde_json::json!({
        "iss": API_KEY,
        "sub": identity,
        "nbf": now - 10,
        "exp": now + 3600,
        "video": {
            "room": room,
            "roomJoin": true,
            "canPublish": publish,
            "canSubscribe": true,
            "canPublishSources": if publish { vec!["screen_share"] } else { vec![] },
        }
    });
    let payload = b64.encode(claims.to_string());
    let signing_input = format!("{header}.{payload}");
    let mut mac = Hmac::<Sha256>::new_from_slice(API_SECRET.as_bytes()).expect("any key length");
    mac.update(signing_input.as_bytes());
    let signature = b64.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{signature}")
}

/// Percentile `p` (0..=100) of `values`, which it sorts.
pub fn percentile(values: &mut [f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * (values.len() - 1) as f64).round() as usize;
    Some(values[rank])
}

/// A command-line flag's value: `--name value`.
pub fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args();
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
}

pub fn flag(name: &str) -> bool {
    std::env::args().any(|a| a == name)
}

/// Whether this process may capture the screen without asking (TCC's Screen Recording).
/// Never shows a prompt.
pub fn preflight() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
    }
    // SAFETY: no arguments, no side effects besides the check.
    unsafe { CGPreflightScreenCaptureAccess() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_code_round_trips() {
        let now = now_ms();
        for ms in [now, now - 1, now - 12_345, 0x00ff_ffff_ffff] {
            assert_eq!(decode(&encode(ms), now.max(ms)), Some(ms));
        }
    }

    #[test]
    fn a_flipped_cell_is_rejected() {
        let now = now_ms();
        let mut cells = encode(now);
        cells[7] = !cells[7];
        assert_eq!(decode(&cells, now), None);
    }

    #[test]
    fn reads_the_code_from_a_drawn_plane() {
        let (w, h) = (1920, 1080);
        let now = now_ms();
        let cells = encode(now);
        let mut plane = vec![0u8; w * h];
        let cell_w = (BAND_RIGHT - BAND_LEFT) / CELLS as f32 * w as f32;
        for y in (BAND_TOP * h as f32) as usize..(BAND_BOTTOM * h as f32) as usize {
            for x in 0..w {
                let fx = (x as f32 - BAND_LEFT * w as f32) / cell_w;
                if fx >= 0.0 && (fx as usize) < CELLS && cells[fx as usize] {
                    plane[y * w + x] = 235;
                }
            }
        }
        assert_eq!(decode(&read_luma(&plane, w, w, h), now), Some(now));
    }
}
#[cfg(feature = "sck-capturer")]
pub mod sck;
pub mod layers;
