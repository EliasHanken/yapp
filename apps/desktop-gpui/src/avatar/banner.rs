//! Someone's banner, made the size a profile card draws it, as their picture is
//! ([`rendition`]). Decoding it also tells whether it's see-through: a logo on nothing is
//! drawn whole on their colour, and a photo fills the banner and is cut at its edges.
//!
//! All of it happens once for each banner and display scale, off the UI thread. An
//! animated banner stands still, on its first frame.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, RenderImage};
use image::{Frame, RgbaImage};
use yapp_client_core::ClientHandle;
use yapp_domain::ProfileImageId;

use super::rendition::{self, RenditionError};
use super::{DECODES, Made, ProfileImages, render_image};

/// How much of a banner, in hundredths, must let the card through before it's a logo and
/// not a photo. A photo with rounded corners stays a photo.
const SEE_THROUGH_PERCENT: u64 = 2;
/// The faintest a pixel may be and still count as solid: a photo's own noise is.
const SOLID: u8 = 250;
/// The largest side we make: a card's banner on the sharpest display.
const MAX_SIDE: f32 = 2048.0;

/// Where a banner comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BannerFile {
    /// One on the server.
    Saved(ProfileImageId),
    /// One picked on this computer and not saved yet.
    Picked(PathBuf),
}

/// The room a card has for a banner, in points.
#[derive(Clone, Copy, Debug)]
pub struct BannerRoom {
    pub width: f32,
    pub height: f32,
    /// How far a see-through one keeps from the edges.
    pub margin: f32,
}

impl BannerRoom {
    /// The room in device pixels on a display with this `scale`: all of it, and what's
    /// left inside the margin.
    fn on_display(self, scale: f32) -> Pixels {
        let pixels = |points: f32| (points * scale).ceil().clamp(1.0, MAX_SIDE) as u32;
        let inside = |points: f32| pixels(points - 2.0 * self.margin);
        Pixels {
            all: (pixels(self.width), pixels(self.height)),
            inside: (inside(self.width), inside(self.height)),
        }
    }
}

/// [`BannerRoom`] in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Pixels {
    all: (u32, u32),
    inside: (u32, u32),
}

/// A banner ready to draw.
#[derive(Clone)]
pub struct Banner {
    pub picture: Arc<RenderImage>,
    pub fit: Fit,
}

/// How a banner sits in its room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// All of it, inside the margin: it's see-through.
    Whole,
    /// Over everything, cut at the edges.
    Filled,
}

impl ProfileImages {
    /// The banner made for `room` if it's ready; otherwise fetch it (once) and make it,
    /// and redraw the view (whose cache `slot` finds) when done.
    pub fn banner<V: 'static>(
        &mut self,
        file: BannerFile,
        room: BannerRoom,
        client: &ClientHandle,
        rt: &tokio::runtime::Handle,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut ProfileImages,
    ) -> Option<Banner> {
        let pixels = room.on_display(self.scale);
        let key = (file.clone(), pixels);
        if let Some(made) = self.banners.get(&key) {
            return made.ready();
        }
        self.banners.insert(key.clone(), Made::Loading);
        let job = rt.spawn(make(client.clone(), file, pixels));
        cx.spawn(async move |this, cx| {
            let made = match job.await {
                Ok(Some(banner)) => Made::Ready(banner),
                Ok(None) => Made::Failed,
                Err(e) => {
                    log::warn!("making a banner: {e}");
                    Made::Failed
                }
            };
            let _ = this.update(cx, |view, cx| {
                slot(view).banners.insert(key, made);
                cx.notify();
            });
        })
        .detach();
        None
    }
}

