//! Your camera in a LiveKit call (camera plan slice 3): opened from a
//! [`crate::capture::CameraSource`], its frames through the [`stage`] (the one door to
//! the track), published as a `camera` track ([`CameraSender`]). Others' cameras are
//! received as their shares are (`crate::share::watch`), at the size they're drawn.
//!
//! **How it's sent.** 1280×720 at 30 frames a second, H.264 as shares are (hardware on
//! macOS), in three simulcast layers so each watcher gets the one that fits the tile it
//! draws: 320×180 at 15 fps and 160 kbit/s, 640×360 at 20 fps and 450 kbit/s, and the
//! full picture at 30 fps and 1.7 Mbit/s. Set here rather than left to the SDK, whose
//! pick for a 1280-wide frame is its 1080p preset at 3 Mbit/s (the spike's finding,
//! docs/research/camera-effects.md). Under pressure a camera keeps its frame rate and
//! gives up resolution, the opposite of a share. With dynacast on (`crate::call`), a
//! layer nobody receives isn't encoded. Data saver sends the two smaller layers only.
//!
//! **Shown to you alone** first ([`own_view`]): the same stage without a track.

pub(crate) mod effects;
mod own_view;
pub(crate) mod stage;
mod turn;

use std::sync::{Arc, Mutex, PoisonError};

use livekit::options::{TrackPublishOptions, VideoPreset};
use livekit::prelude::*;
use livekit::webrtc::rtp_parameters::DegradationPreference;
use tokio::sync::oneshot;
use yapp_client_core::call::{
    CallError, CallEvent, CallEvents, Camera, CameraClosed, CameraLook, CameraQuality, CameraSetup,
    CaptureEnd, ChosenCamera,
};

use crate::awake::DisplayAwake;
use crate::capture::{
    CameraInfo, CameraPermission, CameraSource, Capture, CaptureError, FrameSize, Preview,
};
use crate::sent::Sent;
use effects::{Effects, Finders, Looks};
pub(crate) use own_view::own_view;
pub use stage::CameraIn;
use stage::Stage;
use turn::Turn;
pub(crate) use turn::{Cameras, Wanted};

/// Frames a second asked of the camera, and the most sent.
pub(crate) const FPS: u32 = 30;

/// The layers a camera goes out in, smallest first.
pub(crate) static LAYERS: [VideoPreset; 3] = [
    VideoPreset::new(320, 180, 160_000, 15.0),
    VideoPreset::new(640, 360, 450_000, 20.0),
    VideoPreset::new(1280, 720, 1_700_000, FPS as f64),
];

/// How a camera is opened and sent: at the top one of these layers, with those below it.
#[derive(Clone, Copy)]
pub(crate) struct Sending {
    top: &'static VideoPreset,
    lower: &'static [VideoPreset],
}

impl Sending {
    /// Data saver leaves the biggest layer out, and opens the camera at what is left.
    pub(crate) fn of(quality: CameraQuality) -> Self {
        let top = match quality {
            CameraQuality::Standard => 2,
            CameraQuality::DataSaver => 1,
        };
        Sending {
            top: &LAYERS[top],
            lower: &LAYERS[..top],
        }
    }

    /// The picture the camera is opened at.
    pub(crate) fn size(self) -> FrameSize {
        FrameSize {
            width: self.top.width,
            height: self.top.height,
        }
    }
}

/// Your camera in one call: at most one at a time.
pub(crate) struct CameraSender {
    cameras: Cameras,
    events: CallEvents,
    /// Held while starting or stopping, so those run one at a time and in order.
    now: Arc<tokio::sync::Mutex<Option<Published>>>,
    /// The camera asked for last, until it's turned off.
    turn: Mutex<Turn>,
    /// The camera's track, as it's in the room.
    pub(crate) sent: Sent,
    /// Where your camera is drawn for you, for each camera in this call.
    pub(crate) preview: Preview,
    /// The effect on each camera in this call: strong blur until set.
    looks: Looks,
    /// What finds the person in the picture.
    finders: Finders,
}

/// A camera that is up.
struct Published {
    wanted: Wanted,
    /// Dropping it closes the camera.
    _capture: Capture,
    /// Or the screen would lock while you only talk, and the lock turns the camera off.
    _display: DisplayAwake,
}

