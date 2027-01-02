//! Our own ScreenCaptureKit capture, what the app shares with on macOS (from the spike,
//! docs/research/screen-capture.md). An `SCStream` delivers IOSurface-backed NV12
//! (`420f`) `CVPixelBuffer`s, which go to libwebrtc as native buffers and from there to
//! VideoToolbox's H.264 encoder: no copy and no conversion on the CPU. libwebrtc 0.5's
//! own window capturer on macOS is the older CGWindowList one, which grabs BGRA on the
//! CPU and cost more on every count in the spike.
//!
//! Permission: a window of this process needs none (macOS 14.4's
//! `getCurrentProcessShareableContent`). Anything else needs Screen Recording; it is
//! looked for only when already granted (`CGPreflightScreenCaptureAccess`, which never
//! prompts), and refused with [`CaptureError::NotPermitted`] otherwise. What the app
//! shares with is the system's own picker (`SCContentSharingPicker`, [`pick`]), which
//! needs no permission: the person's choice in it is the permission.
//!
//! While a share runs, App Nap is held off ([`KeepAwake`]): with the app hidden, macOS slowed
//! a sharing process to about 8 frames a second after ~28 s.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained, run_on_main};
use livekit::webrtc::video_frame::native::NativeBuffer;
use objc2::rc::{Retained, Weak};
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, Message as _, define_class, msg_send};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGPreflightScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSError, NSObject, NSObjectProtocol, NSOperatingSystemVersion,
    NSProcessInfo, NSString,
};
use objc2_screen_capture_kit::{
    SCContentFilter, SCContentSharingPicker, SCContentSharingPickerConfiguration,
    SCContentSharingPickerMode, SCContentSharingPickerObserver, SCDisplay, SCFrameStatus,
    SCShareableContent, SCShareableContentStyle, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamErrorCode, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};
use yapp_client_core::call::{
    CaptureEnd, OnlySoundSupport, PICK_WAIT, ProgramSound, SharePicking, ShareSupport, ShareTarget,
    SoundOf,
};

use super::mac_programs;
use super::mac_running::{self, Known, LetGo};
use super::mac_sound::FilterSound;
use super::{
    Capture, CaptureError, FrameOut, FrameSize, NoAnswer, OpenSource, ScreenSource, ShareSound,
    SoundSource, answer_unless_called_off, fit_within,
};

/// `'420f'`: NV12, full range, which both VideoToolbox and GPUI's `surface` take as is.
const NV12_FULL_RANGE: u32 = u32::from_be_bytes(*b"420f");
/// Frames ScreenCaptureKit may hold for us before dropping: the spike's 5, 2 more for your
/// own share drawn in the app, which holds the frame waiting to be drawn and the one on
/// screen, and the last one, kept to be sent again (`crate::share::resting`). All are its own
/// surfaces, not copies; at most 8.
const QUEUE_DEPTH: isize = 8;
/// ScreenCaptureKit answers within a moment; past this it won't.
pub(super) const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Captures with ScreenCaptureKit (macOS 14.4 and later).
#[derive(Debug, Default, Clone, Copy)]
pub struct ScreenCaptureKit;

/// What sharing is here: the system's picker, on a macOS `recent_enough` for our
/// capture (14.4, for this process's own windows without permission). `leaves_app_out`:
/// on one that lets us take those out of a display picked there (15.2,
/// [`leaving_us_out`]). The sound of what's shared can go with it
/// ([`mac_sound`](super::mac_sound)).
fn support(recent_enough: bool, leaves_app_out: bool) -> ShareSupport {
    match recent_enough {
        true => ShareSupport {
            picking: SharePicking::System,
            system_audio: true,
            // `SCContentSharingPicker` has no way to dismiss it (see `Waiting`).
            picker_closes: false,
            leaves_app_out,
        },
        false => ShareSupport::unavailable("Sharing needs macOS 14.4 or later."),
    }
}

pub(super) fn at_least(major: isize, minor: isize) -> bool {
    let version = NSOperatingSystemVersion {
        majorVersion: major,
        minorVersion: minor,
        patchVersion: 0,
    };
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(version)
}

/// Whether the sound of one program can be shared, on a macOS `recent_enough` for it: 14.4, as
/// for [`support`], though the taps are there from 14.2 ([`mac_programs`]).
fn programs_support(recent_enough: bool) -> OnlySoundSupport {
    match recent_enough {
        true => OnlySoundSupport::Here,
        false => OnlySoundSupport::NotHere("Sharing only sound needs macOS 14.4 or later.".into()),
    }
}

impl ScreenSource for ScreenCaptureKit {
    fn support(&self) -> ShareSupport {
        support(at_least(14, 4), at_least(15, 2))
    }

