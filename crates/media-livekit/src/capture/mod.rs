//! Where a screen share's frames come from (M2b slice 2): one small interface,
//! [`ScreenSource`], with one implementation per way of capturing.
//!
//! - [`platform`]: what the app uses. On macOS our own ScreenCaptureKit capture
//!   ([`mac`]): IOSurface-backed NV12 frames straight to the hardware encoder with no
//!   copy. Elsewhere the SDK's desktop capturer ([`desktop`]): Windows Graphics Capture,
//!   PipeWire or X11, BGRA frames converted on the CPU. Why the split: the research in
//!   docs/research/screen-capture.md, sections 4 and 9.
//! - [`TestPattern`]: generated frames, for bots and tests; nothing on screen is read.
//!   Each carries the time it was made ([`stamp`]), to measure delay.
//! - [`TestScreens`]: drawn screens and a window to pick from, to walk the app without
//!   sharing anything real.
//!
//! The sound of what's shared is captured apart from the picture ([`sound`]).
//!
//! Each frame sent is also offered to the app, which draws your own share from it
//! ([`preview`]).
//!
//! Cameras come from a [`CameraSource`] ([`camera`]): [`cameras`] for the app (on macOS
//! AVFoundation, [`mac_camera`]; on Windows Media Foundation, `win_camera`), with [`TestCamera`] generating frames for tests; their
//! frames go through the camera's stage, never straight to a track.
//!
//! Capturing never asks the OS for permission, but for the sound of one program on macOS
//! (`mac_programs`), where only starting it does. A source that would need a permission
//! not given fails with [`CaptureError::NotPermitted`]; asking is the app's job, with
//! the person there (slice 3).

pub mod camera;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub mod desktop;
// Its bookkeeping is tested on every platform.
#[cfg(any(target_os = "windows", test))]
mod leave_out;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "macos")]
pub mod mac_camera;
#[cfg(all(target_os = "macos", not(any(test, feature = "testing"))))]
mod mac_microphone;
// All but Core Audio itself is tested on every platform.
#[cfg(any(target_os = "macos", test))]
mod mac_programs;
#[cfg(target_os = "macos")]
mod mac_running;
#[cfg(target_os = "macos")]
mod mac_sound;
#[cfg(target_os = "macos")]
mod mac_still;
pub mod microphone;
mod pattern;
pub(crate) mod preview;
pub mod sound;
pub mod stamp;
pub mod still;
pub(crate) mod test_screens;
pub(crate) mod turns;
// Its plain-data parts are tested on every platform.
#[cfg(target_os = "windows")]
pub(crate) mod win_build;
#[cfg(any(target_os = "windows", test))]
pub(crate) mod win_camera;
#[cfg(target_os = "windows")]
pub(crate) mod win_com;
// So is whose sound it may be.
#[cfg(any(target_os = "windows", test))]
mod win_sound;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use livekit::webrtc::prelude::{VideoBuffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use yapp_client_core::call::{
    CaptureEnd, OnlySoundSupport, ProgramSound, ShareSource, ShareSupport, ShareTarget,
};

pub use camera::{CameraIn, CameraInfo, CameraPermission, CameraSource, TestCamera};
#[cfg(all(target_os = "macos", feature = "testing"))]
pub use mac_programs::HeldTap;
pub use pattern::TestPattern;
pub(crate) use preview::Preview;
pub use sound::{ShareSound, SoundOut, SoundSource};
pub use test_screens::TestScreens;
pub(crate) use turns::{Again, Came, STANDS_AFTER, Told, Turn, Turns};

/// Whether this app may use the camera or the microphone, as the OS says without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Granted,
    /// Not asked yet (macOS): [`CameraSource::ask`] and [`microphone::ask`] do, from the
    /// person's click only.
    NotAsked,
    /// Refused, in the system's settings.
    Denied,
}

/// A picture's size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSize {
    pub width: u32,
    pub height: u32,
}

