//! Your own share, drawn for you in the app as it is captured (issue #113): never
//! received back from the media server, so it costs no bandwidth and shows what goes
//! out without the network's delay.
//!
//! A capture offers every frame it sends ([`FrameOut::frame`](super::FrameOut::frame));
//! one goes to the app only while the app shows the share, no more often than it draws
//! it, and no bigger. On macOS that frame is ScreenCaptureKit's own IOSurface, which
//! the app draws as it is: no copy. Elsewhere it is scaled down to the size drawn, then
//! converted to BGRA, on the capture's thread.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::VideoBuffer;
use yapp_client_core::call::{Picture, PreviewSize, ShareFrame, ShareFrames};

use super::{FrameSize, fit_within};
use crate::share::watch::bgra;

/// Where a share's frames are drawn for you, and how; shared by the call and each
/// capture in it. Cheap to clone.
#[derive(Clone, Default)]
pub(crate) struct Preview(Arc<Mutex<Option<Tap>>>);

struct Tap {
    size: PreviewSize,
    frames: ShareFrames,
    /// When the next frame is due; `None`: at once.
    next: Option<Instant>,
}

impl Preview {
    /// Draw frames at `size` into `frames` from now on; `None`: stop.
    pub(crate) fn set(&self, preview: Option<(PreviewSize, ShareFrames)>) {
        *self.lock() = preview.map(|(size, frames)| Tap {
            size,
            frames,
            next: None,
        });
    }

    /// A frame captured now: hand it over if it is drawn, and due.
    pub(crate) fn offer(&self, buffer: &dyn VideoBuffer) {
        self.offer_at(buffer, Instant::now());
    }