    fn open(
        &self,
        target: ShareTarget,
        hide_app: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        if !at_least(14, 4) {
            return Err(CaptureError::Failed(
                "sharing needs macOS 14.4 or later".into(),
            ));
        }
        let (filter, left_out) = match target {
            ShareTarget::Window(id) => (window_filter(id)?, false),
            ShareTarget::Screen(id) => screen_filter(id, hide_app)?,
            ShareTarget::SystemPicker => leaving_us_out(pick(wanted)?, hide_app)?,
        };
        // SAFETY: a class method of ScreenCaptureKit (macOS 14+) on a valid filter.
        let info = unsafe { SCShareableContent::infoForFilter(&filter) };
        // SAFETY: plain getters on the object just returned.
        let (rect, scale) = unsafe { (info.contentRect(), f64::from(info.pointPixelScale())) };
        let size =
            in_pixels(rect.size.width, rect.size.height, scale).ok_or(CaptureError::NotFound)?;
        let window = match target {
            ShareTarget::Window(id) => u32::try_from(id).ok(),
            ShareTarget::SystemPicker => picked_window(&filter),
            ShareTarget::Screen(_) => None,
        };
        // SAFETY: a plain getter on a filter ScreenCaptureKit gave us.
        let style = unsafe { filter.style() };
        let display = may_be_a_display(style);
        let whole =
            style == SCShareableContentStyle::Display || matches!(target, ShareTarget::Screen(_));
        let ours = window.is_some_and(is_ours);
        let shows_this_app = shows_us(display, left_out, ours);
        let sound = sound_of(display, window, ours, || app_of(&filter));
        Ok(Box::new(Opened {
            filter,
            size,
            window,
            whole,
            shows_this_app,
            leaves_app_out: display && left_out,
            sound,
        }))
    }

    fn programs_support(&self) -> OnlySoundSupport {
        programs_support(at_least(14, 4))
    }

    fn programs(&self) -> Result<Vec<ProgramSound>, CaptureError> {
        match self.programs_support() {
            OnlySoundSupport::Here => Ok(mac_programs::playing()),
            OnlySoundSupport::NotHere(why) => Err(CaptureError::Failed(why)),
        }
    }

    fn program_sound(&self, id: u64) -> Option<Arc<dyn SoundSource>> {
        let here = self.programs_support() == OnlySoundSupport::Here;
        here.then(|| mac_programs::sound_of(id))
    }
}

/// What the person picked in the system's picker, on its way to our thread.
struct Picked(Retained<SCContentFilter>);

// SAFETY: an SCContentFilter is immutable once made, and ScreenCaptureKit takes it on any
// thread.
unsafe impl Send for Picked {}
unsafe impl Sync for Picked {}

/// The system picker's answer.
enum Answer {
    Picked(Picked),
    /// Closed without a choice.
    Cancelled,
    Failed(String),
}

/// Show macOS's own picker (`SCContentSharingPicker`) and wait for the person's choice:
/// one window or one whole display (M2b decision 2), this app's own windows still on it
/// ([`leaving_us_out`] takes them out). ScreenCaptureKit captures what they pick without
/// Screen Recording permission, and nothing is listed or captured before they choose.
///
/// The picker is AppKit UI, so it is shown from the main thread, whose run loop GPUI
/// runs; this thread only waits for the answer, until the share is no longer `wanted`.
/// The app can't close the picker, so the person answers or cancels it there.
fn pick(wanted: &dyn Fn() -> bool) -> Result<Retained<SCContentFilter>, CaptureError> {
    let (tx, rx) = mpsc::channel();
    run_on_main(move |_| {
        OBSERVER.with(|observer| {
            let is_new = observer.get().is_none();
            let observer = observer.get_or_init(PickerObserver::new);
            let opens = observer.waiting().ask(tx);
            // SAFETY: the shared picker and a fresh configuration, used as documented, on
            // the main thread; the observer lives in `OBSERVER` for good.
            unsafe {
                let picker = SCContentSharingPicker::sharedPicker();
                if is_new {
                    // For good: macOS may mean a share that runs whenever it likes.
                    picker.addObserver(ProtocolObject::from_ref(&**observer));
                }
                if opens {
                    set_up(&picker);
                    picker.setActive(true);
                }
                picker.present();
            }
        });
    });
    // Called off or given up, the picker stays open (macOS can't close it), and active
    // until it answers: that answer finds nobody waiting and is thrown
    // away (`Waiting`), so it never starts a share.
    let answer = answer_unless_called_off(&rx, wanted, PICK_WAIT);
    drop(rx);
    match answer {
        Ok(Answer::Picked(Picked(filter))) => Ok(filter),
        Ok(Answer::Cancelled) | Err(NoAnswer::CalledOff) => Err(CaptureError::Cancelled),
        Ok(Answer::Failed(why)) => Err(CaptureError::Failed(why)),
        Err(NoAnswer::TimedOut) => Err(CaptureError::Failed(
            "nothing was picked in the system's picker".into(),
        )),
    }
}

/// What the system's picker offers, each time it opens.
fn set_up(picker: &SCContentSharingPicker) {
    // SAFETY: plain setters on a fresh configuration and on the picker.
    unsafe {
        let config = SCContentSharingPickerConfiguration::<objc2::runtime::AnyObject>::new();
        config.setAllowedPickerModes(
            SCContentSharingPickerMode::SingleWindow | SCContentSharingPickerMode::SingleDisplay,
        );
        // What a share shows is changed in YAPP, never from the menu bar.
        config.setAllowsChangingSelectedContent(false);
        picker.setDefaultConfiguration(&config);
        // One, unless it's said: with a share on, macOS then shows that one with only Stop, and
        // nothing to pick. How many there may be is for YAPP to say.
        picker.setMaximumStreamCount(None);
    }
}

