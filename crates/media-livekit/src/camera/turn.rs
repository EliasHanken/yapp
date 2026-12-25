//! One camera's time in a call or a preview, from being asked for until it's closed.
//!
//! Two things are kept apart: whether the camera is still wanted ([`Wanted`]), which ends
//! the moment someone turns it off, and whether it's closed (`CameraHold`), which the
//! system may take a while over. From the first moment on nothing of it is shown or sent;
//! until the second nobody is told it's off, and no other camera opens ([`Cameras`]). One
//! called off before any device was opened for it has no second to wait for.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use yapp_client_core::call::{CallError, CameraClosed, CameraHold, ChosenCamera};

use super::{CameraIn, called_off, camera_error, find};
use crate::capture::{CameraSource, Capture};

/// Whether a camera is still wanted. Clones share the answer: called off is for good.
#[derive(Debug, Clone, Default)]
pub(crate) struct Wanted {
    off: Arc<watch::Sender<bool>>,
}

impl Wanted {
    pub(crate) fn still(&self) -> bool {
        !*self.off.borrow()
    }

    pub(crate) fn call_off(&self) {
        self.off.send_replace(true);
    }

    /// Returns once it's called off.
    pub(crate) async fn called_off(&self) {
        // The sender is ours, so this only ever returns with a yes.
        let _ = self.off.subscribe().wait_for(|off| *off).await;
    }
}

/// A camera asked for. Clones are the same one.
#[derive(Debug, Clone, Default)]
pub(crate) struct Turn {
    pub(crate) wanted: Wanted,
    /// Kept by whatever may have the camera open.
    hold: CameraHold,
    /// The device being opened for it, or opened, once there is one.
    device: Arc<Mutex<Option<CameraClosed>>>,
}

impl Turn {
    /// One that keeps `hold` until its camera is closed.
    pub(crate) fn holding(hold: CameraHold) -> Self {
        Turn {
            hold,
            ..Turn::default()
        }
    }

    /// No longer wanted. Says when its device is closed; `None`: none was being opened, and
    /// none will be.
    pub(crate) fn call_off(&self) -> Option<CameraClosed> {
        // In this order: `Cameras::open` names the device first, then looks whether it's
        // still wanted, so one of the two sees the other.
        self.wanted.call_off();
        self.device().clone()
    }

    fn device(&self) -> MutexGuard<'_, Option<CameraClosed>> {
        self.device.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where this app's cameras are opened, for calls and previews alike: clones are the same.
/// One opens only once those before it are closed, as Windows refuses a camera to an app
/// that still has it.
#[derive(Debug, Clone)]
pub(crate) struct Cameras {
    pub(crate) source: Arc<dyn CameraSource>,
    /// The cameras opened so far that may still be open.
    open: Arc<Mutex<Vec<CameraClosed>>>,
}

/// The longest a camera waits for the one before it to close; it's then tried anyway.
/// With the longest an opening takes, less than the client waits for a camera.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

impl Cameras {
    pub(crate) fn new(source: Arc<dyn CameraSource>) -> Self {
        Cameras {
            source,
            open: Arc::default(),
        }
    }

    /// Open the camera `chosen` (`None`: the system's default) into `into`, in `turn`, and
    /// say which one it is.
    /// Returns as soon as it's called off; the camera then doesn't open, or closes as soon
    /// as it has, and `turn` is held until it's closed.
    pub(super) async fn open(
        &self,
        chosen: Option<ChosenCamera>,
        into: CameraIn,
        turn: &Turn,
    ) -> Result<(ChosenCamera, Capture), CallError> {
        let hold = turn.hold.within();
        *turn.device() = Some(hold.closed());
        let before = self.follow(hold.closed());
        let opening = async {
            let closing = async {
                for camera in before {
                    camera.wait().await;
                }
            };
            if tokio::time::timeout(CLOSE_WAIT, closing).await.is_err() {
                tracing::warn!("the last camera takes long to close: opening one anyway");
            }
            let (source, wanted) = (self.source.clone(), turn.wanted.clone());
            // Opening a camera waits for the device: not on an async worker.
            tokio::task::spawn_blocking(move || match wanted.still() {
                // By its id, so it's the one we say, though the default changes meanwhile.
                true => find(source.as_ref(), chosen.as_ref())
                    .and_then(|found| {
                        let capture = source.start(Some(&found.id), into, hold)?;
                        Ok((found, capture))
                    })
                    .map_err(camera_error),
                false => Err(called_off()),
            })
            .await
            .map_err(|e| CallError::Camera(format!("opening the camera stopped: {e}")))?
        };
        tokio::select! {
            biased;
            () = turn.wanted.called_off() => Err(called_off()),
            opened = opening => opened,
        }
    }

