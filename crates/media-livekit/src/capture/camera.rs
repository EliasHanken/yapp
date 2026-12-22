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

use yapp_client_core::call::{CameraHold, CaptureEnd};

use super::pattern::{Painting, StopOnDrop, paint};
use super::{Capture, CaptureError, FrameSize, fit_within};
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
    /// Not asked yet: [`CameraSource::ask`] does (macOS), from the person's click only.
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

    /// Ask the person for the camera, if the OS hasn't asked yet, and say what they
    /// answered; otherwise the same as [`CameraSource::permission`]. Only ever from the
    /// person's own click (Turn on camera, Start preview): never at start-up, from a
    /// settings page or in a test. May block until they answer (call it off the async
    /// workers).
    fn ask(&self) -> CameraPermission {
        self.permission()
    }

    /// Open `camera` (`None`: the system's default) at about [`CameraIn::size`] and
    /// [`CameraIn::fps`], never scaled up, and send its frames into `into` until the
    /// [`Capture`] is dropped. If it stops by itself (unplugged), say so with
    /// [`CameraIn::ended`]. May block, but never asks the person: not allowed yet is
    /// [`CaptureError::NotPermitted`], as a no is.
    ///
    /// `hold` is kept until the camera is closed, whichever way it ends and also when it
    /// never sent anything: until then the app says it's turning off, not that it's off.
    /// Called off on its way ([`CameraIn::wanted`]), it gives up at its next step
    /// ([`CaptureError::Cancelled`]).
    fn start(
        &self,
        camera: Option<&str>,
        into: CameraIn,
        hold: CameraHold,
    ) -> Result<Capture, CaptureError>;
}

/// Said when a camera can't be had because another app has it.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) const IN_USE: &str = "another app is using that camera";

/// One way a camera can send pictures, as the OS lists it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) struct CameraFormat {
    pub(crate) size: FrameSize,
    /// The frame rates it runs at, each `(slowest, fastest)` in frames a second.
    pub(crate) rates: Vec<(f64, f64)>,
    /// NV12 as it comes off the camera, so nothing converts it.
    pub(crate) nv12: bool,
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
impl CameraFormat {
    fn fastest(&self) -> f64 {
        self.rates.iter().map(|&(_, max)| max).fold(0.0, f64::max)
    }
}

/// What to open a camera at.
#[derive(Debug, Clone, PartialEq)]
// Windows sets a format whole, by its index.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct FormatChoice {
    /// Which of the formats listed.
    pub(crate) format: usize,
    /// The size to have its pictures delivered at: the format's own, or scaled down to
    /// fit what was asked for where every format is bigger. Never scaled up.
    pub(crate) size: FrameSize,
    /// The frame rate to set, if one of its rates can be set to.
    pub(crate) rate: Option<FrameRate>,
}

/// A frame rate a camera's format can be set to.
#[derive(Debug, Clone, Copy, PartialEq)]
// Windows sets a format whole, by its index.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum FrameRate {
    /// Exactly this many frames a second, inside one of its ranges.
    Exactly(u32),
    /// The fastest of this range (all of them are slower than asked for).
    FastestOf(usize),
    /// The slowest of this range (all of them are faster than asked for).
    SlowestOf(usize),
}

/// A camera at 29.97 frames a second counts as running at 30.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) const RATE_SLACK: f64 = 0.5;