/// Whether a filter of this `style` counts as a whole display: anything but one window,
/// also a style macOS gives no name.
fn may_be_a_display(style: SCShareableContentStyle) -> bool {
    style != SCShareableContentStyle::Window
}

/// Whether what a filter captures may include this app's own windows: a whole `display`
/// that this app wasn't `left_out` of, or a window that is `ours`.
fn shows_us(display: bool, left_out: bool, ours: bool) -> bool {
    (display && !left_out) || ours
}

/// Whether window `id` is one of this app's own (asking needs no permission).
fn is_ours(id: u32) -> bool {
    let Ok(own) = shareable(Shareable::ThisProcess) else {
        return false;
    };
    let pid = std::process::id() as i32;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    unsafe { own.windows() }.iter().any(|w| unsafe {
        w.windowID() == id
            && w.owningApplication()
                .is_some_and(|app| app.processID() == pid)
    })
}

/// Whether a filter from the system's picker is rebuilt to leave this app's windows out:
/// only when you want that (`hide_app`), only a whole display (a window is just that
/// window), and only where macOS says which display a filter holds (`includedDisplays`, 15.2).
fn leave_us_out(hide_app: bool, is_display: bool, says_which: bool) -> bool {
    hide_app && is_display && says_which
}

/// `filter` as picked in the system's picker, but with `hide_app` a whole display without this app's
/// windows, as a screen shared by id is ([`screen_filter`]): your messages and the share
/// you are watching (which would show itself, smaller and smaller) don't go out. Before
/// macOS 15.2 a filter doesn't say which display it holds, so it is shared as picked,
/// this app's windows included. Also says whether this app was left out.
fn leaving_us_out(
    filter: Retained<SCContentFilter>,
    hide_app: bool,
) -> Result<(Retained<SCContentFilter>, bool), CaptureError> {
    // SAFETY: a plain getter on a filter ScreenCaptureKit gave us.
    let is_display = unsafe { filter.style() } == SCShareableContentStyle::Display;
    if !leave_us_out(hide_app, is_display, at_least(15, 2)) {
        return Ok((filter, false));
    }
    // SAFETY: `includedDisplays` exists from macOS 15.2, checked above.
    let Some(display) = (unsafe { filter.includedDisplays() }).firstObject() else {
        return Ok((filter, false));
    };
    without_us(&display)
}

/// All of `display` but this app's windows, and whether this app was left out: with every
/// window it has or opens, not only those on screen now.
fn without_us(display: &SCDisplay) -> Result<(Retained<SCContentFilter>, bool), CaptureError> {
    // This process's own content needs no permission.
    let own = shareable(Shareable::ThisProcess)?;
    let pid = std::process::id() as i32;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let ours: Vec<_> = unsafe { own.applications() }
        .iter()
        .filter(|app| unsafe { app.processID() } == pid)
        .collect();
    // SAFETY: standard initialisers with a display and this app (or its windows) as
    // ScreenCaptureKit gave them.
    Ok(unsafe {
        if ours.is_empty() {
            // Not listed as an application: leave out the windows it has now.
            let windows: Vec<_> = own.windows().iter().collect();
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                display,
                &NSArray::from_retained_slice(&windows),
            );
            (filter, false)
        } else {
            let filter = SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                display,
                &NSArray::from_retained_slice(&ours),
                &NSArray::new(),
            );
            (filter, true)
        }
    })
}

/// The window picked in the system's picker, to notice when it closes. macOS says
/// which window a filter holds only from 15.2; before that a closed window's share
/// stays on its last picture until stopped.
fn picked_window(filter: &SCContentFilter) -> Option<u32> {
    // SAFETY: plain getters on a filter ScreenCaptureKit gave us; `includedWindows`
    // exists from macOS 15.2, which is checked first.
    unsafe {
        if filter.style() != SCShareableContentStyle::Window || !at_least(15, 2) {
            return None;
        }
        let windows = filter.includedWindows();
        tracing::info!(windows = windows.count(), "a window was picked");
        // Not a guess: with more than one it may be another that's shown.
        (windows.count() == 1).then_some(())?;
        windows.firstObject().map(|w| w.windowID())
    }
}

/// What the sound of a `display`, or else of `window`, which is `ours` or that of an `app`,
/// is of. Our own window has none: it would be the call itself. Nor has one that macOS
/// doesn't name ([`picked_window`]): nothing would notice it close, and its app would be
/// heard on.
fn sound_of(
    display: bool,
    window: Option<u32>,
    ours: bool,
    app: impl FnOnce() -> Option<String>,
) -> Option<SoundOf> {
    match (display, window) {
        (true, _) => Some(SoundOf::Computer),
        (false, Some(_)) if !ours => Some(SoundOf::App(app())),
        (false, _) => None,
    }
}

/// The name of the app whose window `filter` holds. macOS says which window that is only
/// from 15.2.
fn app_of(filter: &SCContentFilter) -> Option<String> {
    if !at_least(15, 2) {
        return None;
    }
    // SAFETY: plain getters on a filter ScreenCaptureKit gave us; `includedWindows` exists
    // from macOS 15.2, checked above.
    let name = unsafe {
        let window = filter.includedWindows().firstObject()?;
        window.owningApplication()?.applicationName().to_string()
    };
    Some(name.trim().to_owned()).filter(|name| !name.is_empty())
}

