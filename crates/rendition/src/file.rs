//! A picture as a file. Making one goes over every pixel, in code made where it's asked for.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageError, ImageFormat, RgbImage};

/// `picture` as a PNG.
pub fn png(picture: &DynamicImage) -> Result<Vec<u8>, ImageError> {
    let mut file = Cursor::new(Vec::new());
    picture.write_to(&mut file, ImageFormat::Png)?;
    Ok(file.into_inner())
}

/// `picture` as a PNG, made quick rather than small: a whole 5K display should be ready before
/// you've picked where it goes.
pub fn quick_png(picture: &RgbImage) -> Result<Vec<u8>, ImageError> {
    let mut file = Vec::new();
    picture.write_with_encoder(PngEncoder::new_with_quality(
        &mut file,
        CompressionType::Fast,
        FilterType::Adaptive,
    ))?;
    Ok(file)
}

/// `picture` as a JPEG, `quality` out of 100.
pub fn jpeg(picture: &DynamicImage, quality: u8) -> Result<Vec<u8>, ImageError> {
    let mut file = Vec::new();
    picture.write_with_encoder(JpegEncoder::new_with_quality(&mut file, quality))?;
    Ok(file)
}
