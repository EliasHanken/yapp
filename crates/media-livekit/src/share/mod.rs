//! Screen sharing in a LiveKit call (M2b slice 2): your shares, each published as a track of
//! its own ([`Sharer`], [`source_of`]), and others' received only while watched
//! ([`watch`]), with their sound ([`sound`]). Yours is sent without, unless you turn it on for
//! that share ([`own_sound`]).
//!
//! How a share is encoded, and why: [`encoding`].

mod encoding;
mod own_sound;
mod repairs;
pub(crate) mod sound;
mod stall;
pub(crate) mod watch;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use livekit::options::{TrackPublishOptions, VideoEncoding};
use livekit::prelude::*;
use livekit::webrtc::rtp_parameters::DegradationPreference;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use tokio::sync::Mutex;
use yapp_client_core::call::{CallError, CallEvent, CallEvents, ShareStarted, ShareTarget};
use yapp_protocol::share::ShareSlot;

use crate::awake::DisplayAwake;
use crate::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, Preview, ScreenSource,
};
use crate::sent::Sent;
pub(crate) use encoding::CODEC;
use encoding::{ScreenEncoding, screen_encoding};
pub(crate) use own_sound::OwnSound;
#[cfg(target_os = "macos")]
pub use watch::{PixelBuffer, pixel_buffer};

/// The source LiveKit knows your share in `slot` by.
///
/// A second has none: an app from before it receives every `screen_share` of someone it
/// watches, so two would both be fetched and drawn over each other, and what has no source
/// nobody asks for. Our server lets only those who may share send one.
pub(crate) fn source_of(slot: ShareSlot) -> TrackSource {
    match slot {
        ShareSlot::First => TrackSource::Screenshare,
        ShareSlot::Second => TrackSource::Unknown,
    }
}

/// Which of someone's shares a track from `source` is, if any: the other way round.
pub(crate) fn slot_of(source: TrackSource) -> Option<ShareSlot> {
    ShareSlot::BOTH
        .into_iter()
        .find(|slot| source_of(*slot) == source)
}

/// Your share in one [`ShareSlot`] in one call: at most one at a time.
pub(crate) struct Sharer {
    slot: ShareSlot,
    screens: Arc<dyn ScreenSource>,
    events: CallEvents,
    /// Held while starting or stopping, so those run one at a time and in order.
    now: Arc<Mutex<Option<Published>>>,
    /// Counts shares, so a late word from an old capture doesn't end the next one.
    shares: Arc<AtomicU64>,
    /// The share's tracks, as they're in the room.
    pub(crate) sent: SentShare,
    /// Where your share is drawn for you, for each capture in this call.
    pub(crate) preview: Preview,
}

/// The tracks of your share.
#[derive(Clone)]
pub(crate) struct SentShare {
    pub(crate) picture: Sent,
    /// Only a first share can have one.
    sound: Option<OwnSound>,
}

impl SentShare {
    /// Take the share out of `room`.
    async fn unpublish(&self, room: &Room) {
        let sound = async {
            if let Some(sound) = &self.sound {
                sound.stop(room).await;
            }
        };
        tokio::join!(self.picture.unpublish(room), sound);
    }
}

/// A share that is up.
struct Published {
    /// Dropping it stops capturing.
    _capture: Capture,
    _awake: Awake,
}

/// Held for as long as you share something.
pub(crate) struct Awake {
    /// Holds App Nap off.
    #[cfg(target_os = "macos")]
    _app: crate::capture::mac::KeepAwake,
    /// Or the screen would go off while you only talk or watch, and that ends the share.
    _display: DisplayAwake,
}

impl Awake {
    /// `doing` what, as in "You're sharing your screen": shown where the system lists what
    /// keeps it awake.
    fn new(doing: &str) -> Self {
        Awake {
            #[cfg(target_os = "macos")]
            _app: crate::capture::mac::KeepAwake::new(doing),
            _display: DisplayAwake::new(&format!("You're {doing}")),
        }
    }
}

