//! The window's life. On macOS an app keeps running without windows, so closing YAPP's
//! window hides the app instead of destroying the window: the connection, unread state
//! and notifications carry on, and clicking the Dock icon brings the window back as it
//! was. Windows has an icon by the clock for that (`staying.rs`). Where there's nothing to
//! come back from, closing the window quits.
//!
//! The window opens whole and centered on the main display, or on the one `YAPP_DISPLAY`
//! names (for development: a spare screen to test on); the displays are logged at start.

mod fitting;
#[cfg(windows)]
mod windows;

use gpui::{
    AnyWindowHandle, App, Bounds, DisplayId, Global, Pixels, Point, Size, TitlebarOptions, Window,
    WindowBounds, WindowOptions, px, size,
};

/// Set each time the app goes where nobody sees it, and says why: observe it for what
/// must not go on unseen (your camera, your share, your terminal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PutAway {
    /// Closing the window hid the app, on Windows to its icon by the clock.
    WindowClosed,
    /// The screen locked (`screen_lock.rs` hears of this and what's below).
    ScreenLocked,
    /// The computer is going to sleep, or its screens did. With no password asked for
    /// afterwards, no lock comes with it.
    Asleep,
    /// Another user's session took the screen, or a remote one was disconnected.
    SwitchedUser,
}

impl Global for PutAway {}

/// The window with the app in it. Quick capture's come and go beside it.
struct MainWindow(AnyWindowHandle);

impl Global for MainWindow {}

/// Set up what closing `window`, the app's main window, does on this platform.
pub fn manage(window: &Window, cx: &mut App) {
    cx.set_global(MainWindow(window.window_handle()));
    if cfg!(target_os = "macos") {
        hide_on_close(window, cx, |cx| cx.hide());
    } else {
        quit_on_close(window, cx);
    }
}

/// Closing `window` quits, which may ask first, unless YAPP stays by the clock.
pub(crate) fn quit_on_close(window: &Window, cx: &App) {
    window.on_window_should_close(cx, |window, cx| {
        if !crate::staying::put_away(window, cx) {
            crate::quitting::quit(cx);
        }
        false
    });
}

/// Closing `window` says so ([`PutAway`]), hides the app (by `hide`) and keeps the window.
pub(crate) fn hide_on_close(window: &Window, cx: &App, hide: impl Fn(&mut App) + 'static) {
    window.on_window_should_close(cx, move |_, cx| {
        cx.set_global(PutAway::WindowClosed);
        hide(cx);
        false
    });
}

/// The Dock icon was clicked with no window showing (say, it's minimized): show the main
/// one. Registered with the application at start.
pub fn bring_back(cx: &mut App) {
    if let Some(main) = main_window(cx) {
        let _ = main.update(cx, |_, window, cx| crate::staying::come_forward(window, cx));
    }
    cx.activate(true);
}

pub(crate) fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<MainWindow>().map(|main| main.0)
}

/// Bring the main `window` to the front, wherever it is: behind others, minimized or put
/// away.
pub(crate) fn come_forward(window: &mut Window, cx: &mut App) {
    crate::staying::come_forward(window, cx);
    cx.activate(true);
}

/// Have the system point at the app without bringing it forward: its taskbar button
/// flashes, its Dock icon bounces once. Nothing on Wayland, where GPUI has no way to.
pub(crate) fn ask_for_attention(cx: &mut App) {
    // Later, for a caller that has the window in hand.
    cx.defer(|cx| {
        if let Some(main) = main_window(cx) {
            let _ = main.update(cx, |_, window, _| window.request_attention());
        }
    });
}

/// Where a window with `size` inside opens: centered on the display `YAPP_DISPLAY` names,
/// else the main one, and smaller where it wouldn't fit there with its title bar.
pub fn placement(size: Size<Pixels>, cx: &App) -> (Option<DisplayId>, Bounds<Pixels>) {
    let displays = cx.displays();
    for (i, d) in displays.iter().enumerate() {
        log::info!("display {}: {:?}", i + 1, d.bounds());
    }
    let wanted = std::env::var("YAPP_DISPLAY").ok();
    let id = chosen_display(wanted.as_deref(), displays.len()).map(|i| displays[i].id());
    let display = id
        .and_then(|id| cx.find_display(id))
        .or_else(|| cx.primary_display());
    let bounds = match display {
        Some(on) => fitting::asked(on.visible_bounds(), size, fitting::Frame::HERE),
        None => Bounds::new(Point::default(), size),
    };
    (id, bounds)
}

