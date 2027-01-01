//! The sums for displays of different scales, and what is done to a window, on windows of
//! these tests' own that are never shown.

use std::cell::{Cell, RefCell};

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, GetWindowDisplayAffinity,
    HTCLIENT, IsWindowVisible, MA_ACTIVATE, RegisterClassW, WDA_EXCLUDEFROMCAPTURE, WINDOW_STYLE,
    WM_ACTIVATE, WM_MOVE, WM_SIZE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::w;

use super::*;
use crate::pop_out::placing::{GAP, stacked, tile_size};
use yapp_client_core::Corner;

fn area(left: i32, top: i32, width: i32, height: i32) -> RECT {
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub(super) fn monitor(name: &str, all: RECT, scale: f32) -> Monitor {
    let taskbar = (48.0 * scale) as i32;
    Monitor {
        name: name.into(),
        all,
        room: RECT {
            bottom: all.bottom - taskbar,
            ..all
        },
        scale,
    }
}

/// The main display at 100 %, one of 150 % to its right, one of 125 % to its left and one of
/// 200 % above.
fn four() -> Vec<Monitor> {
    vec![
        monitor("main", area(0, 0, 1920, 1080), 1.0),
        monitor("right", area(1920, -200, 2560, 1440), 1.5),
        monitor("left", area(-1920, 0, 1920, 1200), 1.25),
        monitor("above", area(-400, -2160, 3840, 2160), 2.0),
    ]
}

#[test]
fn displays_of_different_scales_dont_overlap() {
    let displays: Vec<Display> = four().iter().map(Monitor::display).collect();
    for (nth, one) in displays.iter().enumerate() {
        for other in &displays[nth + 1..] {
            let shared = one.all.intersect(&other.all).size;
            assert!(
                shared.width <= px(0.0) || shared.height <= px(0.0),
                "{one:?} {other:?}"
            );
        }
    }
    let right = &displays[1];
    assert_eq!(right.all.origin, point(px(1920.0), px(-200.0)));
    assert_eq!(right.all.size.width.round(), px(1707.0));
    assert_eq!(right.all.size.height, px(960.0));
    assert_eq!(right.room.size.height, px(912.0), "without the taskbar");
}

#[test]
fn a_tile_has_the_same_gap_and_size_to_the_eye_on_every_display() {
    let all = four();
    for on in &all {
        let room = on.display().room;
        for corner in [Corner::TopLeft, Corner::BottomRight] {
            let tile = stacked(room, corner, &[tile_size(320.0)])[0];
            let there = pixels(&all, tile).expect("a display");
            let scaled = |points: f32| (points * on.scale).round() as i32;
            let (wide, high, gap) = (scaled(320.0), scaled(180.0), scaled(GAP));
            let expected = match corner {
                Corner::TopLeft => area(on.all.left + gap, on.all.top + gap, wide, high),
                _ => area(
                    on.room.right - gap - wide,
                    on.room.bottom - gap - high,
                    wide,
                    high,
                ),
            };
            let near = |a: i32, b: i32| (a - b).abs() <= 1;
            assert!(
                near(there.left, expected.left) && near(there.top, expected.top),
                "{}, {corner:?}: {there:?}, not {expected:?}",
                on.name
            );
            assert_eq!(there.right - there.left, wide, "{}", on.name);
            assert_eq!(there.bottom - there.top, high, "{}", on.name);
            // And back, as when it is let go there.
            let back = points(&all, there).expect("a display");
            assert!((back.left() - tile.left()).abs() <= px(1.0), "{}", on.name);
            assert!((back.top() - tile.top()).abs() <= px(1.0), "{}", on.name);
        }
    }
}

#[test]
fn a_tile_across_two_displays_is_on_the_one_with_its_middle() {
    let all = four();
    // 200 of its 320 pixels are on the right one, which begins at 1920.
    let there = points(&all, area(1800, 300, 320, 180)).expect("a display");
    assert!(all[1].display().all.contains(&there.center()), "{there:?}");
    let there = points(&all, area(1700, 300, 320, 180)).expect("a display");
    assert!(all[0].display().all.contains(&there.center()), "{there:?}");
    // No display at all for a moment.
    assert_eq!(points(&[], area(0, 0, 320, 180)), None);
    assert_eq!(pixels(&[], there), None);
}

/// The displays of the computer this runs on.
#[test]
fn the_main_display_comes_first_and_each_has_a_name_of_its_own() {
    let all = monitors();
    assert_eq!((all[0].all.left, all[0].all.top), (0, 0));
    for (nth, one) in all.iter().enumerate() {
        assert!(one.scale >= 1.0 && one.all.right > one.all.left, "{one:?}");
        assert!(!one.name.is_empty() && !one.name.contains('\0'), "{one:?}");
        assert!(all[nth + 1..].iter().all(|other| other.name != one.name));
    }
}

thread_local! {
    /// The window comes to a display of another scale the next time it moves.
    static COMES_TO_ANOTHER: Cell<bool> = const { Cell::new(false) };
    /// Made-up displays, where a test has any, and the scale that Windows gives the window
    /// there: that of the display with most of it.
    pub(super) static DISPLAYS: RefCell<Vec<Monitor>> = const { RefCell::new(Vec::new()) };
    pub(super) static BY_WINDOWS: Cell<f32> = const { Cell::new(1.0) };
    /// The scale that GPUI was told last, and the one it draws with: it takes a new one over
    /// only once the window is sized, moved or activated (`Window::bounds_changed`).
    static TOLD: Cell<f32> = const { Cell::new(0.0) };
    static DRAWN: Cell<f32> = const { Cell::new(0.0) };
}

/// The scale of the made-up display with most of `tile` on it.
fn scale_by_windows(tile: RECT) -> Option<f32> {
    let shared = |all: RECT| {
        let wide = (tile.right.min(all.right) - tile.left.max(all.left)).max(0);
        wide * (tile.bottom.min(all.bottom) - tile.top.max(all.top)).max(0)
    };
    DISPLAYS.with_borrow(|all| Some(all.iter().max_by_key(|one| shared(one.all))?.scale))
}

/// Windows has the window moved: on a display of another scale it says so at once, and
/// suggests the size for it.
pub(super) fn windows_looks(window: HWND) {
    let now = area_of(window).unwrap();
    let Some(scale) = scale_by_windows(now) else {
        return;
    };
    let before = BY_WINDOWS.replace(scale);
    if before == scale {
        return;
    }
    let sized = |length: i32| (length as f32 * scale / before).round() as i32;
    let (wide, high) = (sized(now.right - now.left), sized(now.bottom - now.top));
    says_the_scale(window, scale, area(now.left, now.top, wide, high));
}

fn says_the_scale(window: HWND, scale: f32, suggested: RECT) {
    let dpi = (scale * USER_DEFAULT_SCREEN_DPI as f32) as usize;
    let suggested = LPARAM(&raw const suggested as isize);
    // SAFETY: to this test's own window; what it points to outlives the call.
    unsafe {
        SendMessageW(
            window,
            WM_DPICHANGED,
            Some(WPARAM((dpi << 16) | dpi)),
            Some(suggested),
        )
    };
}

/// Does what GPUI does: comes to the front at each click, and takes the size suggested on a
/// display of another scale, while it is still being moved there.
unsafe extern "system" fn as_gpui(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_MOUSEACTIVATE {
        return LRESULT(MA_ACTIVATE as isize);
    }
    if message == WM_MOVE && COMES_TO_ANOTHER.take() {
        let now = area_of(window).unwrap();
        // SAFETY: this test's own window.
        unsafe {
            SetWindowPos(
                window,
                None,
                now.left + 10,
                now.top,
                (now.right - now.left) * 3 / 2,
                (now.bottom - now.top) * 3 / 2,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .unwrap();
    }
    if matches!(message, WM_SIZE | WM_MOVE | WM_ACTIVATE) {
        DRAWN.set(TOLD.get());
    }
    match message {
        WM_MOVE => windows_looks(window),
        WM_DPICHANGED => {
            TOLD.set((w.0 & 0xffff) as f32 / USER_DEFAULT_SCREEN_DPI as f32);
            // SAFETY: the sender's, which waits for the answer; and this test's own window.
            unsafe {
                let to = *(l.0 as *const RECT);
                let (wide, high) = (to.right - to.left, to.bottom - to.top);
                let how = SWP_NOACTIVATE | SWP_NOZORDER;
                SetWindowPos(window, None, to.left, to.top, wide, high, how).unwrap();
            }
            return LRESULT(0);
        }
        // SAFETY: plain calls about this test's own window. No button is down, so nobody
        // else misses anything.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => unsafe {
            SetCapture(window);
        },
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => unsafe { ReleaseCapture() }.unwrap(),
        _ => {}
    }
    // SAFETY: handed on as it came.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// A window of this test's that's never shown, closed at the end. Made as GPUI makes a pop-up.
struct Unseen(HWND);

impl Unseen {
    fn new() -> Unseen {
        let class = w!("YAPPTestTile");
        // SAFETY: the class's strings are static and its procedure has the right shape; the
        // window belongs to this thread. The app counts in real pixels, and so does this.
        let window = unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(as_gpui),
                lpszClassName: class,
                ..Default::default()
            });
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class,
                w!("YAPP's test of a tile"),
                WINDOW_STYLE(0),
                0,
                0,
                200,
                200,
                None,
                None,
                None,
                None,
            )
        };
        Unseen(window.unwrap())
    }

    /// Have it hear `message`, of a button.
    fn hears(&self, message: u32) {
        // SAFETY: to this test's own window, with values only.
        unsafe { SendMessageW(self.0, message, Some(WPARAM(0)), Some(LPARAM(0))) };
    }

    /// What it says to a press of the button that `message` is for.
    fn asked_to_activate(&self, message: u32) -> u32 {
        let (hit, l) = (HTCLIENT as isize, (message as isize) << 16);
        // SAFETY: to this test's own window, with values only.
        unsafe {
            SendMessageW(
                self.0,
                WM_MOUSEACTIVATE,
                Some(WPARAM(self.0.0 as usize)),
                Some(LPARAM(l | hit)),
            )
        }
        .0 as u32
    }
}

