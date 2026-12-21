//! Where a camera's frames come from (camera plan, "Capture"): one small interface,
//! [`CameraSource`], beside [`super::ScreenSource`], with one implementation per OS
//! (slices 4a, 4b, 9) and a generated one, [`TestCamera`], for bots, tests and walking
//! the app without hardware.
//!
//! A camera never sends to the track itself: it gets a [`CameraIn`], a handle that only
//! takes frames in, and the track's source stays with the stage behind it
//! (`crate::camera::stage`, the plan's "one door"). Listing cameras never opens one,
//! and nothing here asks the OS for a permission: asking is the app's, from the
//! person's click.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use yapp_client_core::call::CaptureEnd;

use super::pattern::{Painting, StopOnDrop, paint};
use super::{Capture, CaptureError, FrameSize};
pub use crate::camera::CameraIn;

/// A camera there is to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    /// The system's own id for it, kept between runs where the system keeps it.
    pub id: String,
    /// Its name, for the person.
    pub name: String,
    /// The one the system uses when nothing is picked.
    pub is_default: bool,
}

/// Whether this app may use the camera, as the OS says without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraPermission {
    Granted,
    /// Not asked yet: the first open asks (macOS), from the person's click only.
    NotAsked,
    /// Refused, in the system's settings.
    Denied,
}

/// Opens cameras.
pub trait CameraSource: Send + Sync + fmt::Debug {
    /// The cameras there are now. Never opens one or asks for a permission; may block
    /// (call it off the async workers).
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError>;

    /// Whether the app may use a camera, without asking.
    fn permission(&self) -> CameraPermission;

    /// Open `camera` (`None`: the system's default) at about [`CameraIn::size`] and
    /// [`CameraIn::fps`], never scaled up, and send its frames into `into` until the
    /// [`Capture`] is dropped. If it stops by itself (unplugged), say so with
    /// [`CameraIn::ended`]. May block.
    fn start(&self, camera: Option<&str>, into: CameraIn) -> Result<Capture, CaptureError>;
}

/// A camera that paints moving grey bars with the time stamped in
/// ([`super::stamp`]), at the size and rate asked for: no device, no permission. Clones
/// are the same camera: unplugging one unplugs all.
#[derive(Debug, Clone, Default)]
pub struct TestCamera {
    /// The captures running, to end them with [`TestCamera::unplug`].
    running: Arc<Mutex<Vec<Running>>>,
    /// Painting threads still running, stopped or not.
    painting: Arc<AtomicUsize>,
}

#[derive(Debug)]
struct Running {
    stop: Arc<AtomicBool>,
    into: CameraIn,
}

/// The test camera's id and name.
pub const TEST_CAMERA: &str = "Test camera";

impl TestCamera {
    /// How many of its painting threads still run: none once every capture of it has
    /// stopped and its thread has seen that.
    pub fn painting(&self) -> usize {
        self.painting.load(Ordering::SeqCst)
    }

    /// End every capture of it, as if it had been unplugged.
    pub fn unplug(&self) {
        let running = std::mem::take(&mut *self.lock());
        for capture in running {
            capture.stop.store(true, Ordering::SeqCst);
            capture.into.ended(CaptureEnd::SourceClosed);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Running>> {
        self.running.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl CameraSource for TestCamera {
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
        Ok(vec![CameraInfo {
            id: TEST_CAMERA.into(),
            name: TEST_CAMERA.into(),
            is_default: true,
        }])
    }

    fn permission(&self) -> CameraPermission {
        CameraPermission::Granted
    }

    fn start(&self, camera: Option<&str>, into: CameraIn) -> Result<Capture, CaptureError> {
        if camera.is_some_and(|id| id != TEST_CAMERA) {
            return Err(CaptureError::NotFound);
        }
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut running = self.lock();
            running.retain(|r| !r.stop.load(Ordering::SeqCst));
            running.push(Running {
                stop: stop.clone(),
                into: into.clone(),
            });
        }
        let every = Duration::from_secs(1) / into.fps().max(1);
        let until = stop.clone();
        let painting = Painting::new(self.painting.clone());
        std::thread::Builder::new()
            .name("yapp-test-camera".into())
            .spawn(move || {
                let _painting = painting;
                let size: FrameSize = into.size();
                paint(|| size, every, &until, |frame| into.frame(frame));
            })
            .map_err(|e| CaptureError::Failed(format!("couldn't start the test camera: {e}")))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::camera::stage::Stage;
    use crate::capture::Preview;

    fn stops_painting(camera: &TestCamera) -> bool {
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            if camera.painting() == 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn the_test_camera_is_listed_as_the_default_and_needs_no_permission() {
        let camera = TestCamera::default();
        let listed = camera.cameras().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].is_default);
        assert_eq!(camera.permission(), CameraPermission::Granted);
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    async fn the_test_camera_paints_until_dropped_or_unplugged() {
        let size = FrameSize {
            width: 64,
            height: 36,
        };
        let (stage, _track) = Stage::new(size, Preview::default());
        let ended = Arc::new(Mutex::new(Vec::new()));
        let heard = ended.clone();
        let into = stage.input(30, move |why| heard.lock().unwrap().push(why));
        let camera = TestCamera::default();
        assert_eq!(
            camera.start(Some("a real one"), into.clone()).err(),
            Some(CaptureError::NotFound)
        );
        let capture = camera.start(None, into.clone()).unwrap();
        assert_eq!(camera.painting(), 1);
        drop(capture);
        assert!(stops_painting(&camera), "dropped: its thread ends");

        let _capture = camera.start(None, into).unwrap();
        camera.unplug();
        assert!(stops_painting(&camera), "unplugged: its thread ends");
        assert_eq!(*ended.lock().unwrap(), [CaptureEnd::SourceClosed]);
    }
}
