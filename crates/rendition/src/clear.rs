//! Pictures one can see through.

use image::RgbaImage;

use crate::centre;

/// How many of `picture`'s pixels are less solid than `solid`.
pub fn clear_pixels(picture: &RgbaImage, solid: u8) -> u64 {
    picture.pixels().filter(|p| p.0[3] < solid).count() as u64
}

/// [`centre`], for a picture that may be see-through. Clear pixels have a colour too, often
/// black. Weighed by how solid they are, they leave no dark edge round a logo when it's made
/// smaller.
pub fn centre_weighed(mut picture: RgbaImage, part: (u32, u32), size: (u32, u32)) -> RgbaImage {
    weigh(&mut picture);
    let mut made = centre(&picture, part, size);
    unweigh(&mut made);
    made
}

/// Multiply each pixel's colour by how solid it is.
fn weigh(picture: &mut RgbaImage) {
    for pixel in picture.pixels_mut() {
        let [red, green, blue, solid] = pixel.0;
        if solid < u8::MAX {
            let part = |c: u8| ((u16::from(c) * u16::from(solid) + 127) / 255) as u8;
            pixel.0 = [part(red), part(green), part(blue), solid];
        }
    }
}

/// Undo [`weigh`].
fn unweigh(picture: &mut RgbaImage) {
    for pixel in picture.pixels_mut() {
        let [red, green, blue, solid] = pixel.0;
        if solid > 0 && solid < u8::MAX {
            let full = |c: u8| (u16::from(c) * 255 / u16::from(solid)).min(255) as u8;
            pixel.0 = [full(red), full(green), full(blue), solid];
        }
    }
}