    fn offer_at(&self, buffer: &dyn VideoBuffer, now: Instant) {
        let (size, frames) = {
            let mut tap = self.lock();
            let Some(tap) = tap
                .as_mut()
                .filter(|tap| tap.next.is_none_or(|next| now >= next))
            else {
                return;
            };
            tap.next = Some(next_due(tap.next, now, tap.size.fps));
            (tap.size, tap.frames.clone())
        };
        // Converted with the lock let go: the app may change the size meanwhile.
        if let Some(frame) = picture(buffer, size) {
            frames.send(frame);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Tap>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// When the frame after one sent `now` is due, at `fps` a second, the one sent having
/// been due at `was_due`. Counted from when it was due, not when it went: captures tick
/// unevenly and at their own rate, so a frame goes a little late, and counting from
/// then would lose a frame now and then. One far behind (the screen was still) starts
/// afresh.
fn next_due(was_due: Option<Instant>, now: Instant, fps: u32) -> Instant {
    let every = Duration::from_secs(1) / fps.max(1);
    match was_due {
        Some(due) if now < due + every => due + every,
        _ => now + every,
    }
}

/// `buffer` ready to draw at no more than `size`.
fn picture(buffer: &dyn VideoBuffer, size: PreviewSize) -> Option<ShareFrame> {
    #[cfg(target_os = "macos")]
    if let Some(surface) = crate::share::watch::PixelBuffer::of(buffer) {
        // ScreenCaptureKit's own buffer, which GPUI draws as it is, scaled on the GPU.
        return Some(ShareFrame {
            width: buffer.width(),
            height: buffer.height(),
            picture: Picture::Native(Arc::new(surface)),
        });
    }
    let captured = FrameSize {
        width: buffer.width(),
        height: buffer.height(),
    };
    let fit = fit_within(
        captured,
        FrameSize {
            width: size.width,
            height: size.height,
        },
    );
    let mut i420 = buffer.to_i420();
    let i420 = match fit == captured {
        true => i420,
        false => i420.scale(fit.width as i32, fit.height as i32),
    };
    Some(ShareFrame {
        width: fit.width,
        height: fit.height,
        picture: Picture::Bgra(Arc::new(bgra(&i420))),
    })
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::prelude::I420Buffer;

    use super::*;

    const TILE: PreviewSize = PreviewSize {
        width: 512,
        height: 288,
        fps: 15,
    };

    fn screen(width: u32, height: u32) -> I420Buffer {
        let mut buffer = I420Buffer::new(width, height);
        let (y, u, v) = buffer.data_mut();
        y.fill(82);
        u.fill(90);
        v.fill(240);
        buffer
    }

    fn received() -> (ShareFrames, Arc<Mutex<Vec<ShareFrame>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let into = got.clone();
        let frames = ShareFrames::new(move |frame| into.lock().unwrap().push(frame));
        (frames, got)
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    async fn what_a_share_captures_is_drawn_for_you_as_it_is_sent() {
        use livekit::webrtc::video_source::VideoResolution;
        use livekit::webrtc::video_source::native::NativeVideoSource;

        use crate::capture::{FrameOut, OpenSource as _, TestPattern};
        let size = FrameSize {
            width: 640,
            height: 360,
        };
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        let preview = Preview::default();
        let out = FrameOut::new(NativeVideoSource::new(resolution, true), size, |_| {})
            .with_preview(preview.clone());
        let (frames, got) = received();
        preview.set(Some((TILE, frames)));
        let capture = Box::new(TestPattern::new(size, 30)).start(out).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while got.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(capture);
        let got = got.lock().unwrap();
        let frame = got.first().expect("a frame drawn");
        assert_eq!((frame.width, frame.height), (512, 288));
    }

    #[test]
    fn nothing_is_drawn_while_the_app_doesnt_show_it() {
        let preview = Preview::default();
        let (frames, got) = received();
        preview.offer(&screen(64, 36));
        preview.set(Some((TILE, frames)));
        preview.offer(&screen(64, 36));
        preview.set(None);
        preview.offer(&screen(64, 36));
        assert_eq!(got.lock().unwrap().len(), 1, "only while shown");
    }

    #[test]
    fn a_screen_is_drawn_at_the_tiles_size_as_bgra() {
        let preview = Preview::default();
        let (frames, got) = received();
        preview.set(Some((TILE, frames)));
        preview.offer(&screen(1920, 1080));
        let got = got.lock().unwrap();
        let frame = &got[0];
        assert_eq!((frame.width, frame.height), (512, 288), "scaled to fit");
        let Picture::Bgra(pixels) = &frame.picture else {
            panic!("bgra");
        };
        assert_eq!(pixels.len(), 512 * 288 * 4);
        let red = &pixels[..4];
        assert!(red[2] > 200 && red[0] < 60 && red[3] == 255, "{red:?}");
    }

    #[test]
    fn a_small_window_isnt_scaled_up() {
        let preview = Preview::default();
        let (frames, got) = received();
        preview.set(Some((TILE, frames)));
        preview.offer(&screen(320, 200));
        let frame = &got.lock().unwrap()[0];
        assert_eq!((frame.width, frame.height), (320, 200));
    }

    #[test]
    fn a_share_at_60_a_second_is_drawn_at_the_tiles_rate() {
        let preview = Preview::default();
        let (frames, got) = received();
        preview.set(Some((TILE, frames)));
        let start = Instant::now();
        let frame = screen(64, 36);
        for i in 0..60u32 {
            // Captures tick unevenly: up to 2 ms late or early.
            let jitter = Duration::from_millis(u64::from(i % 5));
            let at = start + Duration::from_secs(1) * i / 60 + jitter;
            preview.offer_at(&frame, at);
        }
        assert_eq!(got.lock().unwrap().len(), 15);
    }

    #[test]
    fn the_next_frame_is_due_a_frames_time_after_the_last_was_due() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        assert_eq!(next_due(None, now, 20), at(50), "the first went at once");
        assert_eq!(
            next_due(Some(at(50)), at(58), 20),
            at(100),
            "8 ms late isn't lost"
        );
        assert_eq!(
            next_due(Some(at(50)), at(400), 20),
            at(450),
            "a still screen starts afresh"
        );
    }

    #[test]
    fn a_still_screen_is_drawn_at_once_when_it_changes() {
        let preview = Preview::default();
        let (frames, got) = received();
        preview.set(Some((TILE, frames)));
        let start = Instant::now();
        let frame = screen(64, 36);
        preview.offer_at(&frame, start);
        preview.offer_at(&frame, start + Duration::from_secs(3));
        preview.offer_at(&frame, start + Duration::from_millis(3020));
        assert_eq!(got.lock().unwrap().len(), 2, "then waits its turn again");
    }
}