/// Who waits for the system's picker, kept on the main thread. macOS gives an app no way
/// to close the picker (`SCContentSharingPicker` has `present` and `active`, nothing
/// to dismiss it; `setActive(false)` leaves it on screen), so a share called off while
/// it is open leaves it there: it stays active until it answers or is
/// cancelled, and that answer is thrown away. A share asked for meanwhile takes over
/// the open picker.
#[derive(Debug)]
struct Waiting<T> {
    /// The share waiting for the answer; `None` once answered, or called off (then the
    /// receiver is gone and a send fails).
    waiter: Option<mpsc::Sender<T>>,
    /// Whether the picker is open, and so active.
    open: bool,
}

impl<T> Default for Waiting<T> {
    fn default() -> Self {
        Waiting {
            waiter: None,
            open: false,
        }
    }
}

impl<T> Waiting<T> {
    /// A share waits for the picker's answer at `waiter`. Returns whether the picker wasn't
    /// open yet.
    fn ask(&mut self, waiter: mpsc::Sender<T>) -> bool {
        self.waiter = Some(waiter);
        !std::mem::replace(&mut self.open, true)
    }

    /// The picker answered (or was cancelled): to the share waiting, if it still is.
    /// Returns whether it was waiting; an answer nobody waits for is thrown away. It's the
    /// waiting one's also if macOS names a share that runs already: it says no more after that.
    fn answer(&mut self, answer: T) -> bool {
        self.waiter
            .take()
            .is_some_and(|waiter| waiter.send(answer).is_ok())
    }

    /// Whether the picker is done with now: once answered, and no share asked again since.
    fn let_go(&mut self) -> bool {
        let now = self.open && self.waiter.is_none();
        if now {
            self.open = false;
        }
        now
    }
}

pub struct ObserverIvars {
    waiting: std::sync::Mutex<Waiting<Answer>>,
}

thread_local! {
    /// The one observer of the system's picker, made when first needed (main thread).
    static OBSERVER: std::cell::OnceCell<Retained<PickerObserver>> =
        const { std::cell::OnceCell::new() };
}

/// Done with the picker, if it has answered and no share asked since.
/// Main thread only.
fn let_go_of_picker() {
    OBSERVER.with(|observer| {
        let Some(observer) = observer.get() else {
            return;
        };
        if observer.waiting().let_go() {
            // SAFETY: the shared picker on the main thread.
            unsafe { SCContentSharingPicker::sharedPicker().setActive(false) };
        }
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappSharePickerObserver"]
    #[ivars = ObserverIvars]
    struct PickerObserver;

    unsafe impl NSObjectProtocol for PickerObserver {}

    unsafe impl SCContentSharingPickerObserver for PickerObserver {
        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        fn did_cancel(&self, _picker: &SCContentSharingPicker, stream: Option<&SCStream>) {
            self.answer(Answer::Cancelled, stream);
        }

        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        fn did_pick(
            &self,
            _picker: &SCContentSharingPicker,
            filter: &SCContentFilter,
            stream: Option<&SCStream>,
        ) {
            self.answer(Answer::Picked(Picked(filter.retain())), stream);
            if let Some(stream) = stream {
                // It would show what was picked for another, or what nobody picked in YAPP.
                mac_running::put_back(std::ptr::from_ref(stream) as usize);
            }
        }

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        fn did_fail(&self, error: &NSError) {
            self.answer(
                Answer::Failed(error.localizedDescription().to_string()),
                None,
            );
        }
    }
);

impl PickerObserver {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(ObserverIvars {
            waiting: std::sync::Mutex::new(Waiting::default()),
        });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Waiting<Answer>> {
        self.ivars()
            .waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// The picker's answer, to the share waiting if one still is, whichever stream it names;
    /// then the picker is done with.
    fn answer(&self, answer: Answer, named: Option<&SCStream>) {
        let waited = self.waiting().answer(answer);
        tracing::info!(
            waited,
            runs = named.is_some(),
            "the system's picker answered"
        );
        DispatchQueue::main().exec_async(let_go_of_picker);
    }
}

/// How often a shared window is looked for.
const WINDOW_CHECK: Duration = Duration::from_millis(500);

/// Ends the share once window `id` is gone, until the returned sender is dropped.
///
/// ScreenCaptureKit doesn't say when a captured window closes: the stream just stops
/// delivering frames (seen in tests/capture_mac.rs). So the window server is asked twice
/// a second whether the window still exists. That asks only for a window's existence,
/// which needs no permission and never prompts.
fn watch_window(id: u32, out: FrameOut) -> mpsc::Sender<()> {
    let (stop, stopped) = mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("yapp-share-window".into())
        .spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(WINDOW_CHECK) {
                if !window_exists(id) {
                    out.ended(CaptureEnd::SourceClosed);
                    return;
                }
            }
        })
        .map_err(|e| tracing::warn!("can't watch the shared window: {e}"))
        .ok();
    stop
}

fn window_exists(id: u32) -> bool {
    CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)
        .is_some_and(|windows| windows.count() > 0)
}

