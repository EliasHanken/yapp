//! Generated frames in place of a capture, for bots and tests: nothing on screen is
//! read, and no permission is needed. Each frame carries the time it was made
//! ([`stamp`]).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::I420Buffer;
use yapp_client_core::call::{CaptureEnd, SharePicking, ShareSource, ShareSupport, ShareTarget};

use super::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, fit_within, stamp,
};

/// Shares a picture of moving grey bars, `size` big at `fps`, whatever is asked for.
/// It changes every frame, so the encoder always has something to send. Clones are the
/// same "window": resizing or closing one does it to all.
#[derive(Debug, Clone)]
pub struct TestPattern {
    /// Its size now; [`TestPattern::resize`] changes it.
    size: Arc<Mutex<FrameSize>>,
    fps: u32,
    /// The captures running, to end them with [`TestPattern::close`].
    running: Arc<Mutex<Vec<Running>>>,
    /// Painting threads still running, stopped or not.
    painting: Arc<AtomicUsize>,
}

#[derive(Debug)]
struct Running {
    stop: Arc<AtomicBool>,
    out: FrameOut,
}

impl TestPattern {
    pub fn new(size: FrameSize, fps: u32) -> Self {
        TestPattern {
            size: Arc::new(Mutex::new(size)),
            fps: fps.max(1),
            running: Arc::default(),
            painting: Arc::default(),
        }
    }

    /// Resize it, as a window is: captures running paint the new size from their next
    /// frame, scaled down to fit their share as a real capture's frames are.
    pub fn resize(&self, size: FrameSize) {
        *self.size.lock().unwrap_or_else(|p| p.into_inner()) = size;
    }

    /// How many of its painting threads still run: none once every capture of it has
    /// stopped (dropped or closed) and its thread has seen that.
    pub fn painting(&self) -> usize {
        self.painting.load(Ordering::SeqCst)
    }

    /// End every share of it as if the window shared had closed.
    pub fn close(&self) {
        let running = std::mem::take(&mut *self.lock());
        for capture in running {
            capture.stop.store(true, Ordering::SeqCst);
            capture.out.ended(CaptureEnd::SourceClosed);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Running>> {
        self.running.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Default for TestPattern {
    /// 720p at 30 frames a second.
    fn default() -> Self {
        TestPattern::new(
            FrameSize {
                width: 1280,
                height: 720,
            },
            30,
        )
    }
}

impl ScreenSource for TestPattern {
    /// Picked from the app's own list, like a capture on Windows.
    fn support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }

    fn sources(&self) -> Result<Vec<ShareSource>, CaptureError> {
        Ok(vec![ShareSource {
            target: ShareTarget::Screen(1),
            title: "Test pattern".into(),
        }])
    }

    fn open(
        &self,
        _: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(self.clone()))
    }
}

impl OpenSource for TestPattern {
    fn size(&self) -> FrameSize {
        *self.size.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Painted, not captured.
    fn shows_this_app(&self) -> bool {
        false
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut running = self.lock();
            running.retain(|r| !r.stop.load(Ordering::SeqCst));
            running.push(Running {
                stop: stop.clone(),
                out: out.clone(),
            });
        }
        let every = Duration::from_secs(1) / self.fps;
        let (until, size) = (stop.clone(), self.size.clone());
        let painting = Painting::new(self.painting.clone());
        std::thread::Builder::new()
            .name("yapp-test-pattern".into())
            .spawn(move || {
                let _painting = painting;
                let size =
                    || fit_within(*size.lock().unwrap_or_else(|p| p.into_inner()), out.size());
                paint(size, every, &until, |frame| out.frame(frame));
            })
            .map_err(|e| CaptureError::Failed(format!("couldn't start the pattern: {e}")))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

/// Counts a painting thread for as long as it lives (also if it panics).
pub(super) struct Painting(Arc<AtomicUsize>);

impl Painting {
    pub(super) fn new(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Painting(count)
    }
}

impl Drop for Painting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) struct StopOnDrop(pub(super) Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Paint frames of `size` (as it is at each frame) into `send` every `every` until
/// `stop`.
pub(super) fn paint(
    size: impl Fn() -> FrameSize,
    every: Duration,
    stop: &AtomicBool,
    send: impl Fn(I420Buffer),
) {
    at_pace(every, stop, |n| {
        let FrameSize { width, height } = size();
        let mut buffer = I420Buffer::new(width, height);
        let (stride_y, _, _) = buffer.strides();
        let (y, u, v) = buffer.data_mut();
        // One row of bars, shifted along each frame, copied down the picture.
        let shift = (n * 8) as usize;
        let row: Vec<u8> = (0..width as usize)
            .map(|x| (((x + shift) / 64 % 2) * 160 + 40) as u8)
            .collect();
        for line in y.chunks_mut(stride_y as usize) {
            let len = line.len().min(row.len());
            line[..len].copy_from_slice(&row[..len]);
        }
        u.fill(128);
        v.fill(128);
        stamp::paint(y, stride_y as usize, width, height, stamp::now());
        send(buffer);
    });
}

/// Does `each` every `every`, numbered from 0, until `stop`. One that takes longer isn't
/// made up for.
pub(super) fn at_pace(every: Duration, stop: &AtomicBool, mut each: impl FnMut(u64)) {
    let mut next = Instant::now();
    for n in 0u64.. {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        each(n);
        next += every;
        match next.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None => next = Instant::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_pattern_is_offered_as_one_screen_in_the_apps_own_picker() {
        let pattern = TestPattern::default();
        assert_eq!(pattern.support().picking, SharePicking::List);
        assert!(!pattern.support().system_audio);
        let sources = pattern.sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].target, ShareTarget::Screen(1));
        assert_eq!(sources[0].title, "Test pattern");
    }

    fn out(size: FrameSize) -> FrameOut {
        use livekit::webrtc::video_source::VideoResolution;
        use livekit::webrtc::video_source::native::NativeVideoSource;
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        FrameOut::new(NativeVideoSource::new(resolution, true), size, |_| {})
    }

    /// Whether `pattern`'s painters all stop within a second.
    fn stops_painting(pattern: &TestPattern) -> bool {
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            if pattern.painting() == 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    async fn a_pattern_paints_until_its_capture_is_dropped_or_its_window_closes() {
        let size = FrameSize {
            width: 64,
            height: 32,
        };
        let pattern = TestPattern::new(size, 30);
        assert_eq!(pattern.painting(), 0);
        let open = |p: &TestPattern| p.open(ShareTarget::Screen(1), true, &|| true).unwrap();

        let capture = open(&pattern).start(out(size)).unwrap();
        assert_eq!(pattern.painting(), 1);
        drop(capture);
        assert!(stops_painting(&pattern), "dropped: its thread ends");

        let _capture = open(&pattern).start(out(size)).unwrap();
        assert_eq!(pattern.painting(), 1);
        pattern.close();
        assert!(stops_painting(&pattern), "closed: its thread ends");
    }

    #[test]
    fn a_resized_pattern_opens_at_its_new_size() {
        let pattern = TestPattern::default();
        let small = FrameSize {
            width: 640,
            height: 480,
        };
        let shared = pattern.clone();
        pattern.resize(small);
        let open = shared.open(ShareTarget::Screen(1), true, &|| true).unwrap();
        assert_eq!(open.size(), small, "clones are the same window");
    }
}
