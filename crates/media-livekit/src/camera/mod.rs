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
//! layer nobody receives isn't encoded.

pub(crate) mod effects;
pub(crate) mod stage;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use livekit::options::{TrackPublishOptions, VideoEncoding, VideoPreset};
use livekit::prelude::*;
use livekit::webrtc::rtp_parameters::DegradationPreference;
use tokio::sync::{Mutex, oneshot};
use yapp_client_core::call::{CallError, CallEvent, CallEvents, CameraLook, CaptureEnd};

use crate::capture::{CameraPermission, CameraSource, Capture, CaptureError, FrameSize, Preview};
use effects::masks::MakeSegmenter;
use effects::{Effects, Looks};
pub use stage::CameraIn;
use stage::Stage;

/// The picture a camera is opened at and sent.
pub(crate) const SIZE: FrameSize = FrameSize {
    width: 1280,
    height: 720,
};
/// Frames a second asked of the camera, and sent at the top layer.
pub(crate) const FPS: u32 = 30;
/// The top layer's bitrate cap, in bits a second.
const TOP_BITRATE: u64 = 1_700_000;
/// The layers below the full picture, smallest first.
const LOWER_LAYERS: [VideoPreset; 2] = [
    VideoPreset::new(320, 180, 160_000, 15.0),
    VideoPreset::new(640, 360, 450_000, 20.0),
];

/// Your camera in one call: at most one at a time.
pub(crate) struct CameraSender {
    cameras: Arc<dyn CameraSource>,
    events: CallEvents,
    /// Held while starting or stopping, so those run one at a time and in order.
    now: Arc<Mutex<Option<Published>>>,
    /// Counts starts and stops, so a late word from an old camera doesn't end the next.
    turns: Arc<AtomicU64>,
    /// Where your camera is drawn for you, for each camera in this call.
    pub(crate) preview: Preview,
    /// The effect on each camera in this call: strong blur until set.
    looks: Looks,
    /// What finds the person in the picture.
    segmenter: MakeSegmenter,
}

/// A camera that is up.
struct Published {
    publication: LocalTrackPublication,
    /// Dropping it closes the camera.
    _capture: Capture,
}

impl CameraSender {
    pub(crate) fn new(cameras: Arc<dyn CameraSource>, events: CallEvents) -> Self {
        CameraSender {
            cameras,
            events,
            now: Arc::default(),
            turns: Arc::default(),
            preview: Preview::default(),
            looks: Looks::default(),
            segmenter: effects::selfie(),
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
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let (now, cameras, events, turns, preview) = (
            self.now.clone(),
            self.cameras.clone(),
            self.events.clone(),
            self.turns.clone(),
            self.preview.clone(),
        );
        let (looks, segmenter) = (self.looks.clone(), self.segmenter.clone());
        let turn = turns.fetch_add(1, Ordering::SeqCst) + 1;
        let starting = tokio::spawn(async move {
            let mut now = now.lock().await;
            if now.is_some() {
                return Ok(());
            }
            if turns.load(Ordering::SeqCst) != turn {
                return Err(called_off());
            }
            let still = turns.clone();
            let wanted = move || still.load(Ordering::SeqCst) == turn;
            let (ended_by, told_by, tells) = (turns.clone(), turns.clone(), events.clone());
            let ended = move |why: CaptureEnd| {
                // Only for the camera still up: a closed one may say so late.
                if ended_by.load(Ordering::SeqCst) == turn {
                    events.send(CallEvent::CameraEnded(why));
                }
            };
            let tell = Arc::new(move |fallback| {
                if told_by.load(Ordering::SeqCst) == turn {
                    tells.send(CallEvent::CameraEffect(fallback));
                }
            });
            let effects = Effects::new(looks, segmenter, tell);
            let published = publish(&room, cameras, preview, effects, wanted, ended).await?;
            // Turned off, or the call closed, while this started.
            if turns.load(Ordering::SeqCst) != turn {
                unpublish(&room, published).await;
                return Err(called_off());
            }
            *now = Some(published);
            Ok(())
        });
        async move {
            starting
                .await
                .map_err(|e| CallError::Camera(format!("starting the camera stopped: {e}")))?
        }
    }

    /// Unpublish the camera and close it, if there is one.
    pub(crate) fn stop(&self, room: Arc<Room>) -> impl Future<Output = ()> + Send + 'static {
        let (now, turns) = (self.now.clone(), self.turns.clone());
        // Counted before waiting for the lock: a camera still starting holds it, and
        // sees from this that it was called off.
        turns.fetch_add(1, Ordering::SeqCst);
        let stopping = tokio::spawn(async move {
            if let Some(old) = now.lock().await.take() {
                unpublish(&room, old).await;
            }
        });
        async move {
            let _ = stopping.await;
        }
    }

    /// Close the camera at once, without telling the room (it is closing).
    pub(crate) fn drop_camera(&self) {
        self.turns.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut now) = self.now.try_lock() {
            now.take();
        }
    }
}