/// Fetch `file` if it isn't here and make it fit `room`, off the UI thread. `None`
/// (logged) if it can't be had.
async fn make(client: ClientHandle, file: BannerFile, room: Pixels) -> Option<Banner> {
    let path = match file {
        BannerFile::Picked(path) => path,
        BannerFile::Saved(id) => client
            .profile_image_file(id)
            .await
            .inspect_err(|e| log::warn!("fetching a banner: {e}"))
            .ok()?,
    };
    // Held while decoding; the semaphore is never closed.
    let _turn = DECODES.acquire().await.ok()?;
    let made = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path)
            .inspect_err(|e| log::warn!("reading a banner: {e}"))
            .ok()?;
        let (picture, fit) = fitted(&bytes, room)
            .inspect_err(|e| log::warn!("making a banner: {e}"))
            .ok()?;
        Some(Banner {
            picture: Arc::new(render_image(vec![Frame::new(picture)])),
            fit,
        })
    });
    made.await
        .inspect_err(|e| log::warn!("making a banner: {e}"))
        .ok()
        .flatten()
}

/// `bytes` (a PNG, JPEG, GIF or WebP) made for `room`, and how it sits there.
fn fitted(bytes: &[u8], room: Pixels) -> Result<(RgbaImage, Fit), RenditionError> {
    let mut picture = rendition::upright(bytes)?;
    let whole = picture.dimensions();
    if whole.0 == 0 || whole.1 == 0 {
        return Err(RenditionError::Empty);
    }
    let fit = fit_of(&picture);
    let (part, size) = match fit {
        Fit::Whole => (whole, largest_in(room.inside, whole)),
        Fit::Filled => (largest_in(whole, room.all), room.all),
    };
    // Clear pixels have a colour too, often black. Weighed by how solid they are, they
    // leave no dark edge round a logo when it's made smaller.
    weigh(&mut picture);
    let mut made = rendition::centre(&picture, part, size);
    unweigh(&mut made);
    Ok((made, fit))
}

fn fit_of(picture: &RgbaImage) -> Fit {
    let all = u64::from(picture.width()) * u64::from(picture.height());
    let clear = picture.pixels().filter(|p| p.0[3] < SOLID).count() as u64;
    match clear * 100 > all * SEE_THROUGH_PERCENT {
        true => Fit::Whole,
        false => Fit::Filled,
    }
}

