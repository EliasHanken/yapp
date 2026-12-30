//! The SDK's desktop capturer (libwebrtc's): what the app shares with on Windows and
//! Linux. Windows Graphics Capture there (DXGI duplication as a fallback for screens);
//! PipeWire or X11 on Linux. It builds on macOS too, where the app uses our own
//! ScreenCaptureKit code instead ([`super::mac`]: the SDK's window capturer there is the
//! old CGWindowList one, slower and costlier, docs/research/screen-capture.md §4).
//!
//! It is pull-based: a thread of its own asks for a frame at the share's frame rate.
//! Frames arrive as BGRA in memory and are converted to I420 here, on that thread
//! (libyuv), then scaled down if the source grew past the share's size.
//!
//! Under Wayland capture goes through the desktop portal, which lists nothing: there
//! only [`ShareTarget::SystemPicker`] shares, and the portal's own picker opens when
//! the person starts it.
//!
//! On Windows this app's own windows are left out of a screen shared, by Windows itself
//! ([`super::leave_out`]), unless you'd rather have them in it. On Linux a screen includes
//! them: X11 copies what is on it, and the portal has no option to leave a window out. So
//! the app doesn't draw a screen shared with them, nor what the portal picked (it may be
//! one), for you ([`shows_this_app`]).
//!
//! The sound of what's shared is no part of it: on Windows our own code captures that
//! (`super::win_sound`), on Linux nothing does yet.
//!
//! Not yet run on Windows or Linux: the first measurements belong to #25 and #26
//! (frame rate and CPU at 1080p60, and the watcher's H.264 decoder).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::desktop_capturer::{
    CaptureError as SdkError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
    DesktopFrame,
};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::prelude::I420Buffer;
use yapp_client_core::call::{
    CaptureEnd, PICK_WAIT, SharePicking, ShareSource, ShareSupport, ShareTarget,
};

#[cfg(target_os = "windows")]
use yapp_client_core::call::{OnlySoundSupport, ProgramSound};

#[cfg(target_os = "windows")]
use super::SoundSource;
use super::{
    Capture, CaptureError, FrameOut, FrameSize, NoAnswer, OpenSource, ScreenSource, ShareSound,
    StopOnDrop, answer_unless_called_off, fit_within,
};

/// How long finding the source and its first frame may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// Between asks for the first frame (Windows Graphics Capture has none at once).
const PROBE_EVERY: Duration = Duration::from_millis(20);
/// Between looks for windows of ours opened during a share, to leave them out too: one
/// is in the share no longer than this.
const LOOK_AGAIN_EVERY: Duration = Duration::from_millis(100);

/// What to capture, as the capturer takes it.
#[derive(Debug, PartialEq)]
enum Wanted {
    /// A window or screen from the capturer's source list.
    Source(DesktopCaptureSourceType, u64),
    /// Whatever the person picks in the desktop portal (Linux under Wayland).
    Picker,
}

/// What `target` means here; `portal` says whether capture goes through the desktop
/// portal, which lists nothing and shows its own picker instead.
fn wanted(target: ShareTarget, portal: bool) -> Result<Wanted, CaptureError> {
    match (target, portal) {
        (ShareTarget::Window(id), false) => {
            Ok(Wanted::Source(DesktopCaptureSourceType::Window, id))
        }
        (ShareTarget::Screen(id), false) => {
            Ok(Wanted::Source(DesktopCaptureSourceType::Screen, id))
        }
        (ShareTarget::SystemPicker, true) => Ok(Wanted::Picker),
        (ShareTarget::Window(_) | ShareTarget::Screen(_), true) => Err(CaptureError::Failed(
            "under Wayland, pick what to share in the system's picker".into(),
        )),
        (ShareTarget::SystemPicker, false) => Err(CaptureError::Failed(
            "there's no system picker to share with here".into(),
        )),
    }
}

/// How the person picks what to share, with `sound` or not; `portal` as for [`wanted`].
fn support(portal: bool, sound: bool) -> ShareSupport {
    ShareSupport {
        picking: match portal {
            true => SharePicking::System,
            false => SharePicking::List,
        },
        system_audio: sound,
        // Our own picker closes; the portal's request ends with its capturer. (Not yet
        // seen on screen under Wayland.)
        picker_closes: true,
        leaves_app_out: can_leave_app_out(),
    }
}