/// `size` scaled down to fit inside `max`, keeping its shape, never up. Both sides are
/// even (H.264's colour planes are half the size each way) and at least 2.
pub(crate) fn fit_within(size: FrameSize, max: FrameSize) -> FrameSize {
    let (w, h) = (u64::from(size.width.max(1)), u64::from(size.height.max(1)));
    let (max_w, max_h) = (u64::from(max.width), u64::from(max.height));
    // Scale by whichever side is tighter, as the fraction `num / den`.
    let (num, den) = if w <= max_w && h <= max_h {
        (1, 1)
    } else if max_w * h <= max_h * w {
        (max_w, w)
    } else {
        (max_h, h)
    };
    let even = |side: u64| {
        u32::try_from((side * num / den) & !1)
            .unwrap_or(u32::MAX)
            .max(2)
    };
    FrameSize {
        width: even(w),
        height: even(h),
    }
}

/// Captures windows and screens.
pub trait ScreenSource: Send + Sync + fmt::Debug {
    /// What it can share, and how the person picks. Quick, and never asks the OS for a
    /// permission.
    fn support(&self) -> ShareSupport;

    /// The windows and screens to offer in the app's own picker; none where the system
    /// picks. May block (call it off the async workers). Never captures anything and
    /// never brings up a permission prompt.
    fn sources(&self) -> Result<Vec<ShareSource>, CaptureError> {
        Ok(Vec::new())
    }

    /// Find `target` and say how big its frames are, without capturing yet. Called only
    /// when the person starts a share: for [`ShareTarget::SystemPicker`] it shows the
    /// system's picker and waits for their choice, giving up with
    /// [`CaptureError::Cancelled`] once the share is no longer `wanted` (stopped, or the
    /// call ended). A whole screen is without this app's own windows if `hide_app`, where the
    /// system can: what is opened says whether it is. May block (call it off the async workers). Must never bring up a
    /// permission prompt.
    fn open(
        &self,
        target: ShareTarget,
        hide_app: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError>;

    /// Whether the sound of one program can be shared without a picture
    /// ([`Self::program_sound`]). Quick: no program is looked at.
    fn programs_support(&self) -> OnlySoundSupport {
        let why = "Sharing only a program's sound isn't available on this system yet.";
        OnlySoundSupport::NotHere(why.into())
    }

    /// The programs that play a sound now, by name, never this app. Asked only when the person
    /// opens the list. May block (call it off the async workers). Never captures anything and
    /// never brings up a permission prompt.
    fn programs(&self) -> Result<Vec<ProgramSound>, CaptureError> {
        Ok(Vec::new())
    }

    /// The sound of the program `id`, to share without a picture; the number is this source's
    /// own ([`Self::programs`]). `None`: it can't be shared so here. Quick: whether the program is still there is
    /// looked at as its sound starts ([`SoundSource::start`]).
    fn program_sound(&self, id: u64) -> Option<Arc<dyn SoundSource>> {
        let _ = id;
        None
    }
}

/// A window or screen found, not sending frames yet (on Windows and Linux its capturer
/// already runs, to learn the size; see `start_if_wanted`).
pub trait OpenSource: Send {
    /// Its size now, in pixels.
    fn size(&self) -> FrameSize;

    /// Whether what it captures includes this app's own windows: a whole screen where
    /// they aren't left out, or a window of this app. Drawn in the app, such a share
    /// would show itself, smaller and smaller, so the app doesn't draw it.
    fn shows_this_app(&self) -> bool;

    /// Whether it's a whole screen that this app's own windows were asked to be left out
    /// of, and can be here. Whether they are is [`Self::shows_this_app`]'s to say.
    fn leaves_app_out(&self) -> bool {
        false
    }

    /// Whether a window this app opens during the share may be in it.
    fn may_show_new_windows(&self) -> bool {
        self.shows_this_app()
    }

    /// The sound that can go with it, if the person turns that on. `None`: it's shared
    /// without, as this app's own window always is, whose sound is the call itself.
    fn sound(&self) -> Option<ShareSound> {
        None
    }

    /// Capture it into `out`, scaled to fit [`FrameOut::size`], until the [`Capture`] is
    /// dropped. If capture stops by itself (the window closed), say so with
    /// [`FrameOut::ended`].
    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError>;
}

/// A capture that is running; dropping it stops it.
pub struct Capture {
    _running: Box<dyn Send>,
}

impl Capture {
    /// Capture runs until `running` is dropped.
    pub fn new(running: impl Send + 'static) -> Self {
        Capture {
            _running: Box::new(running),
        }
    }
}

impl fmt::Debug for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Capture")
    }
}