impl Sharer {
    /// `sound`: where the sound of a share in `slot` goes, if it can have any.
    pub(crate) fn new(
        slot: ShareSlot,
        screens: Arc<dyn ScreenSource>,
        sound: Option<OwnSound>,
        events: CallEvents,
    ) -> Self {
        Sharer {
            slot,
            screens,
            sent: SentShare {
                picture: Sent::new(source_of(slot)),
                sound,
            },
            events,
            now: Arc::default(),
            shares: Arc::default(),
            preview: Preview::default(),
        }
    }

    /// Share `target` into `room`, a whole screen without this app if `hide_app`, in place
    /// of what is shared now. Runs to the end even
    /// if the caller stops waiting, so a stop that follows finds it finished.
    pub(crate) fn share(
        &self,
        room: Arc<Room>,
        target: ShareTarget,
        hide_app: bool,
    ) -> impl Future<Output = Result<ShareStarted, CallError>> + Send + 'static {
        let slot = self.slot;
        let (now, screens, events, shares, preview, sent) = (
            self.now.clone(),
            self.screens.clone(),
            self.events.clone(),
            self.shares.clone(),
            self.preview.clone(),
            self.sent.clone(),
        );
        // Numbered now, not once the lock is had: a stop (or another share) asked for
        // after this one, while it still waits behind an earlier one, calls it off.
        let share = shares.fetch_add(1, Ordering::SeqCst) + 1;
        let starting = yapp_client_core::spawning::spawn(async move {
            let mut now = now.lock().await;
            if now.take().is_some() {
                sent.unpublish(&room).await;
            }
            if shares.load(Ordering::SeqCst) != share {
                return Err(CallError::ShareCancelled);
            }
            let shows_us = {
                let (shares, events) = (shares.clone(), events.clone());
                move |shows| {
                    if shares.load(Ordering::SeqCst) == share {
                        events.send(CallEvent::ShareShowsThisApp(slot, shows));
                    }
                }
            };
            let ended_by = shares.clone();
            let ended = move |why| {
                // Only for the share still up: a stopped one's capture may say so late.
                if ended_by.load(Ordering::SeqCst) == share {
                    events.send(CallEvent::ShareEnded(slot, why));
                }
            };
            let wanted = {
                let shares = shares.clone();
                move || shares.load(Ordering::SeqCst) == share
            };
            let (published, started) = publish(
                &room,
                &sent,
                screens,
                (slot, target, hide_app),
                preview,
                (ended, shows_us),
                wanted,
            )
            .await?;
            // The call closed while this started (`drop_share` couldn't reach it).
            if shares.load(Ordering::SeqCst) != share {
                drop(published);
                sent.unpublish(&room).await;
                return Err(CallError::ShareCancelled);
            }
            *now = Some(published);
            Ok(started)
        });
        async move {
            starting
                .await
                .map_err(|e| CallError::Share(format!("starting the share stopped: {e}")))?
        }
    }

    /// Stop the share, if there is one.
    pub(crate) fn stop(&self, room: Arc<Room>) -> impl Future<Output = ()> + Send + 'static {
        let (now, shares, sent) = (self.now.clone(), self.shares.clone(), self.sent.clone());
        // Counted before waiting for the lock: a share still starting holds it (perhaps
        // with the system's picker open), and sees from this that it was called off.
        shares.fetch_add(1, Ordering::SeqCst);
        let stopping = yapp_client_core::spawning::spawn(async move {
            let mut now = now.lock().await;
            // Capturing stops first, then the track goes.
            if now.take().is_some() {
                sent.unpublish(&room).await;
            }
        });
        async move {
            let _ = stopping.await;
        }
    }

    /// Send the sound of the program `id` into `room`, without a picture.
    pub(crate) fn share_program(
        &self,
        room: Arc<Room>,
        id: u64,
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let source = self.screens.program_sound(id);
        let sound = self.sent.sound.as_ref();
        let starting = (sound.zip(source)).map(|(sound, source)| sound.share_program(room, source));
        async move {
            match starting {
                Some(starting) => starting.await,
                None => Err(CallError::Share("its sound can't be shared".into())),
            }
        }
    }

    /// Stop capturing at once, without telling the room (it is closing).
    pub(crate) fn drop_share(&self) {
        self.shares.fetch_add(1, Ordering::SeqCst);
        if let Some(sound) = &self.sent.sound {
            sound.fall_silent();
        }
        if let Ok(mut now) = self.now.try_lock() {
            now.take();
        }
    }
}

