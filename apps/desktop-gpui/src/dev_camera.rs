//! The test camera, for dev builds only (camera slice 6): with `YAPP_TEST_CAMERA` set,
//! the app's camera is media-livekit's generated [`TestCamera`] (moving grey bars, the
//! time stamped in) instead of this machine's cameras, so the app can be walked without
//! opening a device or asking for a permission. Release builds don't read it.
//!
//! - `YAPP_TEST_CAMERA=1`: it works.
//! - `YAPP_TEST_CAMERA=unplug`: it works, and is unplugged [`UNPLUG_AFTER`] after it
//!   opens.
//! - `YAPP_TEST_CAMERA=denied`: the system refuses the camera (no permission).
//! - `YAPP_TEST_CAMERA=in-use`: another app has it.
//! - `YAPP_TEST_CAMERA=none`: there is none.
//! - `YAPP_TEST_CAMERA=slow`: it works, and takes [`CLOSES_AFTER`] to close.

use std::sync::LazyLock;
use std::time::Duration;

use yapp_client_core::call::CameraHold;
use yapp_media_livekit::capture::{
    CameraIn, CameraInfo, CameraPermission, CameraSource, Capture, CaptureError, TestCamera,
};

/// The variable that turns the test camera on.
pub(crate) const VAR: &str = "YAPP_TEST_CAMERA";

/// How long the `unplug` test camera runs before it's unplugged.
pub(crate) const UNPLUG_AFTER: Duration = Duration::from_secs(10);

/// How long the `slow` test camera takes to close.
pub(crate) const CLOSES_AFTER: Duration = Duration::from_secs(4);

/// How the test camera behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Works,
    Unplugs,
    Denied,
    InUse,
    Missing,
    ClosesSlowly,
}

/// The test camera `value` (of [`VAR`]) asks for: `None` for this machine's cameras.
pub(crate) fn mode(value: Option<&str>) -> Result<Option<Mode>, String> {
    match value.map(str::trim) {
        None | Some("" | "0") => Ok(None),
        Some("1") => Ok(Some(Mode::Works)),
        Some("unplug") => Ok(Some(Mode::Unplugs)),
        Some("denied") => Ok(Some(Mode::Denied)),
        Some("in-use") => Ok(Some(Mode::InUse)),
        Some("none") => Ok(Some(Mode::Missing)),
        Some("slow") => Ok(Some(Mode::ClosesSlowly)),
        Some(other) => Err(format!(
            "{VAR}={other:?}: use 1, unplug, denied, in-use, none or slow (or leave it unset)"
        )),
    }
}

/// Whether the app runs with the test camera.
pub(crate) fn wanted() -> bool {
    static WANTED: LazyLock<bool> =
        LazyLock::new(|| matches!(mode(std::env::var(VAR).ok().as_deref()), Ok(Some(_))));
    *WANTED
}

/// The test camera, behaving as its [`Mode`] says.
#[derive(Debug)]
pub(crate) struct DevCamera {
    camera: TestCamera,
    mode: Mode,
}

impl DevCamera {
    pub(crate) fn new(mode: Mode) -> Self {
        DevCamera {
            camera: TestCamera::default(),
            mode,
        }
    }
}

impl CameraSource for DevCamera {
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
        match self.mode {
            Mode::Missing => Ok(Vec::new()),
            _ => self.camera.cameras(),
        }
    }

    fn permission(&self) -> CameraPermission {
        match self.mode {
            Mode::Denied => CameraPermission::Denied,
            _ => self.camera.permission(),
        }
    }

    fn start(
        &self,
        camera: Option<&str>,
        into: CameraIn,
        hold: CameraHold,
    ) -> Result<Capture, CaptureError> {
        match self.mode {
            Mode::Denied => return Err(CaptureError::NotPermitted),
            Mode::InUse => {
                return Err(CaptureError::Failed(
                    "the camera is in use by another app".into(),
                ));
            }
            Mode::Missing => return Err(CaptureError::NotFound),
            Mode::Works | Mode::Unplugs | Mode::ClosesSlowly => {}
        }
        let capture = self.camera.start(camera, into, hold.clone())?;
        if self.mode == Mode::ClosesSlowly {
            return Ok(Capture::new((capture, ClosesSlowly(Some(hold)))));
        }
        if self.mode == Mode::Unplugs {
            let camera = self.camera.clone();
            std::thread::Builder::new()
                .name("yapp-test-camera-unplug".into())
                .spawn(move || {
                    std::thread::sleep(UNPLUG_AFTER);
                    camera.unplug();
                })
                .map_err(|e| CaptureError::Failed(format!("couldn't time the unplug: {e}")))?;
        }
        Ok(capture)
    }
}

/// Keeps the camera from counting as closed for [`CLOSES_AFTER`] once it's let go of.
struct ClosesSlowly(Option<CameraHold>);

impl Drop for ClosesSlowly {
    fn drop(&mut self) {
        let hold = self.0.take();
        std::thread::spawn(move || {
            std::thread::sleep(CLOSES_AFTER);
            drop(hold);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_camera_is_on_only_when_asked_for() {
        assert_eq!(mode(None), Ok(None));
        assert_eq!(mode(Some("")), Ok(None));
        assert_eq!(mode(Some("0")), Ok(None));
        assert_eq!(mode(Some("1")), Ok(Some(Mode::Works)));
        assert_eq!(mode(Some("unplug")), Ok(Some(Mode::Unplugs)));
        assert_eq!(mode(Some("denied")), Ok(Some(Mode::Denied)));
        assert_eq!(mode(Some("in-use")), Ok(Some(Mode::InUse)));
        assert_eq!(mode(Some("none")), Ok(Some(Mode::Missing)));
        assert_eq!(mode(Some("slow")), Ok(Some(Mode::ClosesSlowly)));
        let unknown = mode(Some("yes please")).expect_err("not a mode");
        assert!(
            unknown.contains(VAR) && unknown.contains("unplug"),
            "{unknown}"
        );
    }

    #[test]
    fn a_refusing_test_camera_says_so_as_a_real_one_would() {
        assert_eq!(
            DevCamera::new(Mode::Denied).permission(),
            CameraPermission::Denied
        );
        assert_eq!(
            DevCamera::new(Mode::Works).permission(),
            CameraPermission::Granted
        );
    }
}