/// Which of a camera's `formats` to open, for pictures up to `want` at `fps` (camera
/// plan, "Format"): the biggest that fits, preferring one that keeps up with `fps`
/// (motion matters more than pixels in a call), then NV12, then the faster. Where
/// none fits, the smallest, delivered scaled down. `None` if there are none.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) fn choose_format(
    formats: &[CameraFormat],
    want: FrameSize,
    fps: u32,
) -> Option<FormatChoice> {
    let keeps_up = |f: &CameraFormat| f.fastest() + RATE_SLACK >= f64::from(fps);
    let area = |f: &CameraFormat| u64::from(f.size.width) * u64::from(f.size.height);
    let fits = |f: &CameraFormat| f.size.width <= want.width && f.size.height <= want.height;
    let usable = |f: &&CameraFormat| f.size.width > 0 && f.size.height > 0;
    let best = formats
        .iter()
        .enumerate()
        .filter(|(_, f)| usable(f) && fits(f))
        .max_by(|(_, a), (_, b)| {
            (keeps_up(a), area(a), a.nv12)
                .cmp(&(keeps_up(b), area(b), b.nv12))
                .then(a.fastest().total_cmp(&b.fastest()))
        })
        .or_else(|| {
            // Every picture is bigger than wanted: the smallest, scaled down.
            formats
                .iter()
                .enumerate()
                .filter(|(_, f)| usable(f))
                .min_by(|(_, a), (_, b)| {
                    (area(a), !keeps_up(a), !a.nv12).cmp(&(area(b), !keeps_up(b), !b.nv12))
                })
        });
    best.map(|(i, f)| FormatChoice {
        format: i,
        size: fit_within(f.size, want),
        rate: frame_rate(&f.rates, fps),
    })
}

/// Which frame rate of a format's `rates` to set, for `fps`.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) fn frame_rate(rates: &[(f64, f64)], fps: u32) -> Option<FrameRate> {
    // A tiny slack for rates listed as 29.999…; never more, or the camera refuses it.
    const EXACT: f64 = 1e-3;
    let fps_f = f64::from(fps);
    if rates
        .iter()
        .any(|&(min, max)| min - EXACT <= fps_f && fps_f <= max + EXACT)
    {
        return Some(FrameRate::Exactly(fps));
    }
    let slower = rates
        .iter()
        .enumerate()
        .filter(|(_, (_, max))| *max < fps_f)
        .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1));
    if let Some((i, _)) = slower {
        return Some(FrameRate::FastestOf(i));
    }
    rates
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.0.total_cmp(&b.0))
        .map(|(i, _)| FrameRate::SlowestOf(i))
}