/// A size in points, in pixels: `None` when there is nothing to see (a window not on
/// screen yet, or minimised, has no size).
pub(super) fn in_pixels(width: f64, height: f64, scale: f64) -> Option<FrameSize> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let pixels = |points: f64| (points * scale).round().max(2.0) as u32;
    Some(FrameSize {
        width: pixels(width),
        height: pixels(height),
    })
}

/// The filter for window `id`: this process's own windows first, which need no
/// permission; others only with Screen Recording already granted.
fn window_filter(id: u64) -> Result<Retained<SCContentFilter>, CaptureError> {
    let pid = std::process::id() as i32;
    let own = shareable(Shareable::ThisProcess)?;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let ours = unsafe { own.windows() }.iter().find(|w| unsafe {
        u64::from(w.windowID()) == id
            && w.owningApplication()
                .is_some_and(|app| app.processID() == pid)
    });
    let window = match ours {
        Some(window) => window,
        None => {
            if !CGPreflightScreenCaptureAccess() {
                return Err(CaptureError::NotPermitted);
            }
            let all = shareable(Shareable::Everything)?;
            // SAFETY: as above.
            let found = unsafe { all.windows() }
                .iter()
                .find(|w| u64::from(unsafe { w.windowID() }) == id);
            found.ok_or(CaptureError::NotFound)?
        }
    };
    // SAFETY: a standard initialiser with a window ScreenCaptureKit gave us.
    Ok(unsafe {
        SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
    })
}

/// The filter for display `id`, all of it, but with `hide_app` not this app's own windows:
/// your messages and the share you are watching (which would show itself, smaller and
/// smaller) don't go out. Also says whether they were left out. Needs Screen Recording, already granted.
fn screen_filter(
    id: u64,
    hide_app: bool,
) -> Result<(Retained<SCContentFilter>, bool), CaptureError> {
    if !CGPreflightScreenCaptureAccess() {
        return Err(CaptureError::NotPermitted);
    }
    let all = shareable(Shareable::Everything)?;
    // SAFETY: plain getters on objects ScreenCaptureKit returned.
    let display = unsafe { all.displays() }
        .iter()
        .find(|d| u64::from(unsafe { d.displayID() }) == id)
        .ok_or(CaptureError::NotFound)?;
    if hide_app {
        return without_us(&display);
    }
    // SAFETY: a standard initialiser with a display ScreenCaptureKit gave us, and no windows.
    let whole = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        )
    };
    Ok((whole, false))
}

pub(super) enum Shareable {
    /// This process's own windows: no permission needed.
    ThisProcess,
    /// Every window and display: needs Screen Recording.
    Everything,
}

pub(super) fn shareable(which: Shareable) -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes a valid content object, or an error, or null.
            let result = unsafe {
                match (Retained::retain(content), error.as_ref()) {
                    (Some(content), _) => Ok(content),
                    (None, Some(e)) => Err(e.localizedDescription().to_string()),
                    (None, None) => Err("ScreenCaptureKit said nothing".to_owned()),
                }
            };
            let _ = tx.send(result);
        },
    );
    // SAFETY: the runtime copies the block, which owns everything it uses.
    unsafe {
        match which {
            Shareable::ThisProcess => {
                SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(&handler)
            }
            Shareable::Everything => {
                SCShareableContent::getShareableContentWithCompletionHandler(&handler)
            }
        }
    }
    rx.recv_timeout(ANSWER_TIMEOUT)
        .map_err(|_| CaptureError::Failed("ScreenCaptureKit didn't answer".into()))?
        .map_err(CaptureError::Failed)
}

/// A window or display found.
struct Opened {
    filter: Retained<SCContentFilter>,
    size: FrameSize,
    /// The window's number, when sharing a window.
    window: Option<u32>,
    /// A whole display, and sure to be one.
    whole: bool,
    shows_this_app: bool,
    leaves_app_out: bool,
    /// What its sound is of, if that can go with it.
    sound: Option<SoundOf>,
}

// SAFETY: an SCContentFilter is immutable once made, and ScreenCaptureKit takes it on
// any thread.
unsafe impl Send for Opened {}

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

    fn sound(&self) -> Option<ShareSound> {
        Some(ShareSound {
            of: self.sound.clone()?,
            source: Arc::new(FilterSound(self.filter.clone())),
        })
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let full = self.size;
        let (filter, ended, watched) = (Picked(self.filter), out.clone(), out.clone());
        // A window macOS doesn't name may close without our knowing it.
        let rests = self.whole || self.window.is_some();
        let capture = mac_running::run(
            move |known| picture_of(&filter, full, &out, rests, known),
            move |why| ended.ended(why),
        )?;
        let gone = self.window.map(|id| watch_window(id, watched));
        Ok(Capture::new((capture, gone)))
    }
}