/// A source couldn't be captured.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    /// No such window or screen (any more).
    #[error("that window or screen isn't there")]
    NotFound,
    /// The OS needs a permission for this that hasn't been given (macOS: Screen
    /// Recording). Never asked for here.
    #[error("this needs permission to record the screen")]
    NotPermitted,
    /// Called off before capture started: nothing was picked, or the call ended.
    #[error("sharing was called off")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// The most frames a second of a window or screen, unless told [`FrameOut::at_most`] fewer.
const MOST_FPS: u32 = 60;

/// Where a capture sends its frames: the share's video track. Cheap to clone.
#[derive(Clone)]
pub struct FrameOut {
    source: NativeVideoSource,
    sized: Arc<Sized>,
    ended: Arc<dyn Fn(CaptureEnd) + Send + Sync>,
    said_ended: Arc<AtomicBool>,
    own_windows: Option<Arc<OwnWindows>>,
    preview: Preview,
    /// When this capture's frames go out, where another may take its place.
    turn: Option<Turn>,
    rests: Arc<AtomicBool>,
}

/// How large and how often a capture's frames go out, and who hears when that changes.
struct Sized {
    now: Mutex<(FrameSize, u32)>,
    changed: Mutex<Option<Changed>>,
}

type Changed = Box<dyn Fn(FrameSize, u32) + Send + Sync>;

/// Whether a share shows this app's own windows, and who hears when that changes.
struct OwnWindows {
    shown: AtomicBool,
    changed: Box<dyn Fn(bool) + Send + Sync>,
}

impl FrameOut {
    /// Frames go to `source`, at most `size`; `ended` hears once if capture stops by
    /// itself.
    pub fn new(
        source: NativeVideoSource,
        size: FrameSize,
        ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
    ) -> Self {
        FrameOut {
            source,
            sized: Arc::new(Sized {
                now: Mutex::new((size, MOST_FPS)),
                changed: Mutex::default(),
            }),
            ended: Arc::new(ended),
            said_ended: Arc::new(AtomicBool::new(false)),
            own_windows: None,
            preview: Preview::default(),
            turn: None,
            rests: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Frames go out only while it's its `turn`.
    pub(crate) fn in_turn(self, turn: Turn) -> Self {
        let turn = Some(turn);
        FrameOut { turn, ..self }
    }

    /// No more than `fps` frames a second are of use, so no more need be captured.
    pub(crate) fn at_most(self, fps: u32) -> Self {
        self.resize(self.size(), fps);
        self
    }

    /// From now on the largest picture to send is `size`, `fps` times a second.
    pub fn resize(&self, size: FrameSize, fps: u32) {
        let lock = |p: PoisonError<_>| p.into_inner();
        let before = std::mem::replace(
            &mut *self.sized.now.lock().unwrap_or_else(lock),
            (size, fps),
        );
        let changed = self.sized.changed.lock();
        let changed = changed.unwrap_or_else(PoisonError::into_inner);
        if let Some(changed) = changed.as_ref().filter(|_| before != (size, fps)) {
            changed(size, fps);
        }
    }

    /// `changed` hears of a new size and rate, for a capture that doesn't look at them with
    /// each frame, and at once if they aren't `asked` any more. In place of whoever heard
    /// before. It mustn't hold on to this.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn on_resize(
        &self,
        asked: (FrameSize, u32),
        changed: impl Fn(FrameSize, u32) + Send + Sync + 'static,
    ) {
        let mut hears = (self.sized.changed.lock()).unwrap_or_else(PoisonError::into_inner);
        let now = self.sized();
        if now != asked {
            changed(now.0, now.1);
        }
        *hears = Some(Box::new(changed));
    }

    fn sized(&self) -> (FrameSize, u32) {
        *(self.sized.now.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// Frames are offered to `preview` too, to draw your own share in the app.
    pub(crate) fn with_preview(self, preview: Preview) -> Self {
        FrameOut { preview, ..self }
    }

    /// `changed` hears when this app's own windows, `shown` in it at first or not, come
    /// into it or leave it.
    pub(crate) fn with_own_windows(
        self,
        shown: bool,
        changed: impl Fn(bool) + Send + Sync + 'static,
    ) -> Self {
        let own_windows = Some(Arc::new(OwnWindows {
            shown: AtomicBool::new(shown),
            changed: Box::new(changed),
        }));
        FrameOut {
            own_windows,
            ..self
        }
    }

    /// Whether this app's own windows are in what's captured now. Said when it changes,
    /// however often called.
    pub(crate) fn shows_this_app(&self, shows: bool) {
        if let Some(own) = &self.own_windows
            && own.shown.swap(shows, Ordering::SeqCst) != shows
        {
            (own.changed)(shows);
        }
    }

    /// Whether they are, as last said.
    pub(crate) fn this_app_is_shown(&self) -> bool {
        (self.own_windows.as_ref()).is_some_and(|own| own.shown.load(Ordering::SeqCst))
    }

    /// The largest picture to send; a capture scales its frames to fit. It may change on the
    /// way.
    pub fn size(&self) -> FrameSize {
        self.sized().0
    }

    /// The most frames a second to capture. It may change on the way.
    pub fn fps(&self) -> u32 {
        self.sized().1
    }

    /// Send one frame, captured now.
    pub fn frame<T: AsRef<dyn VideoBuffer> + Send + 'static>(&self, buffer: T) {
        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            // Zero: libwebrtc stamps it with the time it arrives.
            timestamp_us: 0,
            frame_metadata: None,
            buffer,
        };
        let send = || -> (bool, Option<Again>) {
            let went = self.source.capture_frame(&frame);
            // After it is on its way to the encoder, so drawing it here never delays that.
            self.preview.offer(frame.buffer.as_ref());
            let source = self.source.clone();
            let again = self.rests().then(|| -> Again {
                Box::new(move || {
                    source.capture_frame(&frame);
                })
            });
            (went, again)
        };
        match &self.turn {
            Some(turn) => turn.picture(send),
            None => drop(send()),
        }
    }

    /// Whether the last frame `may` be sent again while nothing new comes: only for a capture
    /// that knows that what it shows is still in sight, or who starts to watch would see what
    /// was put away. Not until this is said; once it isn't so any more, the last one is let go.
    pub fn may_rest(&self, may: bool) {
        // Asked while sending, which `let_go` waits for: no frame slips in between.
        self.rests.store(may, Ordering::SeqCst);
        if let (false, Some(turn)) = (may, &self.turn) {
            turn.let_go();
        }
    }

    /// Whether it may, as last said.
    pub fn rests(&self) -> bool {
        self.rests.load(Ordering::SeqCst)
    }

    /// Capture stopped by itself. Said once, however often called.
    pub fn ended(&self, why: CaptureEnd) {
        if !self.said_ended.swap(true, Ordering::SeqCst) {
            (self.ended)(why);
        }
    }
}

impl fmt::Debug for FrameOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameOut")
            .field("size", &self.size())
            .finish()
    }
}