/// What the app's own picker offers, from the capturer's lists of `windows` and
/// `screens` (each an id and a title, in the capturer's order): windows by title (one
/// without a title can't be told apart from the others, so it's left out), then screens
/// by name, or numbered where they have none.
fn offered(windows: Vec<(u64, String)>, screens: Vec<(u64, String)>) -> Vec<ShareSource> {
    let windows = windows.into_iter().filter_map(|(id, title)| {
        let title = title.trim();
        (!title.is_empty()).then(|| ShareSource {
            target: ShareTarget::Window(id),
            title: title.to_owned(),
        })
    });
    let screens = screens.into_iter().enumerate().map(|(n, (id, title))| {
        let title = match title.trim() {
            "" => format!("Screen {}", n + 1),
            named => named.to_owned(),
        };
        ShareSource {
            target: ShareTarget::Screen(id),
            title,
        }
    });
    windows.chain(screens).collect()
}

/// The capturer's list of `kind`: each source's id and title. Listing reads only names,
/// never pictures.
fn listed(kind: DesktopCaptureSourceType) -> Vec<(u64, String)> {
    let mut options = DesktopCapturerOptions::new(kind);
    // Never used on macOS (the app lists nothing there), but never a picker either.
    #[cfg(target_os = "macos")]
    options.set_sck_system_picker(false);
    options.set_include_cursor(false);
    DesktopCapturer::new(options)
        .map(|capturer| {
            (capturer.get_source_list().into_iter())
                .map(|s| (s.id(), s.title()))
                .collect()
        })
        .unwrap_or_default()
}

/// Captures with the SDK's desktop capturer.
#[derive(Debug, Default, Clone, Copy)]
pub struct DesktopCapture;

impl ScreenSource for DesktopCapture {
    fn support(&self) -> ShareSupport {
        support(under_wayland(), can_share_sound())
    }

    fn sources(&self) -> Result<Vec<ShareSource>, CaptureError> {
        // The portal lists nothing: its own picker opens when a share starts.
        if under_wayland() {
            return Ok(Vec::new());
        }
        Ok(offered(
            listed(DesktopCaptureSourceType::Window),
            listed(DesktopCaptureSourceType::Screen),
        ))
    }

    fn open(
        &self,
        target: ShareTarget,
        hide_app: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        // The capturer lives on its own thread from start to end: libwebrtc calls back
        // on the thread that asks for frames, and the capturer isn't `Send`.
        let leave_out = hide_app && can_leave_app_out() && can_be_without_us(target);
        let (opened, open) = mpsc::channel();
        let (start, starting) = mpsc::channel();
        let called_off = Arc::new(AtomicBool::new(false));
        let gave_up = called_off.clone();
        std::thread::Builder::new()
            .name("yapp-desktop-capture".into())
            .spawn(move || run(target, leave_out, &opened, &starting, &gave_up))
            .map_err(|e| CaptureError::Failed(format!("couldn't start capturing: {e}")))?;
        // The portal's picker waits for the person; anything else answers quickly.
        let timeout = match target {
            ShareTarget::SystemPicker => PICK_WAIT + OPEN_TIMEOUT,
            ShareTarget::Window(_) | ShareTarget::Screen(_) => OPEN_TIMEOUT,
        };
        let found = match answer_unless_called_off(&open, wanted, timeout) {
            Ok(found) => found?,
            Err(NoAnswer::CalledOff) => {
                // The capturer's thread stops looking and ends.
                called_off.store(true, Ordering::SeqCst);
                return Err(CaptureError::Cancelled);
            }
            Err(NoAnswer::TimedOut) => {
                called_off.store(true, Ordering::SeqCst);
                return Err(CaptureError::Failed("the capturer didn't start".into()));
            }
        };
        Ok(Box::new(Opened {
            target,
            size: found.size,
            start,
            shows_this_app: found.shows_this_app,
            leaves_app_out: leave_out,
            sound: can_share_sound().then(|| sound_of(target)).flatten(),
        }))
    }

    #[cfg(target_os = "windows")]
    fn programs_support(&self) -> OnlySoundSupport {
        match can_share_sound() {
            true => OnlySoundSupport::Here,
            false => OnlySoundSupport::NotHere(
                "Sharing only a program's sound needs Windows 10 version 2004 or later.".into(),
            ),
        }
    }

    #[cfg(target_os = "windows")]
    fn programs(&self) -> Result<Vec<ProgramSound>, CaptureError> {
        super::win_sound::programs()
    }

    #[cfg(target_os = "windows")]
    fn program_sound(&self, id: u64) -> Option<Arc<dyn SoundSource>> {
        can_share_sound().then(|| super::win_sound::program_sound(id))
    }
}

/// Whether the sound of what's shared can go with it here.
fn can_share_sound() -> bool {
    #[cfg(target_os = "windows")]
    return super::win_sound::supported();
    #[cfg(not(target_os = "windows"))]
    false
}