/// What a stream is asked for, of something that is `full` large: no more than goes out.
fn picture_config(full: FrameSize, most: FrameSize, fps: u32) -> Retained<SCStreamConfiguration> {
    let size = fit_within(full, most);
    // SAFETY: plain setters of a configuration nothing uses yet.
    unsafe {
        let config = SCStreamConfiguration::new();
        config.setWidth(size.width as usize);
        config.setHeight(size.height as usize);
        config.setScalesToFit(true);
        config.setPreservesAspectRatio(true);
        config.setMinimumFrameInterval(CMTime::new(1, fps.cast_signed()));
        config.setPixelFormat(NV12_FULL_RANGE);
        config.setQueueDepth(QUEUE_DEPTH);
        config.setShowsCursor(true);
        config.setIgnoreShadowsSingleWindow(true);
        config
    }
}

/// Has a stream go on with pictures of another size, as long as there is one.
struct Resized(Weak<SCStream>);

// SAFETY: as for [`Running`], SCStream is thread safe.
unsafe impl Send for Resized {}
unsafe impl Sync for Resized {}

impl Resized {
    fn to(&self, config: &SCStreamConfiguration) {
        let Some(stream) = self.0.load() else { return };
        let done = RcBlock::new(|error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes a valid error, or null.
            if let Some(e) = unsafe { error.as_ref() } {
                tracing::warn!(error = %e.localizedDescription(), "the share keeps its size");
            }
        });
        // SAFETY: a valid configuration; the runtime copies the block, which owns nothing.
        unsafe { stream.updateConfiguration_completionHandler(config, Some(&done)) };
    }
}

/// A stream of what `filter` holds, which is `full` large, into `out`. Its last picture `rests`
/// there while it's in sight.
fn picture_of(
    Picked(filter): &Picked,
    full: FrameSize,
    out: &FrameOut,
    rests: bool,
    known: Known,
) -> Result<Capture, CaptureError> {
    // SAFETY: standard ScreenCaptureKit set-up with valid objects, as in the spike.
    unsafe {
        let asked = (out.size(), out.fps());
        let config = picture_config(full, asked.0, asked.1);

        let for_delegate = out.clone();
        let delegate = StreamDelegate::new(move |why| for_delegate.ended(why));
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            filter,
            &config,
            Some(ProtocolObject::from_ref(&*delegate)),
        );
        let let_go = known(Retained::as_ptr(&stream) as usize);
        delegate.goes_by(&let_go);
        let output = StreamOutput::new(out.clone(), rests, let_go);
        let queue = DispatchQueue::new("dev.yapp.share.capture", None);
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
            .map_err(|e| CaptureError::Failed(e.localizedDescription().to_string()))?;

        begin(&stream)?;
        let resized = Resized(Weak::from_retained(&stream));
        out.on_resize(asked, move |size, fps| {
            resized.to(&picture_config(full, size, fps));
        });
        Ok(Capture::new(Running {
            stream,
            _output: output,
            _delegate: delegate,
            _queue: queue,
        }))
    }
}

/// Have `stream` capture, and wait until it does.
pub(super) fn begin(stream: &SCStream) -> Result<(), CaptureError> {
    let (tx, rx) = mpsc::channel();
    let started = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes a valid error, or null.
        let error = unsafe { error.as_ref() };
        let _ = tx.send(error.map(|e| e.localizedDescription().to_string()));
    });
    // SAFETY: the runtime copies the block, which owns everything it uses.
    unsafe { stream.startCaptureWithCompletionHandler(Some(&started)) };
    match rx.recv_timeout(ANSWER_TIMEOUT) {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(CaptureError::Failed(why)),
        Err(_) => {
            // SAFETY: stopping a stream asked to start; no completion handler.
            unsafe { stream.stopCaptureWithCompletionHandler(None) };
            Err(CaptureError::Failed("capture didn't start".into()))
        }
    }
}

/// A stream capturing; stopped when dropped.
struct Running {
    stream: Retained<SCStream>,
    _output: Retained<StreamOutput>,
    _delegate: Retained<StreamDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: SCStream is thread safe (it is driven from its own queues); the output and
// delegate only hold a `FrameOut`, which is `Send + Sync`; dispatch queues are thread
// safe.
unsafe impl Send for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: stopping a stream we started; no completion handler.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

pub struct OutputIvars {
    out: FrameOut,
    rests: bool,
    let_go: LetGo,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappShareStreamOutput"]
    #[ivars = OutputIvars]
    struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind != SCStreamOutputType::Screen || self.ivars().let_go.is() {
                return;
            }
            let OutputIvars { out, rests, .. } = self.ivars();
            // Who starts to watch mustn't see what was put away.
            if let Some(in_sight) = in_sight(status_of(sample)) {
                out.may_rest(in_sight && *rests);
            }
            // SAFETY: a sample buffer ScreenCaptureKit handed us, valid for this call.
            let Some(image) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            // libwebrtc takes over one reference (it releases it when done), so it gets
            // ours.
            let raw = CFRetained::into_raw(image);
            // SAFETY: a valid CVPixelBuffer whose +1 reference we hand over.
            let buffer = unsafe { NativeBuffer::from_cv_pixel_buffer(raw.as_ptr().cast()) };
            out.frame(buffer);
        }
    }
);