    /// Count one more camera, open until `closed`. Returns those before it still open.
    fn follow(&self, closed: CameraClosed) -> Vec<CameraClosed> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|camera| !camera.is_closed());
        let before = open.clone();
        open.push(closed);
        before
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    use yapp_client_core::call::CameraQuality;

    use super::*;
    use crate::camera::effects::Effects;
    use crate::camera::stage::Stage;
    use crate::camera::{FPS, Sending};
    use crate::capture::{CameraInfo, CameraPermission, CaptureError, Preview};

    /// A camera that opens once `opens` says so, and closes `closing` after it's let go
    /// of; it refuses to open while it's open, as on Windows.
    #[derive(Debug)]
    struct Slow {
        /// The system's default of [`Self::cameras`].
        default: &'static str,
        /// The ids it was asked to open.
        started: Arc<Mutex<Vec<Option<String>>>>,
        opens: Mutex<Option<mpsc::Receiver<()>>>,
        closing: Duration,
        open: Arc<AtomicUsize>,
        tried: Arc<AtomicUsize>,
    }

    impl Slow {
        fn new(closing: Duration) -> Self {
            Slow {
                default: "desk",
                started: Arc::default(),
                opens: Mutex::default(),
                closing,
                open: Arc::default(),
                tried: Arc::default(),
            }
        }
    }

    struct SlowlyClosed(Duration, Arc<AtomicUsize>, Option<CameraHold>);

    impl Drop for SlowlyClosed {
        fn drop(&mut self) {
            let (closing, open, hold) = (self.0, self.1.clone(), self.2.take());
            std::thread::spawn(move || {
                std::thread::sleep(closing);
                open.fetch_sub(1, Ordering::SeqCst);
                drop(hold);
            });
        }
    }

    impl CameraSource for Slow {
        fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
            let listed = ["lid", "desk"].map(|id| CameraInfo {
                id: id.into(),
                name: format!("The {id} camera"),
                is_default: id == self.default,
            });
            Ok(listed.into())
        }

        fn permission(&self) -> CameraPermission {
            CameraPermission::Granted
        }

