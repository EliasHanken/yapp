//! Generated frames in place of a capture, for bots and tests: nothing on screen is
//! read, and no permission is needed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::I420Buffer;
use yapp_client_core::call::{ShareEnd, SharePicking, ShareSource, ShareSupport, ShareTarget};

use super::{Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource};

/// Shares a picture of moving grey bars, `size` big at `fps`, whatever is asked for.
/// It changes every frame, so the encoder always has something to send.
#[derive(Debug, Clone)]
pub struct TestPattern {
    size: FrameSize,
    fps: u32,
    /// The captures running, to end them with [`TestPattern::close`].
    running: Arc<Mutex<Vec<Running>>>,
}

#[derive(Debug)]
struct Running {
    stop: Arc<AtomicBool>,
    out: FrameOut,
}

impl TestPattern {
    pub fn new(size: FrameSize, fps: u32) -> Self {
        TestPattern {
            size,
            fps: fps.max(1),
            running: Arc::default(),
        }
    }

    /// End every share of it as if the window shared had closed.
    pub fn close(&self) {
        let running = std::mem::take(&mut *self.lock());
        for capture in running {
            capture.stop.store(true, Ordering::SeqCst);
            capture.out.ended(ShareEnd::SourceClosed);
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
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(self.clone()))
    }
}

impl OpenSource for TestPattern {
    fn size(&self) -> FrameSize {
        self.size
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
        let painting = stop.clone();
        std::thread::Builder::new()
            .name("yapp-test-pattern".into())
            .spawn(move || paint(&out, every, &painting))
            .map_err(|e| CaptureError::Failed(format!("couldn't start the pattern: {e}")))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Paint frames into `out` every `every` until `stop`.
fn paint(out: &FrameOut, every: Duration, stop: &AtomicBool) {
    let FrameSize { width, height } = out.size();
    let mut next = Instant::now();
    for n in 0u64.. {
        if stop.load(Ordering::SeqCst) {
            return;
        }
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
        out.frame(buffer);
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
}
