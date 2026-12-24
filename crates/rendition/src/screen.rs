//! A part of a display's picture: cut out, and made small to show what's in it. A 5K display
//! is 14.7 million pixels.

use image::{DynamicImage, RgbImage, RgbaImage, imageops};

/// The part of a display's `bgra` pixels (rows of `width`) that's `size` big at `at`, without
/// the alpha a screen doesn't have; `None` if any of it lies outside.
pub fn cut_out(bgra: &[u8], width: u32, at: (u32, u32), size: (u32, u32)) -> Option<RgbImage> {
    if at.0.checked_add(size.0)? > width {
        return None;
    }
    let line = width as usize * 4;
    let (left, wide) = (at.0 as usize * 4, size.0 as usize * 4);
    let mut rgb = Vec::with_capacity(size.0 as usize * size.1 as usize * 3);
    for y in at.1..at.1.checked_add(size.1)? {
        let from = y as usize * line + left;
        for pixel in bgra.get(from..from + wide)?.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    RgbImage::from_raw(size.0, size.1, rgb)
}

/// `picture` averaged down to `size`, in BGRA order, as GPUI draws it.
pub fn small_bgra(picture: &RgbImage, size: (u32, u32)) -> RgbaImage {
    let small = imageops::thumbnail(picture, size.0, size.1);
    let mut bgra = DynamicImage::ImageRgb8(small).into_rgba8();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    bgra
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    /// 3×2 pixels, each with its place in its colours.
    fn screen() -> Vec<u8> {
        let places = (0..2_u8).flat_map(|y| (0..3_u8).map(move |x| (x, y)));
        places.flat_map(|(x, y)| [x, y, 200, 9]).collect()
    }

    #[test]
    fn the_part_asked_for_comes_out_with_its_colours() {
        let part = cut_out(&screen(), 3, (1, 0), (2, 2)).expect("it's inside");
        assert_eq!(part.dimensions(), (2, 2));
        for (x, y, pixel) in part.enumerate_pixels() {
            assert_eq!(*pixel, Rgb([200, y as u8, x as u8 + 1]), "{x},{y}");
        }
    }

    #[test]
    fn a_part_that_lies_outside_is_none() {
        for (at, size) in [
            ((2, 0), (2, 1)),
            ((0, 1), (1, 2)),
            ((u32::MAX, 0), (1, 1)),
            ((0, u32::MAX), (1, 1)),
        ] {
            assert_eq!(cut_out(&screen(), 3, at, size), None, "{at:?} {size:?}");
        }
    }

    #[test]
    fn small_is_bgra_and_solid() {
        let small = small_bgra(&RgbImage::from_pixel(8, 8, Rgb([1, 2, 3])), (2, 1));
        assert_eq!(small.dimensions(), (2, 1));
        assert!(small.pixels().all(|p| p.0 == [3, 2, 1, 255]));
    }
}