impl CameraSender {
    pub(crate) fn new(cameras: Cameras, events: CallEvents) -> Self {
        CameraSender {
            cameras,
            events,
            now: Arc::default(),
            turn: Mutex::default(),
            sent: Sent::new(TrackSource::Camera),
            preview: Preview::default(),
            looks: Looks::default(),
            finders: effects::finders(),
        }
    }

    /// The effect on your camera, from its next frame and for cameras turned on later.
    pub(crate) fn set_look(&self, look: CameraLook) {
        self.looks.set(look);
    }

    /// Open the camera and publish it into `room`, unless it's up already. Runs to the
    /// end even if the caller stops waiting, so a stop that follows finds it finished.
    pub(crate) fn start(
        &self,
        room: Arc<Room>,
        setup: CameraSetup,
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let turn = self.turn().clone();
        let wanted = turn.wanted.clone();
        let (now, sent) = (self.now.clone(), self.sent.clone());
        let opening = Opening {
            cameras: self.cameras.clone(),
            setup,
            events: self.events.clone(),
            preview: self.preview.clone(),
            looks: self.looks.clone(),
            finders: self.finders.clone(),
            turn,
        };
        let starting = yapp_client_core::spawning::spawn(async move {
            let mut now = now.lock().await;
            take_down(&mut now, &room, &sent).await;
            if now.is_some() {
                return Ok(());
            }
            if !wanted.still() {
                return Err(called_off());
            }
            *now = Some(opening.publish(&room, &sent).await?);
            // Turned off, or the call closed, while this started.
            take_down(&mut now, &room, &sent).await;
            match now.is_some() {
                true => Ok(()),
                false => Err(called_off()),
            }
        });
        async move {
            starting
                .await
                .map_err(|e| CallError::Camera(format!("starting the camera stopped: {e}")))?
        }
    }

    /// Turn the camera off, if there is one or one is starting: from now on none of its
    /// pictures is sent. Done once its device is closed, so at once if none was opened yet;
    /// it's taken out of the room meanwhile, which may wait for a reconnect.
    pub(crate) fn stop(&self, room: Arc<Room>) -> impl Future<Output = ()> + Send + 'static {
        // Before waiting for the lock, which a camera still starting holds: it sees from
        // this that it was called off, and gives up.
        let device = self.call_off();
        let (now, sent) = (self.now.clone(), self.sent.clone());
        // Detached: it runs to its end whoever waits.
        drop(yapp_client_core::spawning::spawn(async move {
            take_down(&mut *now.lock().await, &room, &sent).await;
        }));
        async move {
            if let Some(closed) = device {
                closed.wait().await;
            }
        }
    }

    /// Close the camera at once, without telling the room (it is closing).
    pub(crate) fn drop_camera(&self) {
        self.call_off();
        if let Ok(mut now) = self.now.try_lock() {
            now.take();
        }
    }

    /// Whatever was asked for until now is no longer wanted. Says when its device is
    /// closed, if one was opened.
    fn call_off(&self) -> Option<CameraClosed> {
        std::mem::take(&mut *self.turn()).call_off()
    }

    fn turn(&self) -> std::sync::MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Close the camera that is up and take it out of `room`, if it's no longer wanted.
async fn take_down(now: &mut Option<Published>, room: &Room, sent: &Sent) {
    if now.as_ref().is_some_and(|up| !up.wanted.still()) {
        now.take();
        sent.unpublish(room).await;
    }
}

/// A camera on its way into a call.
struct Opening {
    cameras: Cameras,
    setup: CameraSetup,
    events: CallEvents,
    preview: Preview,
    looks: Looks,
    finders: Finders,
    turn: Turn,
}

impl Opening {
    /// Publish a camera track fed by a new stage, then open the camera into that stage.
    /// Called off meanwhile, the track is out of the room again at once, however long the
    /// camera takes.
    async fn publish(self, room: &Room, sent: &Sent) -> Result<Published, CallError> {
        let (turn, events, tells) = (self.turn, self.events.clone(), self.events);
        let (finds, finds_on) = (events.clone(), turn.wanted.clone());
        // Only for the camera still wanted: a closed one may say so late.
        let (ends, looks_on) = (turn.wanted.clone(), turn.wanted.clone());
        let ended = move |why: CaptureEnd| {
            if ends.still() {
                events.send(CallEvent::CameraEnded(why));
            }
        };
        let tell = Arc::new(move |fallback| {
            if looks_on.still() {
                tells.send(CallEvent::CameraEffect(fallback));
            }
        });
        let effects = Effects::new(self.looks, self.finders, tell).telling_finding(move |how| {
            if finds_on.still() {
                finds.send(CallEvent::CameraFinding(how));
            }
        });
        let sending = Sending::of(self.setup.quality);
        let size = sending.size();
        let (stage, track) = Stage::new(size, self.preview, effects);
        sent.publish(room, LocalTrack::Video(track), publish_options(sending))
            .await
            .map_err(|e| CallError::Camera(format!("couldn't send the camera: {e}")))?;
        let into = stage.input(FPS, ended).while_wanted(turn.wanted.clone());
        match self.cameras.open(self.setup.camera, into, &turn).await {
            Ok((_, capture)) => {
                tracing::info!(width = size.width, height = size.height, "camera on");
                Ok(Published {
                    wanted: turn.wanted,
                    _capture: capture,
                    _display: DisplayAwake::new("Your camera is on in a call"),
                })
            }
            Err(e) => {
                sent.unpublish(room).await;
                Err(e)
            }
        }
    }
}