/// Publish a camera track fed by a new stage with `effects`, then open the camera into
/// that stage, if it's still `wanted`.
async fn publish(
    room: &Room,
    cameras: Arc<dyn CameraSource>,
    preview: Preview,
    effects: Effects,
    wanted: impl Fn() -> bool + Send + 'static,
    ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
) -> Result<Published, CallError> {
    let (stage, track) = Stage::new(SIZE, preview, effects);
    let publication = room
        .local_participant()
        .publish_track(LocalTrack::Video(track), publish_options())
        .await
        .map_err(|e| CallError::Camera(format!("couldn't send the camera: {e}")))?;
    match open(cameras, stage.input(FPS, ended), wanted).await {
        Ok(capture) => {
            tracing::info!(width = SIZE.width, height = SIZE.height, "camera on");
            Ok(Published {
                publication,
                _capture: capture,
            })
        }
        Err(e) => {
            let _ = room
                .local_participant()
                .unpublish_track(&publication.sid())
                .await;
            Err(e)
        }
    }
}

/// Open the camera into `into`, unless by then it isn't `wanted` any more.
async fn open(
    cameras: Arc<dyn CameraSource>,
    into: CameraIn,
    wanted: impl Fn() -> bool + Send + 'static,
) -> Result<Capture, CallError> {
    // Opening a camera waits for the device: not on an async worker.
    tokio::task::spawn_blocking(move || match wanted() {
        true => cameras.start(None, into).map_err(camera_error),
        false => Err(called_off()),
    })
    .await
    .map_err(|e| CallError::Camera(format!("opening the camera stopped: {e}")))?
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

/// Close the camera, then take the track out of the room.
async fn unpublish(room: &Room, camera: Published) {
    let Published {
        publication,
        _capture: capture,
    } = camera;
    drop(capture);
    if let Err(e) = room
        .local_participant()
        .unpublish_track(&publication.sid())
        .await
    {
        tracing::debug!(error = %e, "taking the camera out of the room");
    }
}

/// How a camera is published (see the top for why).
fn publish_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::Camera,
        video_codec: crate::share::CODEC,
        video_encoding: Some(VideoEncoding {
            max_bitrate: TOP_BITRATE,
            max_framerate: f64::from(FPS),
        }),
        simulcast: true,
        simulcast_layers: Some(LOWER_LAYERS.to_vec()),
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

    use super::*;

    #[test]
    fn a_camera_goes_out_in_three_layers_with_the_top_at_720p_and_1_7_mbit() {
        let options = publish_options();
        assert_eq!(options.source, TrackSource::Camera);
        assert!(options.simulcast);
        assert_eq!(
            options.degradation_preference,
            Some(DegradationPreference::MaintainFramerate),
            "a face keeps moving; it may get smaller"
        );
        let mut layers: Vec<_> = compute_video_encodings(SIZE.width, SIZE.height, &options)
            .into_iter()
            .map(|e| {
                let scale = e.scale_resolution_down_by.unwrap_or(1.0);
                (
                    (f64::from(SIZE.width) / scale).round() as u32,
                    e.max_bitrate,
                    e.max_framerate,
                )
            })
            .collect();
        layers.sort_by_key(|(width, ..)| *width);
        assert_eq!(
            layers,
            [
                (320, Some(160_000), Some(15.0)),
                (640, Some(450_000), Some(20.0)),
                (1280, Some(1_700_000), Some(30.0)),
            ]
        );
    }

    /// A camera the person is asked about, and how often it was opened.
    #[derive(Debug)]
    struct Asked {
        answer: CameraPermission,
        opened: Arc<AtomicU64>,
    }

    impl CameraSource for Asked {
        fn cameras(&self) -> Result<Vec<crate::capture::CameraInfo>, CaptureError> {
            Ok(Vec::new())
        }

        fn permission(&self) -> CameraPermission {
            CameraPermission::NotAsked
        }

        fn ask(&self) -> CameraPermission {
            self.answer
        }

        fn start(&self, _: Option<&str>, _: CameraIn) -> Result<Capture, CaptureError> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            Ok(Capture::new(()))
        }
    }

    #[tokio::test]
    async fn only_a_yes_from_the_person_allows_the_camera() {
        for (answer, allowed) in [
            (CameraPermission::Granted, true),
            (CameraPermission::Denied, false),
            (CameraPermission::NotAsked, false),
        ] {
            let camera = Asked {
                answer,
                opened: Arc::default(),
            };
            let opened = camera.opened.clone();
            let said = allow(Arc::new(camera)).await;
            assert_eq!(said.is_ok(), allowed, "{answer:?}");
            assert_eq!(opened.load(Ordering::SeqCst), 0, "asking opens nothing");
        }
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    async fn a_camera_no_longer_wanted_is_never_opened() {
        let opened = Arc::<AtomicU64>::default();
        let camera = Arc::new(Asked {
            answer: CameraPermission::Granted,
            opened: opened.clone(),
        });
        let (stage, _track) = Stage::new(SIZE, Preview::default(), Effects::none());
        let late = open(camera.clone(), stage.input(FPS, |_| {}), || false).await;
        assert!(late.is_err());
        assert_eq!(opened.load(Ordering::SeqCst), 0);
        assert!(
            open(camera, stage.input(FPS, |_| {}), || true)
                .await
                .is_ok()
        );
        assert_eq!(opened.load(Ordering::SeqCst), 1);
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

    /// Only the stage names the track's source: everything sent goes through it.
    #[test]
    fn only_the_stage_reaches_a_cameras_track() {
        let source_type = concat!("Native", "VideoSource");
        for (file, text) in [
            ("camera/mod.rs", include_str!("mod.rs")),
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
