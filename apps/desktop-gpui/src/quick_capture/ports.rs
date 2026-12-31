//! What quick capture needs from the system. The real ones are put in place only by
//! `lib.rs`, so no test can see the screen, make macOS ask for permission or take a key
//! from other apps: tests put their own in.

use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::{App, Bounds, DisplayId, Global, Pixels, PlatformDisplay, Size, Window, point, px};
use gpui::{Render, WindowBounds, WindowHandle, WindowKind, WindowOptions};
use yapp_global_keys::GlobalKeys;
use yapp_media_livekit::capture::still::StillSource;

/// Spreads a window over its whole display.
pub type Spread = Box<dyn FnOnce()>;

/// Where stills come from, who hears the shortcut, and how a window shows over everything.
#[derive(Clone)]
pub(crate) struct Ports {
    pub stills: Arc<dyn StillSource>,
    /// The shortcut; `None` where the system has none for us yet.
    pub keys: Option<Rc<dyn GlobalKeys>>,
    /// Show this window even while YAPP is hidden (on macOS, its window closed). Answers
    /// with the system's number for it, as [`StillSource::stills`] leaves windows out by.
    pub float: fn(&Window) -> Option<u64>,
    /// What spreads this window over its whole display, if the system needs asking. Run
    /// it outside of any window's update.
    pub cover: fn(&Window) -> Option<Spread>,
}

impl Global for Ports {}

/// Shows quick capture's own windows, and remembers their numbers so that no picture has
/// them in it. A number stays after its window closed (it's eight bytes): the window may
/// still be fading when the next picture is taken.
#[derive(Clone)]
pub(super) struct Floating {
    show: fn(&Window) -> Option<u64>,
    numbers: Arc<Mutex<Vec<u64>>>,
}

impl Floating {
    pub(super) fn new(ports: &Ports) -> Self {
        Floating {
            show: ports.float,
            numbers: Arc::default(),
        }
    }

    pub(super) fn show(&self, window: &Window) {
        let Some(number) = (self.show)(window) else {
            return;
        };
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        if !numbers.contains(&number) {
            numbers.push(number);
        }
    }

    /// The numbers so far, for the thread that takes the pictures.
    pub(super) fn numbers(&self) -> Arc<Mutex<Vec<u64>>> {
        self.numbers.clone()
    }
}

/// Put `ports` in place, before the first window opens. Without them there is no quick
/// capture: Linux for now, and a macOS or Windows too old for it.
pub(crate) fn install(ports: Ports, cx: &mut App) {
    cx.set_global(ports);
}

/// How far windows stay from the edge of a display, and from each other.
const MARGIN: Pixels = px(16.0);

/// A window over other apps and full-screen ones, on `display` at `bounds` (counted
/// from the display's own top left). `focus`: it takes the keyboard, without bringing
/// YAPP's own window to the front.
pub(super) fn window_options(
    display: DisplayId,
    bounds: Bounds<Pixels>,
    focus: bool,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: Some(display),
        ..WindowOptions::default()
    }
}

/// Give `window`, just opened, the `size` it was asked for. On Windows, one that opens on a
/// display of another scale than the main one gets that scale twice: GPUI counts it in, and
/// again when Windows tells the window about it on its way there. At 150 % beside 100 %, a
/// card was so large that its Send stood below the screen.
pub(super) fn at_size<V: Render>(window: &WindowHandle<V>, size: Size<Pixels>, cx: &mut App) {
    if cfg!(windows) {
        let _ = window.update(cx, |_, window, _| window.resize(size));
    }
}

/// The bottom right of `display`, the `slot`th window up from it.
pub(super) fn corner(
    display: &dyn PlatformDisplay,
    size: Size<Pixels>,
    slot: usize,
) -> Bounds<Pixels> {
    let room = display.visible_bounds();
    let up = (size.height + MARGIN) * (slot + 1) as f32;
    Bounds::new(
        point(
            room.right() - size.width - MARGIN,
            (room.bottom() - up).max(room.top()),
        ),
        size,
    )
}