/// `chosen` as it is now, or the system's default without one. One that isn't there is an
/// error: another camera may show another room.
fn find(
    cameras: &dyn CameraSource,
    chosen: Option<&ChosenCamera>,
) -> Result<ChosenCamera, CaptureError> {
    let present = list(cameras)?;
    let found = match chosen {
        Some(chosen) => chosen.find(&present),
        None => present.iter().find(|camera| camera.is_default),
    };
    let Camera { id, name, .. } = found.cloned().ok_or_else(|| match chosen {
        Some(_) => CaptureError::NotFound,
        None => CaptureError::Failed("no camera is connected".into()),
    })?;
    Ok(ChosenCamera { id, name })
}

fn list(cameras: &dyn CameraSource) -> Result<Vec<Camera>, CaptureError> {
    let named = |c: CameraInfo| Camera {
        id: c.id,
        name: c.name,
        is_default: c.is_default,
    };
    Ok(cameras.cameras()?.into_iter().map(named).collect())
}

/// The cameras there are now.
pub(crate) async fn listed(cameras: Arc<dyn CameraSource>) -> Result<Vec<Camera>, CallError> {
    // Asking the system may take a moment: not on an async worker.
    tokio::task::spawn_blocking(move || list(cameras.as_ref()).map_err(camera_error))
        .await
        .map_err(|e| CallError::Camera(format!("listing the cameras stopped: {e}")))?
}

/// Turned off, or the call closed, before the camera was on.
fn called_off() -> CallError {
    CallError::Camera("turned off before it came on".into())
}

/// Have the system ask the person for the camera, if it hasn't yet, and wait for the
/// answer. On a thread of its own: they may take minutes, or never answer, and nothing
/// may wait for that when the app quits.
pub(crate) async fn allow(cameras: Arc<dyn CameraSource>) -> Result<(), CallError> {
    let (answered, answer) = oneshot::channel();
    std::thread::Builder::new()
        .name("yapp-camera-ask".into())
        .spawn(move || {
            let _ = answered.send(cameras.ask());
        })
        .map_err(|e| CallError::Camera(format!("couldn't ask for the camera: {e}")))?;
    match answer.await {
        Ok(CameraPermission::Granted) => Ok(()),
        // Not answered: a no for now, asked again the next time.
        Ok(CameraPermission::Denied | CameraPermission::NotAsked) | Err(_) => {
            Err(CallError::CameraDenied)
        }
    }
}

/// How a camera is published (see the top for why).
fn publish_options(sending: Sending) -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::Camera,
        video_codec: crate::share::CODEC,
        video_encoding: Some(sending.top.encoding.clone()),
        simulcast: true,
        simulcast_layers: Some(sending.lower.to_vec()),
        degradation_preference: Some(DegradationPreference::MaintainFramerate),
        ..Default::default()
    }
}