/// Whether what is shared is in sight, going by what ScreenCaptureKit says of a sample. `None`:
/// nothing is new, so it's as it was. Of a window that is minimised, hidden or put away in
/// another way it says, once, that it's "suspended". A picture that comes along with that, or
/// after it, doesn't bring the window back: only "complete" and "started" do. The window server
/// calls such a window on screen for as long as it's captured, so asking that is of no use (both
/// seen in tests/capture_mac.rs).
fn in_sight(status: Option<SCFrameStatus>) -> Option<bool> {
    match status {
        Some(SCFrameStatus::Idle) => None,
        Some(SCFrameStatus::Complete | SCFrameStatus::Started) => Some(true),
        _ => Some(false),
    }
}

/// What ScreenCaptureKit says of a `sample`.
fn status_of(sample: &CMSampleBuffer) -> Option<SCFrameStatus> {
    // SAFETY: a sample buffer ScreenCaptureKit handed us, valid for this call.
    let about = unsafe { sample.sample_attachments_array(false) }?;
    // SAFETY: as documented, an array of dictionaries whose keys are strings.
    let about = unsafe { about.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    // SAFETY: a constant of ScreenCaptureKit. An `NSString` is a `CFString` too.
    let key = unsafe { &*std::ptr::from_ref(SCStreamFrameInfoStatus).cast::<CFString>() };
    let status = about.get(0)?.get(key)?;
    let status = status.downcast_ref::<CFNumber>()?.as_i64()?;
    Some(SCFrameStatus(isize::try_from(status).ok()?))
}

impl StreamOutput {
    fn new(out: FrameOut, rests: bool, let_go: LetGo) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars { out, rests, let_go });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

pub struct DelegateIvars {
    /// Nothing is said once we let go of it: what it shows may go on in another.
    let_go: OnceLock<LetGo>,
    ended: Box<dyn Fn(CaptureEnd) + Send + Sync>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "YappShareStreamDelegate"]
    #[ivars = DelegateIvars]
    pub(super) struct StreamDelegate;

    unsafe impl NSObjectProtocol for StreamDelegate {}

    unsafe impl SCStreamDelegate for StreamDelegate {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            let code = SCStreamErrorCode(error.code());
            tracing::info!(code = code.0, "ScreenCaptureKit stopped a share's capture");
            let why = if code == SCStreamErrorCode::UserStopped {
                // From the system's own sharing control in the menu bar.
                CaptureEnd::Stopped
            } else if code == SCStreamErrorCode::NoCaptureSource {
                CaptureEnd::SourceClosed
            } else {
                CaptureEnd::Failed(error.localizedDescription().to_string())
            };
            if !self.ivars().let_go.get().is_some_and(LetGo::is) {
                (self.ivars().ended)(why);
            }
        }
    }
);

impl StreamDelegate {
    /// `ended` hears why, if the stream stops by itself.
    pub(super) fn new(ended: impl Fn(CaptureEnd) + Send + Sync + 'static) -> Retained<Self> {
        let ended = Box::new(ended);
        let this = Self::alloc().set_ivars(DelegateIvars {
            let_go: OnceLock::new(),
            ended,
        });
        // SAFETY: NSObject's init on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    /// Nothing is said of its stream any more once that's `let_go`.
    pub(super) fn goes_by(&self, let_go: &LetGo) {
        let _ = self.ivars().let_go.set(let_go.clone());
    }
}

/// Holds App Nap off while it lives, or the screen on ([`KeepAwake::screen`]).
pub(crate) struct KeepAwake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl KeepAwake {
    pub(crate) fn new(reason: &str) -> Self {
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
        Self::begin(options, reason)
    }

    /// The screen doesn't go off, nor the screen saver come on, for want of a key or the
    /// mouse. The person can still lock it.
    pub(crate) fn screen(reason: &str) -> Self {
        Self::begin(NSActivityOptions::IdleDisplaySleepDisabled, reason)
    }

    fn begin(options: NSActivityOptions, reason: &str) -> Self {
        let activity = NSProcessInfo::processInfo()
            .beginActivityWithOptions_reason(options, &NSString::from_str(reason));
        KeepAwake(activity)
    }
}

// SAFETY: an activity token is an opaque object NSProcessInfo hands out and takes back,
// from any thread.
unsafe impl Send for KeepAwake {}
unsafe impl Sync for KeepAwake {}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: ending the activity this token began.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_in_points_is_counted_in_pixels() {
        let size = |width, height| Some(FrameSize { width, height });
        assert_eq!(in_pixels(640.0, 392.0, 1.0), size(640, 392));
        assert_eq!(in_pixels(640.0, 392.0, 2.0), size(1280, 784));
        assert_eq!(in_pixels(100.4, 50.6, 1.0), size(100, 51));
        assert_eq!(in_pixels(0.6, 0.6, 1.0), size(2, 2), "never under 2x2");
        assert_eq!(in_pixels(0.0, 0.0, 2.0), None, "nothing on screen");
        assert_eq!(in_pixels(640.0, 0.0, 2.0), None);
    }

    #[test]
    fn only_a_picture_said_to_be_new_brings_a_window_back_in_sight() {
        assert_eq!(in_sight(Some(SCFrameStatus::Complete)), Some(true));
        assert_eq!(in_sight(Some(SCFrameStatus::Started)), Some(true));
        assert_eq!(in_sight(Some(SCFrameStatus::Idle)), None, "as it was");
        for put_away in [
            SCFrameStatus::Suspended,
            SCFrameStatus::Blank,
            SCFrameStatus::Stopped,
        ] {
            assert_eq!(in_sight(Some(put_away)), Some(false), "{put_away:?}");
        }
        assert_eq!(in_sight(None), Some(false), "it says nothing");
    }