/// Find `target` in `screens`, a whole screen without this app if `hide_app`.
async fn open(
    screens: Arc<dyn ScreenSource>,
    target: ShareTarget,
    hide_app: bool,
    wanted: Arc<impl Fn() -> bool + Send + Sync + 'static>,
) -> Result<Box<dyn OpenSource>, CallError> {
    // Finding a window asks the window server: not on an async worker.
    tokio::task::spawn_blocking(move || screens.open(target, hide_app, &*wanted))
        .await
        .map_err(|e| CallError::Share(format!("finding it stopped: {e}")))?
        .map_err(capture_error)
}

/// Find `target`, publish its track, then start capturing into it, each frame offered
/// to `preview` too.
async fn publish(
    room: &Arc<Room>,
    sent: &SentShare,
    screens: Arc<dyn ScreenSource>,
    (slot, target, hide_app): (ShareSlot, ShareTarget, bool),
    preview: Preview,
    (ended, shows_us): (
        impl Fn(yapp_client_core::call::CaptureEnd) + Send + Sync + 'static,
        impl Fn(bool) + Send + Sync + 'static,
    ),
    wanted: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<(Published, ShareStarted), CallError> {
    let wanted = Arc::new(wanted);
    let opened = open(screens, target, hide_app, wanted.clone()).await?;
    // The system picker may have been open for minutes.
    if !wanted() {
        return Err(capture_error(CaptureError::Cancelled));
    }
    let size = opened.size();
    let sound = opened.sound().filter(|_| sent.sound.is_some());
    let started = ShareStarted {
        shows_this_app: opened.shows_this_app(),
        leaves_app_out: opened.leaves_app_out(),
        may_show_new_windows: opened.may_show_new_windows(),
        sound: sound.as_ref().map(|sound| sound.of.clone()),
    };
    let encoding = screen_encoding(slot, size.width, size.height);
    let resolution = VideoResolution {
        width: encoding.width,
        height: encoding.height,
    };
    // `true`: screen content, which libwebrtc encodes for sharpness over motion.
    let source = NativeVideoSource::new(resolution, true);
    let name = match slot {
        ShareSlot::First => "screen",
        ShareSlot::Second => "screen-2",
    };
    let track = LocalVideoTrack::create_video_track(name, RtcVideoSource::Native(source.clone()));
    sent.picture
        .publish(
            room,
            LocalTrack::Video(track),
            publish_options(slot, encoding),
        )
        .await
        .map_err(|e| CallError::Share(format!("couldn't send the share: {e}")))?;
    let out = FrameOut::new(
        source,
        FrameSize {
            width: encoding.width,
            height: encoding.height,
        },
        ended,
    )
    .at_most(encoding.max_fps as u32)
    .with_preview(preview)
    .with_own_windows(started.shows_this_app, shows_us)
    .while_wanted(wanted.clone());
    // Starting capture waits for ScreenCaptureKit's answer: not on an async worker.
    let capture = tokio::task::spawn_blocking(move || start_if_wanted(opened, out, &*wanted))
        .await
        .map_err(|e| CallError::Share(format!("starting capture stopped: {e}")));
    let capture = match capture.and_then(|c| c.map_err(capture_error)) {
        Ok(capture) => capture,
        Err(e) => {
            sent.unpublish(room).await;
            return Err(e);
        }
    };
    tracing::info!(
        ?slot,
        width = encoding.width,
        height = encoding.height,
        max_bitrate = encoding.max_bitrate,
        "sharing"
    );
    if let Some(own) = &sent.sound {
        own.offer(sound.map(|sound| sound.source));
    }
    let published = Published {
        _capture: capture,
        _awake: Awake::new("sharing your screen in a call"),
    };
    Ok((published, started))
}

/// Start capturing `opened` into `out`, unless the share was called off meanwhile (the
/// call ended). On macOS nothing is then captured, not even for a moment (macOS shows
/// that it records the screen). On Windows and Linux the capturer already ran while
/// opening, to learn the size from a first frame, so the system's capture border can
/// show from the pick; calling off here only means no frame is sent.
fn start_if_wanted(
    opened: Box<dyn OpenSource>,
    out: FrameOut,
    wanted: &dyn Fn() -> bool,
) -> Result<Capture, CaptureError> {
    if !wanted() {
        return Err(CaptureError::Cancelled);
    }
    opened.start(out)
}

/// How a share is published (see [`encoding`] for why).
fn publish_options(slot: ShareSlot, encoding: ScreenEncoding) -> TrackPublishOptions {
    TrackPublishOptions {
        source: source_of(slot),
        video_codec: CODEC,
        video_encoding: Some(VideoEncoding {
            max_bitrate: encoding.max_bitrate,
            max_framerate: encoding.max_fps,
        }),
        simulcast: false,
        degradation_preference: Some(DegradationPreference::MaintainResolution),
        ..Default::default()
    }
}

fn capture_error(e: CaptureError) -> CallError {
    match e {
        CaptureError::Cancelled => CallError::ShareCancelled,
        e => CallError::Share(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::capture::test_screens::NotesHiding;

    /// A source that only notes whether it was started.
    struct Fake(Arc<AtomicBool>);

    impl OpenSource for Fake {
        fn size(&self) -> FrameSize {
            FrameSize {
                width: 640,
                height: 360,
            }
        }

        fn shows_this_app(&self) -> bool {
            false
        }

        fn start(self: Box<Self>, _: FrameOut) -> Result<Capture, CaptureError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(Capture::new(()))
        }
    }

    #[tokio::test]
    async fn a_share_called_off_while_starting_never_captures() {
        let resolution = VideoResolution {
            width: 640,
            height: 360,
        };
        let out = || {
            let size = FrameSize {
                width: 640,
                height: 360,
            };
            FrameOut::new(
                NativeVideoSource::new(resolution.clone(), true),
                size,
                |_| {},
            )
        };
        let started = Arc::new(AtomicBool::new(false));
        let called_off = start_if_wanted(Box::new(Fake(started.clone())), out(), &|| false);
        assert_eq!(called_off.err(), Some(CaptureError::Cancelled));
        assert!(!started.load(Ordering::SeqCst), "nothing captured");
        start_if_wanted(Box::new(Fake(started.clone())), out(), &|| true).unwrap();
        assert!(started.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn the_source_is_told_whether_to_hide_this_app() {
        for hide_app in [true, false] {
            let screens = Arc::new(NotesHiding::default());
            let target = ShareTarget::Screen(1);
            let opened = open(screens.clone(), target, hide_app, Arc::new(|| true)).await;
            assert!(opened.is_ok());
            assert_eq!(screens.told(), [(target, hide_app)]);
        }
    }

    #[test]
    fn a_picker_closed_without_a_choice_is_called_off_not_failed() {
        assert!(matches!(
            capture_error(CaptureError::Cancelled),
            CallError::ShareCancelled
        ));
        assert!(matches!(
            capture_error(CaptureError::NotFound),
            CallError::Share(why) if why.contains("isn't there")
        ));
    }

    #[test]
    fn a_share_is_published_as_one_h264_layer_that_keeps_its_resolution() {
        let options = publish_options(
            ShareSlot::First,
            screen_encoding(ShareSlot::First, 1920, 1080),
        );
        assert_eq!(options.source, TrackSource::Screenshare);
        assert!(matches!(
            options.video_codec,
            livekit::options::VideoCodec::H264
        ));
        assert!(!options.simulcast);
        assert_eq!(
            options.degradation_preference,
            Some(DegradationPreference::MaintainResolution)
        );
        let encoding = options.video_encoding.unwrap();
        assert_eq!(encoding.max_framerate, 60.0);
        assert_eq!(encoding.max_bitrate, 6_000_000);
    }
}