/// The largest size with `shape`'s proportions that fits in `room`, at least a pixel each
/// way.
fn largest_in(room: (u32, u32), shape: (u32, u32)) -> (u32, u32) {
    let (width, height) = (f64::from(shape.0), f64::from(shape.1));
    let scale = (f64::from(room.0) / width).min(f64::from(room.1) / height);
    let side = |length: f64, most: u32| ((length * scale).round() as u32).clamp(1, most.max(1));
    (side(width, room.0), side(height, room.1))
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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba};

    use super::*;

    const ROOM: Pixels = Pixels {
        all: (340, 124),
        inside: (322, 106),
    };
    const RED: Rgba<u8> = Rgba([220, 30, 30, 255]);
    const CLEAR: Rgba<u8> = Rgba([0, 0, 0, 0]);

    fn file(picture: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        let written = match format {
            ImageFormat::Jpeg => image::DynamicImage::from(picture.clone())
                .to_rgb8()
                .write_to(&mut Cursor::new(&mut bytes), format),
            _ => picture.write_to(&mut Cursor::new(&mut bytes), format),
        };
        written.expect("encoding a test picture");
        bytes
    }

    /// A red disc on nothing, `width`×`height`.
    fn logo(width: u32, height: u32) -> RgbaImage {
        let (x0, y0) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
        let radius = x0.min(y0);
        RgbaImage::from_fn(width, height, |x, y| {
            match (f64::from(x) + 0.5 - x0).hypot(f64::from(y) + 0.5 - y0) < radius {
                true => RED,
                false => CLEAR,
            }
        })
    }

    #[test]
    fn a_see_through_picture_is_kept_whole_inside_the_margin() {
        let (made, fit) = fitted(&file(&logo(600, 600), ImageFormat::Png), ROOM).unwrap();
        assert_eq!(fit, Fit::Whole);
        assert_eq!(made.dimensions(), (106, 106), "as tall as the room inside");
        assert_eq!(made.get_pixel(53, 1).0[3], 255, "its top is there");
        assert_eq!(made.get_pixel(0, 0).0[3], 0, "and still see-through");

        let (wide, _) = fitted(&file(&logo(2000, 200), ImageFormat::Png), ROOM).unwrap();
        assert_eq!(wide.dimensions(), (322, 32), "a wide one, as wide as it");
        let (small, _) = fitted(&file(&logo(20, 20), ImageFormat::Png), ROOM).unwrap();
        assert_eq!(small.dimensions(), (106, 106), "a small one grows");
    }

    #[test]
    fn a_photo_fills_the_room_and_is_cut_at_the_edges() {
        // Red bands above and below, blue in the middle.
        let photo = RgbaImage::from_fn(340, 400, |_, y| match (138..262).contains(&y) {
            true => Rgba([0, 0, 255, 255]),
            false => RED,
        });
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let (made, fit) = fitted(&file(&photo, format), ROOM).unwrap();
            assert_eq!(fit, Fit::Filled, "{format:?}");
            assert_eq!(made.dimensions(), (340, 124));
            for y in [3, 62, 120] {
                let pixel = made.get_pixel(170, y);
                assert!(pixel[2] > 200 && pixel[0] < 60, "{format:?} {y}: {pixel:?}");
            }
        }
    }

    #[test]
    fn a_photo_with_rounded_corners_or_a_faint_pixel_is_still_a_photo() {
        let corner = 16;
        let rounded = RgbaImage::from_fn(680, 240, |x, y| {
            let (dx, dy) = (x.min(679 - x), y.min(239 - y));
            let outside = dx < corner
                && dy < corner
                && f64::from(corner - dx).hypot(f64::from(corner - dy)) > f64::from(corner);
            if outside { CLEAR } else { RED }
        });
        assert_eq!(rounded.get_pixel(0, 0), &CLEAR);
        assert_eq!(fit_of(&rounded), Fit::Filled);
        let grainy = RgbaImage::from_pixel(50, 50, Rgba([9, 9, 9, 254]));
        assert_eq!(fit_of(&grainy), Fit::Filled);
        let glass = RgbaImage::from_pixel(50, 50, Rgba([9, 9, 9, 128]));
        assert_eq!(fit_of(&glass), Fit::Whole);
    }

    #[test]
    fn a_logo_has_no_dark_edge_where_it_meets_the_colour() {
        let (made, _) = fitted(&file(&logo(1000, 1000), ImageFormat::Png), ROOM).unwrap();
        let edge = |p: &&Rgba<u8>| (40..250).contains(&p.0[3]);
        let edges: Vec<_> = made.pixels().filter(edge).collect();
        assert!(!edges.is_empty(), "a round logo has soft edges");
        for pixel in edges {
            assert!(pixel[0] > 200, "as red as the logo, got {pixel:?}");
        }
    }

    #[test]
    fn the_first_frame_of_an_animation_stands_for_it() {
        let mut bytes = Vec::new();
        {
            let mut gif = image::codecs::gif::GifEncoder::new(&mut bytes);
            let blue = RgbaImage::from_pixel(60, 60, Rgba([0, 0, 255, 255]));
            gif.encode_frames([Frame::new(logo(60, 60)), Frame::new(blue)])
                .expect("encoding a test GIF");
        }
        let (made, fit) = fitted(&bytes, ROOM).unwrap();
        assert_eq!(fit, Fit::Whole);
        assert!(made.get_pixel(53, 53)[0] > 180, "red, as it starts");
    }

    #[test]
    fn a_strip_or_junk_is_no_trouble() {
        let strip = RgbaImage::from_pixel(4000, 1, RED);
        let (made, _) = fitted(&file(&strip, ImageFormat::Png), ROOM).unwrap();
        assert_eq!(made.dimensions(), ROOM.all);
        assert!(fitted(b"not a picture", ROOM).is_err());
    }

    #[test]
    fn the_room_is_counted_in_the_displays_own_pixels() {
        let room = BannerRoom {
            width: 338.0,
            height: 124.0,
            margin: 9.0,
        };
        let retina = room.on_display(2.0);
        assert_eq!((retina.all, retina.inside), ((676, 248), (640, 212)));
        assert_eq!(room.on_display(1000.0).all, (2048, 2048));
    }
}