/// A capture error in camera words: [`CaptureError`]'s own speak of screens.
fn camera_error(e: CaptureError) -> CallError {
    CallError::Camera(match e {
        CaptureError::NotPermitted => return CallError::CameraDenied,
        CaptureError::NotFound => "that camera isn't there any more".into(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use livekit::options::compute_video_encodings;
    use yapp_client_core::call::CameraHold;

    use super::*;
    use crate::capture::TestCamera;

    /// The layers sent at `quality`: width, bitrate and frame rate, smallest first.
    fn layers(quality: CameraQuality) -> Vec<(u32, Option<u64>, Option<f64>)> {
        let sending = Sending::of(quality);
        let (width, height) = (sending.size().width, sending.size().height);
        let options = publish_options(sending);
        let mut layers: Vec<_> = compute_video_encodings(width, height, &options)
            .into_iter()
            .map(|e| {
                let scale = e.scale_resolution_down_by.unwrap_or(1.0);
                (
                    (f64::from(width) / scale).round() as u32,
                    e.max_bitrate,
                    e.max_framerate,
                )
            })
            .collect();
        layers.sort_by_key(|(width, ..)| *width);
        layers
    }

    #[test]
    fn data_saver_leaves_the_biggest_layer_out() {
        assert_eq!(
            layers(CameraQuality::DataSaver),
            [
                (320, Some(160_000), Some(15.0)),
                (640, Some(450_000), Some(20.0)),
            ]
        );
    }

    #[test]
    fn a_camera_goes_out_in_three_layers_with_the_top_at_720p_and_1_7_mbit() {
        let options = publish_options(Sending::of(CameraQuality::Standard));
        assert_eq!(options.source, TrackSource::Camera);
        assert!(options.simulcast);
        assert_eq!(
            options.degradation_preference,
            Some(DegradationPreference::MaintainFramerate),
            "a face keeps moving; it may get smaller"
        );
        assert_eq!(
            layers(CameraQuality::Standard),
            [
                (320, Some(160_000), Some(15.0)),
                (640, Some(450_000), Some(20.0)),
                (1280, Some(1_700_000), Some(30.0)),
            ]
        );
    }

    /// A camera the person is asked about.
    #[derive(Debug)]
    struct Asked(CameraPermission);

    impl CameraSource for Asked {
        fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
            Ok(Vec::new())
        }

        fn permission(&self) -> CameraPermission {
            CameraPermission::NotAsked
        }

        fn ask(&self) -> CameraPermission {
            self.0
        }

        fn start(
            &self,
            _: Option<&str>,
            _: CameraIn,
            _: CameraHold,
        ) -> Result<Capture, CaptureError> {
            panic!("asking opens nothing");
        }
    }

    #[tokio::test]
    async fn only_a_yes_from_the_person_allows_the_camera() {
        for (answer, allowed) in [
            (CameraPermission::Granted, true),
            (CameraPermission::Denied, false),
            (CameraPermission::NotAsked, false),
        ] {
            let said = allow(Arc::new(Asked(answer))).await;
            assert_eq!(said.is_ok(), allowed, "{answer:?}");
        }
    }

    #[test]
    fn a_camera_that_may_not_be_used_or_is_gone_says_so_in_camera_words() {
        let said = |e| match camera_error(e) {
            CallError::Camera(said) => said,
            other => panic!("{other:?}"),
        };
        assert!(matches!(
            camera_error(CaptureError::NotPermitted),
            CallError::CameraDenied
        ));
        assert!(said(CaptureError::NotFound).contains("camera"));
        assert_eq!(said(CaptureError::Failed("busy".into())), "busy");
    }

    /// Its track may be waiting for a reconnect to end.
    #[test]
    fn a_camera_turned_off_before_a_device_was_opened_is_off_at_once() {
        let (events, _heard) = CallEvents::channel();
        let camera = CameraSender::new(Cameras::new(Arc::new(TestCamera::default())), events);
        let still_publishing = camera.turn().clone();
        assert!(camera.call_off().is_none(), "no device to wait for");
        assert!(
            !still_publishing.wanted.still(),
            "and opens none after that"
        );
    }

    /// Only the stage names the track's source: everything sent goes through it.
    #[test]
    fn only_the_stage_reaches_a_cameras_track() {
        let source_type = concat!("Native", "VideoSource");
        for (file, text) in [
            ("camera/mod.rs", include_str!("mod.rs")),
            ("camera/own_view.rs", include_str!("own_view.rs")),
            ("camera/turn.rs", include_str!("turn.rs")),
            ("capture/camera.rs", include_str!("../capture/camera.rs")),
            (
                "capture/mac_camera.rs",
                include_str!("../capture/mac_camera.rs"),
            ),
            (
                "capture/win_camera/capture.rs",
                include_str!("../capture/win_camera/capture.rs"),
            ),
            (
                "capture/win_camera/pictures.rs",
                include_str!("../capture/win_camera/pictures.rs"),
            ),
        ] {
            assert!(!text.contains(source_type), "{file} names the source");
        }
        assert!(include_str!("stage.rs").contains(source_type));
    }
}