    #[test]
    fn a_display_picked_in_the_system_picker_leaves_this_app_out_where_macos_allows() {
        assert!(
            leave_us_out(true, true, true),
            "a whole display on macOS 15.2 or later"
        );
        assert!(
            !leave_us_out(false, true, true),
            "you'd rather have it in the picture"
        );
        assert!(
            !leave_us_out(true, false, true),
            "a window is only that window"
        );
        assert!(
            !leave_us_out(true, true, false),
            "before 15.2 macOS doesn't say which display a filter holds"
        );
    }

    #[test]
    fn a_share_shows_this_app_only_if_a_display_kept_it_in_or_it_is_our_window() {
        assert!(!shows_us(true, true, false), "a display, this app left out");
        assert!(
            shows_us(true, false, false),
            "a display before macOS 15.2's picker"
        );
        assert!(!shows_us(false, false, false), "someone else's window");
        assert!(shows_us(false, false, true), "a window of this app");
    }

    #[test]
    fn a_style_macos_gives_no_name_counts_as_a_display() {
        assert!(!may_be_a_display(SCShareableContentStyle::Window));
        assert!(may_be_a_display(SCShareableContentStyle::Display));
        assert!(may_be_a_display(SCShareableContentStyle::None));
    }

    /// Else macOS offers nothing to pick for a second share, nor to switch one. Setting it up
    /// shows nothing.
    #[test]
    fn the_picker_opens_also_while_something_is_shared() {
        // SAFETY: plain getters, and what's set stays in this program.
        unsafe {
            let picker = SCContentSharingPicker::sharedPicker();
            set_up(&picker);
            assert_eq!(picker.maximumStreamCount(), None);
            let config = picker.defaultConfiguration();
            assert!(!config.allowsChangingSelectedContent());
        }
    }

    #[test]
    fn the_pickers_answer_goes_to_the_share_waiting_and_then_the_picker_is_done_with() {
        let mut waiting = Waiting::default();
        let (tx, rx) = mpsc::channel();
        assert!(waiting.ask(tx), "the picker opens");
        assert!(!waiting.let_go(), "not before the answer");
        assert!(waiting.answer(1));
        assert_eq!(rx.try_recv(), Ok(1));
        assert!(!waiting.answer(2), "only the first answer counts");
        assert!(waiting.let_go(), "answered: done with it");
        assert!(!waiting.let_go(), "once");
    }

    #[test]
    fn a_late_answer_to_a_share_called_off_is_thrown_away_and_only_then_let_go() {
        let mut waiting = Waiting::default();
        let (tx, rx) = mpsc::channel::<u32>();
        assert!(waiting.ask(tx));
        drop(rx); // Called off: the share stopped waiting, the picker is still open.
        assert!(!waiting.let_go(), "active until it answers");
        assert!(
            !waiting.answer(1),
            "nobody waits: thrown away, no share starts"
        );
        assert!(waiting.let_go());
    }

    #[test]
    fn a_share_asked_for_while_the_picker_is_still_open_takes_its_answer() {
        let mut waiting = Waiting::default();
        let (old, gone) = mpsc::channel::<u32>();
        assert!(waiting.ask(old));
        drop(gone);
        let (tx, rx) = mpsc::channel();
        assert!(!waiting.ask(tx), "it is open already");
        assert!(waiting.answer(7));
        assert_eq!(rx.try_recv(), Ok(7));

        // Asked again between an answer and letting go: it stays active.
        let (tx, _rx) = mpsc::channel();
        assert!(!waiting.ask(tx));
        assert!(!waiting.let_go(), "a share waits again");
    }

    #[test]
    fn our_own_window_has_no_sound_to_share() {
        let of = |display, window, ours| sound_of(display, window, ours, || Some("Films".into()));
        let films = Some(SoundOf::App(Some("Films".into())));
        assert_eq!(of(false, Some(7), false), films);
        assert_eq!(of(false, Some(7), true), None);
    }

    #[test]
    fn a_window_macos_doesnt_name_has_no_sound_to_share_but_a_screen_has() {
        let of = |display| sound_of(display, None, false, || None);
        assert_eq!(of(false), None, "nobody would notice it close");
        assert_eq!(of(true), Some(SoundOf::Computer));
    }

    #[test]
    fn on_a_recent_macos_the_system_picks_and_on_an_older_one_it_says_why() {
        let recent = support(true, true);
        assert_eq!(recent.picking, SharePicking::System);
        assert!(recent.system_audio);
        assert!(!support(false, true).system_audio);
        assert!(
            !recent.picker_closes,
            "macOS gives no way to close its picker"
        );
        assert!(recent.leaves_app_out);
        assert!(!support(true, false).leaves_app_out, "before macOS 15.2");
        assert_eq!(
            support(false, false).picking,
            SharePicking::Unavailable("Sharing needs macOS 14.4 or later.".into())
        );
    }
}