/// How often a wait for the person (in a system picker) looks whether the share is
/// still wanted.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// Waiting for an answer ended without one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    /// The share was stopped meanwhile.
    CalledOff,
    TimedOut,
}

/// Wait up to `timeout` for `answer`, but stop as soon as the share is no longer
/// `wanted`, so stopping a share while its picker is open doesn't wait for the person.
pub(crate) fn answer_unless_called_off<T>(
    answer: &std::sync::mpsc::Receiver<T>,
    wanted: &dyn Fn() -> bool,
    timeout: Duration,
) -> Result<T, NoAnswer> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match answer.recv_timeout(left.min(LOOK_EVERY)) {
            Ok(answer) => return Ok(answer),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(NoAnswer::TimedOut);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if !wanted() {
            return Err(NoAnswer::CalledOff);
        }
        if left.is_zero() {
            return Err(NoAnswer::TimedOut);
        }
    }
}

/// How this platform captures, for the app. The sound of what's shared can go with it on
/// macOS and Windows ([`ShareSupport::system_audio`]), once the person turns that on.
pub fn platform() -> Arc<dyn ScreenSource> {
    #[cfg(target_os = "windows")]
    win_sound::remember_what_started_us();
    #[cfg(target_os = "macos")]
    return Arc::new(mac::ScreenCaptureKit);
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    return Arc::new(desktop::DesktopCapture);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    return Arc::new(Unsupported);
}

/// Tells a capture's thread to stop, as the [`Capture`] that holds it goes.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
struct StopOnDrop(Arc<AtomicBool>);

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// This platform's cameras, for the app; `None` where camera capture isn't built yet
/// (Linux: slice 9).
pub fn cameras() -> Option<Arc<dyn CameraSource>> {
    #[cfg(target_os = "macos")]
    return Some(Arc::new(mac_camera::MacCamera));
    #[cfg(target_os = "windows")]
    return Some(Arc::new(win_camera::WindowsCamera));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    return None;
}

