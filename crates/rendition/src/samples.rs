//! Small made-up pictures, for tests.

use image::{ImageEncoder as _, Rgba, RgbaImage};

/// `picture` as a PNG file.
pub fn png(picture: &RgbaImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            picture.as_raw(),
            picture.width(),
            picture.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("a PNG goes into memory");
    bytes
}

/// A PNG whose header claims `width`×`height` (its pixel data is a 1×1 picture's:
/// nothing past the header may be decoded).
pub fn png_claiming(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = png(&RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 255])));
    // Signature (8), IHDR length (4) and type (4), then width and height.
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = crc32(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&crc.to_be_bytes());
    bytes
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