/// The sound that can go with `target`.
fn sound_of(target: ShareTarget) -> Option<ShareSound> {
    #[cfg(target_os = "windows")]
    return super::win_sound::sound_of(target);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target;
        None
    }
}

/// Whether this system can leave this app's own windows out of a screen it captures.
fn can_leave_app_out() -> bool {
    #[cfg(target_os = "windows")]
    return super::leave_out::windows::supported();
    #[cfg(not(target_os = "windows"))]
    false
}

/// Whether sharing `target` here captures this app's own windows too, `left_out` if they
/// were taken out of the screen. `is_ours` says whether a window, by its id, is this app's;
/// one that can't be told counts as so.
fn shows_this_app(
    target: ShareTarget,
    left_out: bool,
    is_ours: impl Fn(u64) -> Option<bool>,
) -> bool {
    match target {
        ShareTarget::Screen(_) => !left_out,
        ShareTarget::SystemPicker => true,
        ShareTarget::Window(id) => is_ours(id).unwrap_or(true),
    }
}

/// Whether the window `id` is this app's; `None` if Windows doesn't say. On Linux nothing
/// here asks whose a window is: it counts as another's.
fn is_ours(id: u64) -> Option<bool> {
    #[cfg(target_os = "windows")]
    return super::leave_out::windows::is_ours(id);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = id;
        Some(false)
    }
}

/// Whether this app's own windows can be taken out of `target`: only out of a screen picked
/// by its id. The portal has no way to, and a window is just that window.
fn can_be_without_us(target: ShareTarget) -> bool {
    matches!(target, ShareTarget::Screen(_))
}

/// Whether a window this app opens while `target` is shared may be captured: on a screen,
/// always counted as so.
fn may_show_new_windows(target: ShareTarget) -> bool {
    match target {
        ShareTarget::Screen(_) | ShareTarget::SystemPicker => true,
        ShareTarget::Window(_) => false,
    }
}

/// This app's own windows kept out of the screen being shared, where the system can.
struct WithoutUs {
    #[cfg(target_os = "windows")]
    left_out: Option<super::leave_out::LeftOut<'static, super::leave_out::windows::ThisProcess>>,
}

impl WithoutUs {
    /// `leave_out`: a screen is shared, and you want them out of it.
    fn sharing(leave_out: bool) -> Self {
        #[cfg(not(target_os = "windows"))]
        let _ = leave_out;
        WithoutUs {
            #[cfg(target_os = "windows")]
            left_out: leave_out
                .then(super::leave_out::windows::leave_out)
                .flatten(),
        }
    }

    /// Leave out windows opened since, too. Whether none of ours is captured.
    fn look_again(&self) -> bool {
        #[cfg(target_os = "windows")]
        return self.left_out.as_ref().is_some_and(|o| o.look_again());
        #[cfg(not(target_os = "windows"))]
        false
    }
}

/// What the capturer's thread found.
struct Found {
    size: FrameSize,
    shows_this_app: bool,
}

/// Starts capture on the capturer's thread; dropped unstarted, the thread ends.
struct Opened {
    target: ShareTarget,
    size: FrameSize,
    start: mpsc::Sender<(FrameOut, Arc<AtomicBool>)>,
    shows_this_app: bool,
    leaves_app_out: bool,
    sound: Option<ShareSound>,
}

impl OpenSource for Opened {
    fn size(&self) -> FrameSize {
        self.size
    }

    fn shows_this_app(&self) -> bool {
        self.shows_this_app
    }

    fn leaves_app_out(&self) -> bool {
        self.leaves_app_out
    }

    fn may_show_new_windows(&self) -> bool {
        may_show_new_windows(self.target)
    }