/// The cameras `found` (`(id, name)`, in the system's order) as the app lists them:
/// each once, the one with id `default` marked as the default, or the first if that
/// one isn't among them.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub(crate) fn listed(
    found: impl IntoIterator<Item = (String, String)>,
    default: Option<&str>,
) -> Vec<CameraInfo> {
    let mut cameras: Vec<CameraInfo> = Vec::new();
    for (id, name) in found {
        if cameras.iter().all(|c| c.id != id) {
            cameras.push(CameraInfo {
                is_default: default == Some(id.as_str()),
                id,
                name,
            });
        }
    }
    if !cameras.iter().any(|c| c.is_default)
        && let Some(first) = cameras.first_mut()
    {
        first.is_default = true;
    }
    cameras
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

    fn start(
        &self,
        camera: Option<&str>,
        into: CameraIn,
        hold: CameraHold,
    ) -> Result<Capture, CaptureError> {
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
                let _held = (painting, hold);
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
    use crate::camera::effects::Effects;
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

    const HD: FrameSize = FrameSize {
        width: 1280,
        height: 720,
    };

    fn format(width: u32, height: u32, fps: f64, nv12: bool) -> CameraFormat {
        CameraFormat {
            size: FrameSize { width, height },
            rates: vec![(1.0, fps)],
            nv12,
        }
    }

    #[test]
    fn a_camera_opens_at_720p30_in_nv12_when_it_offers_that() {
        let formats = [
            format(640, 480, 30.0, true),
            format(1280, 720, 30.0, false),
            format(1280, 720, 30.0, true),
            format(1920, 1080, 30.0, true),
        ];
        let choice = choose_format(&formats, HD, 30).unwrap();
        assert_eq!(choice.format, 2);
        assert_eq!(choice.size, HD);
        assert_eq!(choice.rate, Some(FrameRate::Exactly(30)));
    }

    #[test]
    fn keeping_up_with_the_frame_rate_beats_size_and_29_97_counts_as_30() {
        // A USB camera: 720p only at 10 fps uncompressed, 30 in MJPG (no NV12 at all).
        let formats = [
            format(1280, 720, 10.0, false),
            format(640, 360, 29.97, false),
            format(1280, 720, 29.97, false),
        ];
        assert_eq!(choose_format(&formats, HD, 30).unwrap().format, 2);
        // Nothing keeps up: the biggest that fits.
        let slow = [format(640, 480, 15.0, true), format(1280, 720, 10.0, true)];
        assert_eq!(choose_format(&slow, HD, 30).unwrap().format, 1);
    }

    #[test]
    fn a_camera_with_only_bigger_pictures_sends_its_smallest_scaled_down_never_up() {
        let formats = [
            format(3840, 2160, 30.0, true),
            format(1920, 1080, 30.0, true),
        ];
        let choice = choose_format(&formats, HD, 30).unwrap();
        assert_eq!(choice.format, 1);
        assert_eq!(choice.size, HD, "1080p scaled down to fit");
        let small = [format(320, 240, 30.0, true)];
        assert_eq!(
            choose_format(&small, HD, 30).unwrap().size,
            FrameSize {
                width: 320,
                height: 240
            },
            "never up"
        );
        assert_eq!(choose_format(&[], HD, 30), None, "a camera listing nothing");
    }

    #[test]
    fn the_frame_rate_set_is_always_one_the_format_has() {
        assert_eq!(frame_rate(&[(1.0, 30.0)], 30), Some(FrameRate::Exactly(30)));
        // 30 isn't inside 1–29.97: setting it would be refused, so its fastest.
        assert_eq!(
            frame_rate(&[(1.0, 15.0), (1.0, 29.97)], 30),
            Some(FrameRate::FastestOf(1))
        );
        // A virtual camera at a fixed 60.
        assert_eq!(
            frame_rate(&[(60.0, 60.0)], 30),
            Some(FrameRate::SlowestOf(0))
        );
        assert_eq!(
            frame_rate(&[(60.0, 60.0), (5.0, 30.0)], 30),
            Some(FrameRate::Exactly(30))
        );
        assert_eq!(frame_rate(&[], 30), None, "nothing listed: leave it be");
    }

    #[test]
    fn cameras_are_listed_once_each_with_the_systems_default_marked() {
        let found = || {
            [("a", "FaceTime HD"), ("b", "USB"), ("a", "FaceTime HD")]
                .map(|(id, name)| (id.to_string(), name.to_string()))
        };
        let listed_now = listed(found(), Some("b"));
        let ids: Vec<_> = listed_now
            .iter()
            .map(|c| (c.id.as_str(), c.is_default))
            .collect();
        assert_eq!(ids, [("a", false), ("b", true)]);
        let unknown_default = listed(found(), Some("gone"));
        assert!(unknown_default[0].is_default && !unknown_default[1].is_default);
        assert!(listed(Vec::new(), None).is_empty());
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
        let (stage, _track) = Stage::new(size, Preview::default(), Effects::none());
        let ended = Arc::new(Mutex::new(Vec::new()));
        let heard = ended.clone();
        let into = stage.input(30, move |why| heard.lock().unwrap().push(why));
        let camera = TestCamera::default();
        assert_eq!(
            camera
                .start(Some("a real one"), into.clone(), CameraHold::new())
                .err(),
            Some(CaptureError::NotFound)
        );
        let capture = camera.start(None, into.clone(), CameraHold::new()).unwrap();
        assert_eq!(camera.painting(), 1);
        drop(capture);
        assert!(stops_painting(&camera), "dropped: its thread ends");

        let _capture = camera.start(None, into, CameraHold::new()).unwrap();
        camera.unplug();
        assert!(stops_painting(&camera), "unplugged: its thread ends");
        assert_eq!(*ended.lock().unwrap(), [CaptureEnd::SourceClosed]);
    }
}