/// Somewhere sharing isn't built.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
#[derive(Debug)]
struct Unsupported;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl ScreenSource for Unsupported {
    fn support(&self) -> ShareSupport {
        ShareSupport::unavailable("Sharing isn't available on this platform yet.")
    }

    fn open(
        &self,
        _: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Err(CaptureError::Failed(
            "sharing isn't available on this platform".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Instant;

    use livekit::webrtc::prelude::I420Buffer;
    use livekit::webrtc::video_source::VideoResolution;

    use super::*;

    #[test]
    fn a_picker_waited_on_gives_up_as_soon_as_the_share_is_stopped() {
        let (tx, rx) = mpsc::channel::<u32>();
        let stopped_at = Instant::now() + Duration::from_millis(300);
        let wanted = || Instant::now() < stopped_at;
        let started = Instant::now();
        assert_eq!(
            answer_unless_called_off(&rx, &wanted, Duration::from_secs(30)),
            Err(NoAnswer::CalledOff)
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "not waiting out the picker's time"
        );
        tx.send(7).unwrap();
        assert_eq!(
            answer_unless_called_off(&rx, &|| true, Duration::from_secs(1)),
            Ok(7),
            "an answer that came counts"
        );
        assert_eq!(
            answer_unless_called_off(&rx, &|| true, Duration::from_millis(50)),
            Err(NoAnswer::TimedOut)
        );
    }

    /// GitHub's Windows and our Macs are recent enough.
    #[test]
    fn sound_can_go_with_what_the_app_shares_on_macos_and_windows_and_not_on_linux_yet() {
        let possible = cfg!(any(target_os = "macos", target_os = "windows"));
        assert_eq!(platform().support().system_audio, possible);
    }

    /// A stream that was asked for its pictures once, and has to be asked again.
    #[tokio::test]
    async fn a_running_capture_hears_of_another_size_once_also_from_while_it_started() {
        let size = |width, height| FrameSize { width, height };
        let (small, large) = (size(64, 36), size(128, 72));
        let resolution = VideoResolution {
            width: 64,
            height: 36,
        };
        let out = FrameOut::new(NativeVideoSource::new(resolution, true), small, |_| {});
        let (tx, heard) = mpsc::channel();
        let asked = (out.size(), out.fps());
        out.resize(large, 30);
        out.on_resize(asked, move |size, fps| tx.send((size, fps)).unwrap());
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [(large, 30)]);
        out.resize(large, 30);
        assert!(heard.try_recv().is_err(), "the same");
        out.clone().resize(small, 60);
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [(small, 60)]);
    }

    #[tokio::test]
    async fn a_frame_is_kept_to_be_sent_again_only_while_what_it_shows_is_in_sight() {
        let size = FrameSize {
            width: 64,
            height: 36,
        };
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        let turns = Turns::default();
        let turn = turns.first(|| true);
        let source = NativeVideoSource::new(resolution, true);
        let out = FrameOut::new(source, size, |_| {}).in_turn(turn);
        let frame = || out.frame(I420Buffer::new(size.width, size.height));
        frame();
        assert!(!turns.keeps_one(), "nobody said that it's in sight");
        out.may_rest(true);
        assert!(!turns.keeps_one(), "nor is one from before kept then");
        frame();
        assert!(turns.keeps_one());
        // As its window is minimised, and while that still moves.
        out.may_rest(false);
        assert!(!turns.keeps_one());
        frame();
        assert!(!turns.keeps_one());
        out.may_rest(true);
        frame();
        assert!(turns.keeps_one(), "back again");
    }

    /// A video source needs a runtime.
    #[tokio::test]
    async fn our_own_windows_coming_into_a_share_later_are_said_once_each_way() {
        let size = FrameSize {
            width: 640,
            height: 360,
        };
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        let (said, heard) = mpsc::channel();
        let out = FrameOut::new(NativeVideoSource::new(resolution, true), size, |_| {})
            .with_own_windows(false, move |shows| said.send(shows).unwrap());
        // A look finds one that couldn't be left out, and later that it closed.
        for shows in [false, true, true, false] {
            out.shows_this_app(shows);
        }
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [true, false]);
    }
}