        fn start(
            &self,
            camera: Option<&str>,
            _: CameraIn,
            hold: CameraHold,
        ) -> Result<Capture, CaptureError> {
            self.tried.fetch_add(1, Ordering::SeqCst);
            (self.started.lock().unwrap()).push(camera.map(str::to_owned));
            if self.open.fetch_add(1, Ordering::SeqCst) > 0 {
                self.open.fetch_sub(1, Ordering::SeqCst);
                return Err(CaptureError::Failed("in use".into()));
            }
            if let Some(opens) = self.opens.lock().unwrap().take() {
                let _ = opens.recv();
            }
            Ok(Capture::new(SlowlyClosed(
                self.closing,
                self.open.clone(),
                Some(hold),
            )))
        }
    }

    fn into(turn: &Turn) -> CameraIn {
        let size = Sending::of(CameraQuality::Standard).size();
        let stage = Stage::unsent(size, Preview::default(), Effects::none());
        stage.input(FPS, |_| {}).while_wanted(turn.wanted.clone())
    }

    #[tokio::test]
    async fn a_camera_waits_for_the_one_before_it_to_close() {
        let cameras = Cameras::new(Arc::new(Slow::new(Duration::from_millis(300))));
        let first = Turn::default();
        let up = cameras.open(None, into(&first), &first).await.unwrap();
        drop(up);
        // One called off while it waits doesn't hide the first from the next.
        let second = Turn::default();
        second.wanted.call_off();
        assert!(cameras.open(None, into(&second), &second).await.is_err());
        let third = Turn::default();
        let opened = cameras.open(None, into(&third), &third).await;
        assert!(opened.is_ok(), "{opened:?}");
    }

    /// Or a default that changes between would open one you didn't see.
    #[tokio::test]
    async fn the_systems_default_is_opened_by_name_and_said_to_be_that_one() {
        let slow = Slow::new(Duration::ZERO);
        let started = slow.started.clone();
        let cameras = Cameras::new(Arc::new(slow));
        let turn = Turn::default();
        let (camera, _up) = cameras.open(None, into(&turn), &turn).await.unwrap();
        assert_eq!(camera.id, "desk");
        assert_eq!(*started.lock().unwrap(), [Some("desk".to_owned())]);
    }

    #[tokio::test]
    async fn a_camera_that_wont_close_is_waited_for_no_longer_than_the_limit() {
        tokio::time::pause();
        let cameras = Cameras::new(Arc::new(Slow::new(Duration::ZERO)));
        let stuck = Turn::default();
        cameras.follow(stuck.hold.closed());
        let next = Turn::default();
        let since = tokio::time::Instant::now();
        assert!(cameras.open(None, into(&next), &next).await.is_ok());
        assert!(since.elapsed() >= CLOSE_WAIT);
    }

    #[tokio::test]
    async fn calling_a_camera_off_answers_at_once_and_its_hold_lasts_until_its_closed() {
        let (open_it, opens) = mpsc::channel();
        let slow = Slow {
            opens: Mutex::new(Some(opens)),
            ..Slow::new(Duration::ZERO)
        };
        let (open, tried) = (slow.open.clone(), slow.tried.clone());
        let cameras = Cameras::new(Arc::new(slow));
        let turn = Turn::default();
        let (into, closed) = (into(&turn), turn.hold.closed());
        let opening =
            yapp_client_core::spawning::spawn(async move { cameras.open(None, into, &turn).await });
        while tried.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        opening.abort();
        let _ = opening.await;
        assert!(!closed.is_closed(), "it may still open");
        open_it.send(()).unwrap();
        let asked = Instant::now();
        closed.wait().await;
        assert!(asked.elapsed() < Duration::from_secs(5));
        assert_eq!(open.load(Ordering::SeqCst), 0, "opened late, and closed");
    }

    #[tokio::test]
    async fn one_called_off_while_its_device_opens_is_off_once_that_is_closed() {
        let (open_it, opens) = mpsc::channel();
        let slow = Slow {
            opens: Mutex::new(Some(opens)),
            ..Slow::new(Duration::ZERO)
        };
        let (open, tried) = (slow.open.clone(), slow.tried.clone());
        let cameras = Cameras::new(Arc::new(slow));
        let turn = Turn::default();
        let (into, opened) = (into(&turn), turn.clone());
        let opening =
            yapp_client_core::spawning::spawn(
                async move { cameras.open(None, into, &opened).await },
            );
        while tried.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let closed = turn.call_off().expect("a device is being opened");
        assert!(opening.await.unwrap().is_err());
        assert!(!closed.is_closed(), "it may still open");
        open_it.send(()).unwrap();
        closed.wait().await;
        assert_eq!(open.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_camera_no_longer_wanted_is_never_opened() {
        let slow = Slow::new(Duration::ZERO);
        let tried = slow.tried.clone();
        let cameras = Cameras::new(Arc::new(slow));
        let turn = Turn::default();
        turn.wanted.call_off();
        assert!(cameras.open(None, into(&turn), &turn).await.is_err());
        assert_eq!(tried.load(Ordering::SeqCst), 0);
        let turn = Turn::default();
        assert!(cameras.open(None, into(&turn), &turn).await.is_ok());
        assert_eq!(tried.load(Ordering::SeqCst), 1);
    }
}