    fn sound(&self) -> Option<ShareSound> {
        self.sound.clone()
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        self.start
            .send((out, stop.clone()))
            .map_err(|_| CaptureError::Failed("the capturer stopped".into()))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

/// What the capturer's callback and its thread share.
#[derive(Default)]
struct Shared {
    /// The source's size, from its first frame.
    size: Option<FrameSize>,
    /// Where frames go, once started.
    out: Option<FrameOut>,
    /// The capturer can't go on (the window closed).
    gone: bool,
}

/// The capturer's thread: find `target`, say what it is on `opened`, then capture once
/// told to on `start`, until stopped. `leave_out`: without this app's own windows.
fn run(
    target: ShareTarget,
    leave_out: bool,
    opened: &mpsc::Sender<Result<Found, CaptureError>>,
    start: &mpsc::Receiver<(FrameOut, Arc<AtomicBool>)>,
    called_off: &AtomicBool,
) {
    let wanted = match wanted(target, under_wayland()) {
        Ok(wanted) => wanted,
        Err(e) => {
            let _ = opened.send(Err(e));
            return;
        }
    };
    let kind = match wanted {
        Wanted::Source(kind, _) => kind,
        // Windows and screens alike: the portal asks which.
        #[cfg(target_os = "linux")]
        Wanted::Picker => DesktopCaptureSourceType::Generic,
        #[cfg(not(target_os = "linux"))]
        Wanted::Picker => unreachable!("the portal is Linux's"),
    };
    let mut options = DesktopCapturerOptions::new(kind);
    options.set_include_cursor(true);
    // The system picker is slice 3's, through our own code; here sources come by id.
    #[cfg(target_os = "macos")]
    options.set_sck_system_picker(false);
    let Some(mut capturer) = DesktopCapturer::new(options) else {
        let _ = opened.send(Err(CaptureError::Failed(
            "this system can't capture windows or screens".into(),
        )));
        return;
    };
    let source = match wanted {
        // Only the source asked for is looked at; nothing else in the list is kept.
        Wanted::Source(_, id) => {
            let found = capturer
                .get_source_list()
                .into_iter()
                .find(|s| s.id() == id);
            let Some(source) = found else {
                let _ = opened.send(Err(CaptureError::NotFound));
                return;
            };
            Some(source)
        }
        // Starting shows the portal's picker (its D-Bus answers come on the SDK's GLib
        // main loop, the `glib-main-loop` feature).
        Wanted::Picker => None,
    };
    // Before the first frame, and until this thread ends, however it does.
    let without_us = WithoutUs::sharing(leave_out);
    without_us.look_again();
    let shared = Arc::new(Mutex::new(Shared::default()));
    let on_frame = shared.clone();
    capturer.start_capture(source, move |result| {
        let mut shared = on_frame.lock().unwrap_or_else(|p| p.into_inner());
        captured(&mut shared, result);
    });

    let lock = || shared.lock().unwrap_or_else(|p| p.into_inner());
    let deadline = Instant::now()
        + match wanted {
            Wanted::Source(..) => OPEN_TIMEOUT,
            Wanted::Picker => PICK_WAIT,
        };
    let size = loop {
        capturer.capture_frame();
        let now = lock();
        if let Some(size) = now.size {
            break Ok(size);
        }
        if now.gone {
            break Err(match wanted {
                Wanted::Source(..) => CaptureError::NotFound,
                // The person closed the picker.
                Wanted::Picker => CaptureError::Cancelled,
            });
        }
        drop(now);
        if called_off.load(Ordering::SeqCst) {
            break Err(CaptureError::Cancelled);
        }
        if Instant::now() >= deadline {
            break Err(CaptureError::Failed("no picture came from it".into()));
        }
        std::thread::sleep(PROBE_EVERY);
    };
    let found = size.map(|size| Found {
        size,
        shows_this_app: shows_this_app(target, without_us.look_again(), is_ours),
    });
    let failed = found.is_err();
    if opened.send(found).is_err() || failed {
        return;
    }
    let Ok((out, stop)) = start.recv() else {
        return;
    };
    // Also when a look fails later: the app then stops drawing the share for you.
    let look_again = |out: &FrameOut| {
        out.shows_this_app(shows_this_app(target, without_us.look_again(), is_ours));
    };
    look_again(&out);
    let every = Duration::from_secs(1) / out.fps();
    lock().out = Some(out);

    let mut next = Instant::now();
    let mut looked = next;
    while !stop.load(Ordering::SeqCst) {
        if looked.elapsed() >= LOOK_AGAIN_EVERY {
            if let Some(out) = &lock().out {
                look_again(out);
            }
            looked = Instant::now();
        }
        // Grabs and calls back before returning.
        capturer.capture_frame();
        if lock().gone {
            return;
        }
        next += every;
        match next.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None => next = Instant::now(),
        }
    }
}

/// Whether capture goes through the desktop portal: Linux under Wayland, as libwebrtc
/// decides it.
fn under_wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// One answer from the capturer: note its size, and send it on once started.
fn captured(shared: &mut Shared, result: Result<DesktopFrame, SdkError>) {
    let frame = match result {
        Ok(frame) => frame,
        // Nothing new yet, or a hiccup: the next ask may bring one.
        Err(SdkError::Temporary) => return,
        // The window closed or the screen went: it won't come back.
        Err(SdkError::Permanent) => {
            shared.gone = true;
            if let Some(out) = &shared.out {
                out.ended(CaptureEnd::SourceClosed);
            }
            return;
        }
    };
    let (Ok(width), Ok(height)) = (u32::try_from(frame.width()), u32::try_from(frame.height()))
    else {
        return;
    };
    if width < 2 || height < 2 {
        return;
    }
    shared.size.get_or_insert(FrameSize { width, height });
    let Some(out) = &shared.out else {
        return;
    };
    // A new buffer each frame: libwebrtc keeps a reference to the one sent, and the
    // encoder may still be reading it while the next frame is captured.
    let mut buffer = I420Buffer::new(width, height);
    let (stride_y, stride_u, stride_v) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    // libwebrtc's desktop frames are BGRA in memory, which libyuv calls ARGB.
    yuv_helper::argb_to_i420(
        frame.data(),
        frame.stride(),
        y,
        stride_y,
        u,
        stride_u,
        v,
        stride_v,
        width as i32,
        height as i32,
    );
    let fit = fit_within(FrameSize { width, height }, out.size());
    if fit.width == width && fit.height == height {
        out.frame(buffer);
    } else {
        out.frame(buffer.scale(fit.width as i32, fit.height as i32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_shows_this_app_unless_its_windows_were_left_out() {
        let shows = |target, left_out| shows_this_app(target, left_out, |_| Some(false));
        assert!(shows(ShareTarget::Screen(0), false));
        assert!(!shows(ShareTarget::Screen(0), true));
        assert!(
            shows(ShareTarget::SystemPicker, false),
            "the portal may pick a screen"
        );
    }

    #[test]
    fn a_window_shows_this_app_if_its_ours_or_nobody_can_tell() {
        let whose = |id| match id {
            11 => Some(true),
            12 => Some(false),
            _ => None,
        };
        let shows = |id| shows_this_app(ShareTarget::Window(id), false, whose);
        assert!(shows(11), "ours");
        assert!(!shows(12), "another program's");
        assert!(shows(13), "can't be told");
    }

    #[test]
    fn only_a_screen_picked_by_its_id_can_be_without_this_app() {
        assert!(can_be_without_us(ShareTarget::Screen(0)));
        assert!(
            !can_be_without_us(ShareTarget::SystemPicker),
            "the portal's"
        );
        assert!(!can_be_without_us(ShareTarget::Window(11)));
    }

    #[test]
    fn a_window_of_ours_opened_during_a_screen_share_counts_as_seen() {
        assert!(may_show_new_windows(ShareTarget::Screen(0)));
        assert!(may_show_new_windows(ShareTarget::SystemPicker));
        assert!(!may_show_new_windows(ShareTarget::Window(11)));
    }

    #[test]
    fn under_wayland_the_system_picks_and_elsewhere_the_app_lists() {
        assert_eq!(support(true, false).picking, SharePicking::System);
        assert_eq!(support(false, false).picking, SharePicking::List);
    }

    #[test]
    fn it_says_whether_sound_can_go_along() {
        assert!(!support(false, false).system_audio);
        assert!(support(false, true).system_audio);
    }

    #[test]
    fn the_picker_offers_titled_windows_then_screens_by_name_or_number() {
        let windows = vec![
            (11, "Notes".to_owned()),
            (12, "  ".to_owned()),
            (13, String::new()),
            (14, " Budget.ods ".to_owned()),
        ];
        let screens = vec![
            (0, String::new()),
            (1, "DELL U2720Q".to_owned()),
            (2, String::new()),
        ];
        let offered = offered(windows, screens);
        let seen: Vec<_> = offered
            .iter()
            .map(|s| (s.target, s.title.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (ShareTarget::Window(11), "Notes"),
                (ShareTarget::Window(14), "Budget.ods"),
                (ShareTarget::Screen(0), "Screen 1"),
                (ShareTarget::Screen(1), "DELL U2720Q"),
                (ShareTarget::Screen(2), "Screen 3"),
            ],
            "a window without a title can't be told apart from the others: left out"
        );
    }

    #[test]
    fn under_wayland_only_the_picker_shares() {
        let window = ShareTarget::Window(7);
        assert_eq!(
            wanted(window, false),
            Ok(Wanted::Source(DesktopCaptureSourceType::Window, 7))
        );
        assert_eq!(
            wanted(ShareTarget::Screen(1), false),
            Ok(Wanted::Source(DesktopCaptureSourceType::Screen, 1))
        );
        assert!(
            matches!(wanted(window, true), Err(CaptureError::Failed(_))),
            "an id means nothing to the portal: no picker opens for it"
        );
        assert_eq!(wanted(ShareTarget::SystemPicker, true), Ok(Wanted::Picker));
        assert!(
            matches!(
                wanted(ShareTarget::SystemPicker, false),
                Err(CaptureError::Failed(_))
            ),
            "no system picker here"
        );
    }
}