/// Have `window`, just opened with [`placement`] for `size`, be as large as that and whole on
/// its display. On Windows, one that opens on a display of another scale than the main one
/// gets that scale twice: GPUI counts it in, and again when Windows tells the window about it
/// on its way there. At 150 % beside 100 %, minimize and close were off the screen.
#[cfg_attr(not(windows), allow(unused_variables))] // Elsewhere it opens as it was asked to.
pub fn settle(window: &Window, size: Size<Pixels>, cx: &App) {
    #[cfg(windows)]
    if let Some(window) = crate::staying::handle(window) {
        // GPUI hears of it at once, so not while it's in the middle of opening it.
        cx.spawn(async move |_| windows::settle(window, size))
            .detach();
    }
}

/// How the app's main window opens, on `display` at `bounds`. Its title never says which
/// channel is open: that would show a private one's name in a screen share.
pub(crate) fn window_options(display: Option<DisplayId>, bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(crate::NARROWEST_WINDOW), px(400.0))),
        display_id: display,
        // macOS would show it in its title bar too: not tried there yet.
        titlebar: Some(TitlebarOptions {
            title: cfg!(not(target_os = "macos")).then(|| "YAPP".into()),
            ..Default::default()
        }),
        focus: true,
        ..Default::default()
    }
}

/// Whether there is a display to open a window on. Linux without one starts headless,
/// where windows "open" and draw nothing.
pub fn display_found(cx: &App) -> Result<(), String> {
    if cx.compositor_name() == "headless" {
        return Err("no display: neither WAYLAND_DISPLAY nor DISPLAY is set".into());
    }
    Ok(())
}

/// The app can't show its window: say why and end, rather than run on unseen (and take
/// over every later start of the app).
pub fn no_window(why: &str) -> ! {
    eprintln!("yapp-gpui: can't open a window: {why}");
    std::process::exit(1);
}

/// The display `YAPP_DISPLAY` asks for: `value` is 1 for the first of `count`
/// displays, 2 for the second, and so on. Anything else (or none) asks for none.
pub(crate) fn chosen_display(value: Option<&str>, count: usize) -> Option<usize> {
    let n: usize = value?.trim().parse().ok()?;
    (1..=count).contains(&n).then(|| n - 1)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    #[cfg(not(target_os = "macos"))]
    use gpui::AppContext as _;

    use super::*;

    #[test]
    fn a_display_is_chosen_by_its_number_from_one() {
        assert_eq!(chosen_display(Some("2"), 3), Some(1));
        assert_eq!(chosen_display(Some(" 1 "), 3), Some(0));
        assert_eq!(chosen_display(Some("3"), 3), Some(2));
        assert_eq!(chosen_display(Some("4"), 3), None, "no such display");
        assert_eq!(chosen_display(Some("0"), 3), None);
        assert_eq!(chosen_display(Some("left"), 3), None);
        assert_eq!(chosen_display(None, 3), None);
    }

    /// #867: the taskbar, Alt+Tab and a screen reader had no name for it.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    async fn the_window_is_called_yapp(cx: &mut gpui::TestAppContext) {
        let opening = cx.update(|cx| {
            let (display, bounds) = placement(size(px(1200.0), px(800.0)), cx);
            let options = window_options(display, bounds);
            cx.open_window(options, |_, cx| cx.new(|_| gpui::Empty))
        });
        let window = opening.await.expect("a window");
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let tree = crate::a11y_tree::tree(&mut cx);
        assert_eq!(tree.one("Window").label.as_deref(), Some("YAPP"));
    }

    #[gpui::test]
    fn closing_the_window_hides_the_app_and_keeps_the_window(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let hidden = Rc::new(Cell::new(false));
        let flag = hidden.clone();
        let told = Rc::new(Cell::new(0));
        let count = told.clone();
        cx.update(|window, cx| {
            hide_on_close(window, cx, move |_| flag.set(true));
            cx.observe_global::<PutAway>(move |_| count.set(count.get() + 1))
                .detach();
        });

        assert!(!cx.simulate_close(), "the window stays");
        assert!(hidden.get(), "the app is hidden");
        assert_eq!(told.get(), 1, "whoever must know was told");
        cx.simulate_close();
        assert_eq!(told.get(), 2, "every time");
    }
}
