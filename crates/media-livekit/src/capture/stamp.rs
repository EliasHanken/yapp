//! A time painted into a generated frame and read back from the frame received, to
//! measure capture-to-display delay (M2b slice 5) without a camera pointed at a screen.
//!
//! The time is the wall clock in microseconds (so sender and watcher may be different
//! processes on one machine), 48 bits of it, painted in the top-left corner as a row of
//! black and white squares: four sync bits, the 48 bits, and an 8-bit checksum. Squares
//! are big enough (16 pixels at 1024 wide and more) to come through H.264 at any
//! bitrate a share uses; a frame whose squares don't read back is skipped, never
//! misread.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use yapp_client_core::call::{Picture, ShareFrame};

const SYNC: u64 = 0b1010;
const SYNC_BITS: u32 = 4;
const TIME_BITS: u32 = 48;
const CHECK_BITS: u32 = 8;
const BITS: u32 = SYNC_BITS + TIME_BITS + CHECK_BITS;
/// Luma of a 0 and a 1 (video range: 16 is black, 235 white).
const DARK: u8 = 16;
const LIGHT: u8 = 235;

/// The side of each square, in pixels, for a frame `width` wide; `None` if it is too
/// narrow to carry a stamp.
fn square(width: u32) -> Option<u32> {
    let side = (width / 64).min(16);
    (side >= 2).then_some(side)
}

/// Rows of the picture the stamp covers, for a frame `width` × `height`.
pub fn rows(width: u32, height: u32) -> u32 {
    square(width).map_or(0, |side| side.min(height))
}

/// The wall clock now, as a stamp holds it.
pub fn now() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_micros()).unwrap_or(u64::MAX) & mask(TIME_BITS)
}

/// How long ago `stamp` (from [`now`]) was taken, on this machine's clock.
pub fn age(stamp: u64) -> Duration {
    let elapsed = now().wrapping_sub(stamp) & mask(TIME_BITS);
    Duration::from_micros(elapsed)
}

fn mask(bits: u32) -> u64 {
    (1u64 << bits) - 1
}

fn checksum(time: u64) -> u64 {
    time.to_le_bytes()[..6]
        .iter()
        .fold(0u8, |sum, b| sum.rotate_left(1) ^ b)
        .into()
}

/// Paint `time` (from [`now`]) into the luma plane `y` (rows `stride` apart) of a
/// frame `width` × `height`. Does nothing to a frame too small for it.
pub fn paint(y: &mut [u8], stride: usize, width: u32, height: u32, time: u64) {
    let Some(side) = square(width) else {
        return;
    };
    let time = time & mask(TIME_BITS);
    let word = (SYNC << (TIME_BITS + CHECK_BITS)) | (time << CHECK_BITS) | checksum(time);
    let side = side as usize;
    for row in 0..side.min(height as usize) {
        let Some(line) = y.get_mut(row * stride..row * stride + side * BITS as usize) else {
            return;
        };
        for (bit, square) in line.chunks_mut(side).enumerate() {
            let on = word >> (BITS as usize - 1 - bit) & 1 == 1;
            square.fill(if on { LIGHT } else { DARK });
        }
    }
}

/// The time painted into a frame `width` wide, from the luma of its pixels (`luma(x,
/// y)`); `None` if it doesn't read back cleanly.
pub fn read(width: u32, luma: impl Fn(u32, u32) -> u8) -> Option<u64> {
    let side = square(width)?;
    let middle = side / 2;
    let word = (0..BITS).fold(0u64, |word, bit| {
        let on = luma(bit * side + middle, middle) >= 128;
        (word << 1) | u64::from(on)
    });
    let time = (word >> CHECK_BITS) & mask(TIME_BITS);
    let sync = word >> (TIME_BITS + CHECK_BITS);
    (sync == SYNC && word & mask(CHECK_BITS) == checksum(time)).then_some(time)
}

/// The time painted into a frame received, if it reads back.
pub fn read_frame(frame: &ShareFrame) -> Option<u64> {
    let rows = rows(frame.width, frame.height) as usize;
    match &frame.picture {
        // Grey squares: green is as good as luma (black 0, white 255 once converted).
        Picture::Bgra(pixels) => {
            let stride = frame.width as usize * 4;
            read(frame.width, |x, y| {
                pixels
                    .get(y as usize * stride + x as usize * 4 + 1)
                    .copied()
                    .unwrap_or(0)
            })
        }
        #[cfg(target_os = "macos")]
        Picture::Native(native) => {
            let pixels = native.downcast_ref::<crate::share::watch::PixelBuffer>()?;
            let (luma, stride) = pixels.top_luma(rows)?;
            read(frame.width, |x, y| {
                luma.get(y as usize * stride + x as usize)
                    .copied()
                    .unwrap_or(0)
            })
        }
        #[cfg(not(target_os = "macos"))]
        Picture::Native(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey luma plane `width` × `height`.
    fn plane(width: u32, height: u32) -> Vec<u8> {
        vec![128; (width * height) as usize]
    }

    #[test]
    fn a_stamp_reads_back_as_painted() {
        let (width, height) = (1920, 1080);
        let mut y = plane(width, height);
        let time = now();
        paint(&mut y, width as usize, width, height, time);
        let luma = |x: u32, row: u32| y[(row * width + x) as usize];
        assert_eq!(read(width, luma), Some(time));
        assert_eq!(rows(width, height), 16);
    }

    #[test]
    fn a_stamp_survives_noise_but_not_damage() {
        let width = 640;
        let mut y = plane(width, 360);
        paint(&mut y, width as usize, width, 360, 0x1234_5678_9abc);
        // Compression blurs: values move, but stay on their side of the middle.
        let noisy = |x: u32, row: u32| {
            let v = y[(row * width + x) as usize];
            if v > 128 { v - 60 } else { v + 60 }
        };
        assert_eq!(read(width, noisy), Some(0x1234_5678_9abc));
        // A square that flipped is caught by the checksum or the sync bits.
        for flipped in 0..BITS {
            let damaged = |x: u32, row: u32| {
                let v = y[(row * width + x) as usize];
                if x / 10 == flipped { 255 - v } else { v }
            };
            assert_eq!(read(width, damaged), None, "square {flipped} flipped");
        }
    }

    #[test]
    fn a_frame_too_narrow_carries_no_stamp() {
        let mut y = plane(100, 100);
        paint(&mut y, 100, 100, 100, now());
        assert!(y.iter().all(|v| *v == 128), "nothing painted");
        assert_eq!(read(100, |_, _| 235), None);
    }

    #[test]
    fn age_is_how_long_ago_even_across_the_wrap() {
        let earlier = now().wrapping_sub(5_000) & mask(TIME_BITS);
        let age = age(earlier);
        assert!(
            age >= Duration::from_millis(5) && age < Duration::from_secs(1),
            "{age:?}"
        );
    }
}