impl Drop for Unseen {
    fn drop(&mut self) {
        // SAFETY: the window made above, on its own thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
fn a_click_never_gives_a_tile_the_keyboard() {
    let window = Unseen::new();
    assert_eq!(window.asked_to_activate(WM_LBUTTONDOWN), MA_ACTIVATE);
    refuse_the_keyboard(window.0).unwrap();
    for button in [WM_LBUTTONDOWN, WM_RBUTTONDOWN] {
        assert_eq!(window.asked_to_activate(button), MA_NOACTIVATE);
    }
    // SAFETY: a plain question about this test's own window.
    let style = unsafe { GetWindowLongPtrW(window.0, GWL_EXSTYLE) };
    assert_ne!(style & WS_EX_NOACTIVATE.0 as isize, 0);
}

#[test]
fn a_tile_covers_just_its_place_above_the_others_and_moves_no_keyboard() {
    let window = Unseen::new();
    // SAFETY: plain questions.
    let in_front = || unsafe { GetForegroundWindow() };
    refuse_the_keyboard(window.0).unwrap();
    let place = area(120, 90, 480, 270);
    put(window.0, place, SET_WINDOW_POS_FLAGS(0)).unwrap();
    assert_eq!(area_of(window.0).unwrap(), place);
    let mut inside = RECT::default();
    // SAFETY: about this test's own window, answered into a place of ours.
    let (style, visible) = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetClientRect(window.0, &mut inside).unwrap();
        (
            GetWindowLongPtrW(window.0, GWL_EXSTYLE),
            IsWindowVisible(window.0).as_bool(),
        )
    };
    assert_eq!(inside, area(0, 0, 480, 270), "no frame around it");
    assert_ne!(style & WS_EX_TOPMOST.0 as isize, 0);
    assert!(!visible, "shown only when asked");
    assert_ne!(in_front(), window.0);
}

#[test]
fn a_tile_put_on_a_display_of_another_scale_isnt_scaled_twice() {
    let window = Unseen::new();
    refuse_the_keyboard(window.0).unwrap();
    COMES_TO_ANOTHER.set(true);
    let place = area(120, 90, 480, 270);
    put(window.0, place, SET_WINDOW_POS_FLAGS(0)).unwrap();
    assert!(!COMES_TO_ANOTHER.get(), "it was");
    assert_eq!(area_of(window.0).unwrap(), place);
}

#[test]
fn a_carried_tile_keeps_its_size_and_its_point_under_the_pointer() {
    let window = Unseen::new();
    refuse_the_keyboard(window.0).unwrap();
    put(window.0, area(120, 90, 480, 270), SET_WINDOW_POS_FLAGS(0)).unwrap();
    // SAFETY: a plain question about this test's own window.
    let scale = unsafe { GetDpiForWindow(window.0) } as f32 / 96.0;
    let by = point(px(100.0), px(60.0));
    carry(window.0, by, POINT { x: 700, y: 400 }, &monitors()).unwrap();
    let (left, top) = (700 - scaled(by.x, scale), 400 - scaled(by.y, scale));
    assert_eq!(area_of(window.0).unwrap(), area(left, top, 480, 270));
}

#[test]
fn a_tile_is_left_out_of_captures() {
    let window = Unseen::new();
    refuse_the_keyboard(window.0).unwrap();
    keep_out_of_captures(window.0).unwrap();
    let mut now = 0;
    // SAFETY: reads this test's own window into a number of ours.
    unsafe { GetWindowDisplayAffinity(window.0, &mut now) }.unwrap();
    assert_eq!(now, WDA_EXCLUDEFROMCAPTURE.0);
}

/// Windows picks a window's scale by where most of it is. Held near its right edge, a tile
/// over the border would be on the left display once it's large, and on the right one once
/// it's small, and never rest.
#[test]
fn a_tile_carried_over_the_border_of_two_scales_comes_to_rest() {
    let displays = vec![
        monitor("main", area(0, 0, 1920, 1080), 1.0),
        monitor("right", area(1920, 0, 1920, 1080), 1.5),
    ];
    for hold in [300.0, 160.0, 20.0] {
        let window = Unseen::new();
        refuse_the_keyboard(window.0).unwrap();
        // SAFETY: a plain question about this test's own window.
        let own = unsafe { GetDpiForWindow(window.0) } as f32 / USER_DEFAULT_SCREEN_DPI as f32;
        let (wide, high) = (scaled(px(320.0), own), scaled(px(180.0), own));
        put(
            window.0,
            area(900, 300, wide, high),
            SET_WINDOW_POS_FLAGS(0),
        )
        .unwrap();
        DISPLAYS.set(displays.clone());
        BY_WINDOWS.set(1.0);
        TOLD.set(own);
        DRAWN.set(own);
        let by = point(px(hold), px(90.0));
        for x in (1700..2400).chain((1700..2400).rev()) {
            let pointer = POINT { x, y: 500 };
            carry(window.0, by, pointer, &displays).unwrap();
            let there = area_of(window.0).unwrap();
            let scale = if x < 1920 { 1.0 } else { 1.5 };
            let under = area(
                x - scaled(px(hold), scale),
                500 - scaled(px(90.0), scale),
                scaled(px(320.0), scale),
                scaled(px(180.0), scale),
            );
            assert_eq!(there, under, "held at {hold}, the pointer at {x}");
            assert_eq!(DRAWN.get(), scale, "held at {hold}, the pointer at {x}");
            carry(window.0, by, pointer, &displays).unwrap();
            assert_eq!(area_of(window.0).unwrap(), there, "it rests");
        }
        DISPLAYS.take();
    }
}

/// Held near one edge, the pointer is on the display of the larger scale, and the tile's
/// middle, which says where it goes, is still on the other.
#[test]
fn a_tile_let_go_at_the_border_of_two_scales_is_drawn_at_that_of_its_own_display() {
    for (hold, x, of_own) in [(300.0, 1925, "left"), (20.0, 1915, "right")] {
        let window = Unseen::new();
        refuse_the_keyboard(window.0).unwrap();
        // SAFETY: a plain question about this test's own window.
        let own = unsafe { GetDpiForWindow(window.0) } as f32 / USER_DEFAULT_SCREEN_DPI as f32;
        let scale = |name| if name == of_own { own } else { own * 1.5 };
        let displays = [
            monitor("left", area(0, 0, 1920, 1080), scale("left")),
            monitor("right", area(1920, 0, 1920, 1080), scale("right")),
        ];
        let (wide, high) = (scaled(px(320.0), own), scaled(px(180.0), own));
        let begins = if of_own == "left" { 900 } else { 2500 };
        let place = area(begins, 300, wide, high);
        put(window.0, place, SET_WINDOW_POS_FLAGS(0)).unwrap();
        DISPLAYS.set(displays.to_vec());
        BY_WINDOWS.set(own);
        let by = point(px(hold), px(90.0));
        carry(window.0, by, POINT { x, y: 500 }, &displays).unwrap();
        assert_eq!(DRAWN.get(), own * 1.5, "that of the pointer's display");
        let there = area_of(window.0).unwrap();
        assert_eq!(monitor_of(&displays, there).unwrap().name, of_own);

        let corner = area(begins, 800, wide, high);
        put(window.0, corner, SET_WINDOW_POS_FLAGS(0)).unwrap();
        DISPLAYS.take();
        assert_eq!(area_of(window.0).unwrap(), corner);
        assert_eq!(DRAWN.get(), own, "held at {hold}");
    }
}

/// It may have been held on one display and stand on the other now.
#[test]
fn a_tile_that_was_carried_goes_by_windows_scale_again_once_its_put() {
    let window = Unseen::new();
    refuse_the_keyboard(window.0).unwrap();
    let displays = [monitor("all", area(0, 0, 1920, 1080), 3.0)];
    let by = point(px(10.0), px(10.0));
    carry(window.0, by, POINT { x: 700, y: 400 }, &displays).unwrap();
    assert_eq!(DRAWN.get(), 3.0);
    let held = area_of(window.0).unwrap();
    says_the_scale(window.0, 1.5, area(0, 0, 50, 50));
    assert_eq!(TOLD.get(), 3.0, "Windows' own word waits");
    assert_eq!(area_of(window.0).unwrap(), held);
    let place = area(120, 90, 480, 270);
    put(window.0, place, SET_WINDOW_POS_FLAGS(0)).unwrap();
    // SAFETY: a plain question about this test's own window.
    let own = unsafe { GetDpiForWindow(window.0) } as f32 / USER_DEFAULT_SCREEN_DPI as f32;
    assert_eq!(DRAWN.get(), own);
    assert_eq!(area_of(window.0).unwrap(), place);
    let larger = area(120, 90, 720, 405);
    says_the_scale(window.0, 1.5, larger);
    assert_eq!(DRAWN.get(), 1.5, "and it hears of a new one");
    assert_eq!(area_of(window.0).unwrap(), larger);
}

/// Windows itself swaps the two, where somebody asked for that: what comes as the left one
/// is the main one.
#[test]
fn only_the_main_button_holds_a_tile() {
    let window = Unseen::new();
    refuse_the_keyboard(window.0).unwrap();
    for (down, up) in [
        (WM_RBUTTONDOWN, WM_RBUTTONUP),
        (WM_MBUTTONDOWN, WM_MBUTTONUP),
    ] {
        window.hears(down);
        assert!(!held(), "another button");
        window.hears(up);

        window.hears(WM_LBUTTONDOWN);
        assert!(held());
        window.hears(down);
        window.hears(up);
        assert!(held(), "a click of another one meanwhile");
        window.hears(WM_LBUTTONUP);
        assert!(!held(), "let go");
    }
    // Another window takes the mouse: nobody would tell of the button coming up.
    window.hears(WM_LBUTTONDOWN);
    let other = Unseen::new();
    // SAFETY: as in `as_gpui`.
    unsafe { SetCapture(other.0) };
    assert!(!held(), "taken away");
    unsafe { ReleaseCapture() }.unwrap();
}

/// Before Windows 10 version 2004, where Windows says yes and shows an empty box, and where
/// it refuses: whoever watches a recording or a call in another program would see the
/// people in yours, or that box.
#[test]
fn nothing_pops_out_where_windows_cant_leave_a_tile_out_of_captures() {
    fn refuses(_: HWND) -> Result<()> {
        Err(windows::Win32::Foundation::ERROR_INVALID_PARAMETER.into())
    }
    for (build, offered) in [
        (None, false),
        (Some(18363), false),
        (Some(19040), false),
        (Some(19041), true),
        (Some(26100), true),
    ] {
        let ports = ports_if(build, keep_out_of_captures);
        assert_eq!(ports.is_some(), offered, "{build:?}");
        assert!(ports_if(build, refuses).is_none(), "{build:?} refuses");
    }
    assert!(ports().is_some(), "this Windows");
    let window = Unseen::new();
    assert!(afloat(window.0, refuses).is_none(), "nor opened");
    assert!(afloat(window.0, keep_out_of_captures).is_some());
}
