//! A packed I420 picture: what the effects work on. Frames come in as any of libwebrtc's
//! buffers (NV12 from a camera, I420 from the test camera, a pixel buffer on macOS) and
//! go out as an [`I420Buffer`].

use livekit::webrtc::prelude::{I420Buffer, VideoBuffer};
use yapp_client_core::call::BackgroundPicture;

/// Planes without padding: luma `width`×`height`, each chroma plane a quarter of that.
/// Both sides are multiples of 8, as the compositor's quarter-size blur wants.
#[derive(PartialEq, Eq)]
pub(crate) struct I420 {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) y: Vec<u8>,
    pub(crate) u: Vec<u8>,
    pub(crate) v: Vec<u8>,
}

impl Clone for I420 {
    fn clone(&self) -> Self {
        Self {
            y: self.y.clone(),
            u: self.u.clone(),
            v: self.v.clone(),
            ..*self
        }
    }

    /// Into the memory it has already.
    fn clone_from(&mut self, from: &Self) {
        (self.width, self.height) = (from.width, from.height);
        self.y.clone_from(&from.y);
        self.u.clone_from(&from.u);
        self.v.clone_from(&from.v);
    }
}

impl std::fmt::Debug for I420 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "I420 {}x{}", self.width, self.height)
    }
}

impl I420 {
    /// Black (limited range).
    pub(crate) fn new(width: usize, height: usize) -> Self {
        let chroma = (width / 2) * (height / 2);
        Self {
            width,
            height,
            y: vec![16; width * height],
            u: vec![128; chroma],
            v: vec![128; chroma],
        }
    }

    pub(crate) fn plane(&self, p: usize) -> &[u8] {
        match p {
            0 => &self.y,
            1 => &self.u,
            _ => &self.v,
        }
    }

    pub(crate) fn plane_mut(&mut self, p: usize) -> &mut [u8] {
        match p {
            0 => &mut self.y,
            1 => &mut self.u,
            _ => &mut self.v,
        }
    }

    /// `buffer`, scaled down to fit `max` if it's bigger, cropped to multiples of 8, into
    /// `self` (resized as needed). False for a picture too small to work on.
    pub(crate) fn copy_from(&mut self, buffer: &dyn VideoBuffer, max: (u32, u32)) -> bool {
        let mut i420 = buffer.to_i420();
        let (w, h) = (i420.width(), i420.height());
        if w > max.0 || h > max.1 {
            let scale = f64::min(
                f64::from(max.0) / f64::from(w),
                f64::from(max.1) / f64::from(h),
            );
            let fit = |side: u32| (((f64::from(side) * scale) as u32) & !1).max(2) as i32;
            i420 = i420.scale(fit(w), fit(h));
        }
        let (w, h) = (i420.width() as usize, i420.height() as usize);
        let (width, height) = (w & !7, h & !7);
        if width == 0 || height == 0 {
            return false;
        }
        if (self.width, self.height) != (width, height) {
            *self = I420::new(width, height);
        }
        let (sy, su, sv) = i420.strides();
        let (y, u, v) = i420.data();
        copy_plane(y, sy as usize, &mut self.y, width, height);
        copy_plane(u, su as usize, &mut self.u, width / 2, height / 2);
        copy_plane(v, sv as usize, &mut self.v, width / 2, height / 2);
        true
    }

    /// A buffer for the encoder.
    pub(crate) fn to_buffer(&self) -> I420Buffer {
        let mut out = I420Buffer::new(self.width as u32, self.height as u32);
        let (sy, su, sv) = out.strides();
        let (y, u, v) = out.data_mut();
        let (w, h) = (self.width, self.height);
        for (src, dst, stride, pw, ph) in [
            (&self.y, y, sy, w, h),
            (&self.u, u, su, w / 2, h / 2),
            (&self.v, v, sv, w / 2, h / 2),
        ] {
            for row in 0..ph {
                dst[row * stride as usize..][..pw].copy_from_slice(&src[row * pw..][..pw]);
            }
        }
        out
    }

    /// `picture` (RGB) scaled to `width`×`height` without changing its shape (it's
    /// 16:9, as cameras mostly are; another shape is cropped from its middle), sampled
    /// at each pixel's centre, in BT.601 limited range as cameras send.
    pub(crate) fn from_picture(picture: &BackgroundPicture, width: usize, height: usize) -> Self {
        let (pw, ph) = (picture.width() as usize, picture.height() as usize);
        let rgb = picture.rgb();
        // Fill: the larger scale, the overflow cropped evenly.
        let scale = f64::max(width as f64 / pw as f64, height as f64 / ph as f64);
        let (cw, ch) = (width as f64 / scale, height as f64 / scale);
        let (ox, oy) = ((pw as f64 - cw) / 2.0, (ph as f64 - ch) / 2.0);
        let at = |x: usize, y: usize| {
            let sx = (ox + (x as f64 + 0.5) / scale) as usize;
            let sy = (oy + (y as f64 + 0.5) / scale) as usize;
            let i = (sy.min(ph - 1) * pw + sx.min(pw - 1)) * 3;
            (
                f32::from(rgb[i]),
                f32::from(rgb[i + 1]),
                f32::from(rgb[i + 2]),
            )
        };
        let mut out = I420::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let (r, g, b) = at(x, y);
                out.y[y * width + x] = (16.0 + 0.257 * r + 0.504 * g + 0.098 * b).round() as u8;
            }
        }
        for y in 0..height / 2 {
            for x in 0..width / 2 {
                // The mean of the four pixels each chroma sample covers.
                let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = at(2 * x + dx, 2 * y + dy);
                    (r, g, b) = (r + p.0 / 4.0, g + p.1 / 4.0, b + p.2 / 4.0);
                }
                let i = y * (width / 2) + x;
                out.u[i] = (128.0 - 0.148 * r - 0.291 * g + 0.439 * b).round() as u8;
                out.v[i] = (128.0 + 0.439 * r - 0.368 * g - 0.071 * b).round() as u8;
            }
        }
        out
    }

    /// Something camera-like for tests: smooth gradients plus per-pixel
    /// noise, different for every `seed`.
    #[cfg(test)]
    pub(crate) fn fill_pattern(&mut self, seed: u32) {
        let mut state = seed.wrapping_mul(2_654_435_761) | 1;
        let mut noise = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state & 15) as i32 - 8
        };
        let (w, h) = (self.width, self.height);
        let shift = seed as usize;
        for y in 0..h {
            for x in 0..w {
                let base = (((x + shift) * 160 / w) + (y * 60 / h)) as i32 + 30;
                self.y[y * w + x] = (base + noise()).clamp(16, 235) as u8;
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                let i = y * (w / 2) + x;
                self.u[i] = (128 + (x * 40 / w) as i32 - 10 + noise() / 2).clamp(16, 240) as u8;
                self.v[i] = (128 + (y * 40 / h) as i32 - 10 + noise() / 2).clamp(16, 240) as u8;
            }
        }
    }
}

fn copy_plane(src: &[u8], stride: usize, dst: &mut [u8], width: usize, height: usize) {
    for row in 0..height {
        dst[row * width..][..width].copy_from_slice(&src[row * stride..][..width]);
    }
}
