//! A popped-out tile's window on Windows, where GPUI stops: GPUI's pop-up kind already is
//! above other apps' windows and out of the taskbar. This adds that no click gives it the
//! keyboard, that it's left out of pictures of the screen, and moving it across displays.
//! It is an ordinary window of YAPP's own: nothing goes into any other program.
//!
//! Windows counts the desktop in pixels, and each display has its own scale. The rest of the
//! app counts in points (`ports.rs`). A display begins at the same number in both, and is
//! counted in points of its own from there: as none has a scale under 100 %, no two overlap.
//!
//! Windows gives a window the scale of the display with most of it. A dragged tile that
//! followed would change its size there, be mostly on the other display with that, and change
//! back, for as long as the pointer rests. So while one is dragged, GPUI hears of scales from
//! here alone: that of the display the pointer is on.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, Pixels, Point, Size, Window, point, px, size};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EDD_GET_DEVICE_INTERFACE_NAME, GWL_EXSTYLE, GWL_STYLE,
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, MA_NOACTIVATE,
    MONITORINFOF_PRIMARY, PostMessageW, SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, USER_DEFAULT_SCREEN_DPI, WINDOW_EX_STYLE, WM_APP, WM_CAPTURECHANGED,
    WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE,
    WM_NCDESTROY, WM_POINTERACTIVATE, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    WS_EX_NOACTIVATE, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use super::placing::display_of;
use super::ports::{Display, Floating, Ports};
use crate::quick_capture::windows::keep_out_of_captures;
use crate::staying::handle;
use crate::staying::windows::dark::build;

/// Asks a tile's window to take the keyboard. Posted, as Windows tells GPUI at once and GPUI
/// may be in the middle of something. (GPUI's own messages begin at `WM_USER`.)
const TAKE_KEYBOARD: u32 = WM_APP + 851;
/// Which of a window's additions this one is.
const OURS: usize = 851;
/// Windows 10 version 2004. Before it, Windows doesn't refuse to leave a window out of
/// captures: it shows an empty box in its place.
const FIRST_BUILD: u32 = 19041;

/// The tile that is dragged.
#[derive(Clone, Copy)]
struct Carried {
    window: HWND,
    /// The dots per inch that GPUI was told last.
    dpi: u32,
    size: Size<Pixels>,
}

thread_local! {
    static CARRIED: Cell<Option<Carried>> = const { Cell::new(None) };
    /// The main button went down on a tile and isn't up yet.
    static HELD: Cell<bool> = const { Cell::new(false) };
    /// The next word of a scale is [`rescale`]'s, not Windows' own.
    static RESCALES: Cell<bool> = const { Cell::new(false) };
}

/// Windows' ports. None where it can't leave a window out of recordings and pictures of the
/// screen: who watches one made by another program would see the people in your call, or an
/// empty box (before Windows 10 version 2004). So nothing pops out there.
pub(crate) fn ports() -> Option<Ports> {
    ports_if(build(), keep_out_of_captures)
}

/// `build` is Windows' own number. Newer ones are tried all the same: one may still refuse.
fn ports_if(build: Option<u32>, keep_out: fn(HWND) -> Result<()>) -> Option<Ports> {
    if build.is_none_or(|build| build < FIRST_BUILD) {
        log::info!("nothing pops out: this Windows can't leave a tile out of recordings");
        return None;
    }
    if let Err(e) = tried(keep_out) {
        log::info!("nothing pops out: Windows can't leave a tile out of recordings: {e}");
        return None;
    }
    Some(Ports {
        float,
        displays: || monitors().iter().map(Monitor::display).collect(),
        pointer,
        drag: None,
        held,
        pointed_at: Some(Window::is_window_hovered),
        give_keyboard: |window| {
            // Not GPUI's `activate_window`: that puts the window where it was made, and
            // presses Alt for the whole computer.
            let Some(window) = handle(window) else { return };
            // SAFETY: a plain call with values only; a handle whose window is gone is refused.
            let asked = unsafe { PostMessageW(Some(window), TAKE_KEYBOARD, WPARAM(0), LPARAM(0)) };
            warn("a tile wasn't given the keyboard", asked);
        },
    })
}

/// `keep_out` tried on a window that's never shown.
fn tried(keep_out: fn(HWND) -> Result<()>) -> Result<()> {
    // SAFETY: a plain window of a class Windows has, closed on this thread.
    unsafe {
        let (class, none) = (w!("STATIC"), WINDOW_EX_STYLE(0));
        let window = CreateWindowExW(
            none, class, None, WS_POPUP, 0, 0, 1, 1, None, None, None, None,
        )?;
        let done = keep_out(window);
        DestroyWindow(window)?;
        done
    }
}

/// See [`super::ports::Ports::float`].
fn float(window: &Window) -> Option<Floating> {
    afloat(handle(window)?, keep_out_of_captures)
}

fn afloat(window: HWND, keep_out: fn(HWND) -> Result<()>) -> Option<Floating> {
    if let Err(e) = refuse_the_keyboard(window) {
        log::warn!("a popped-out tile would take the keyboard: not opened: {e}");
        return None;
    }
    if let Err(e) = keep_out(window) {
        log::warn!("a popped-out tile would be in recordings of the screen: not opened: {e}");
        return None;
    }
    Some(Floating {
        place: Rc::new(move |at| {
            // None: no display for a moment. It's put again once there is one.
            if let Some(area) = pixels(&monitors(), at) {
                warn(
                    "a tile wasn't put in place",
                    put(window, area, SWP_SHOWWINDOW),
                );
            }
        }),
        carry: Rc::new(move |by| {
            if let Some(pointer) = cursor() {
                warn(
                    "a tile wasn't moved",
                    carry(window, by, pointer, &monitors()),
                );
            }
        }),
        at: Rc::new(move || points(&monitors(), area_of(window).ok()?)),
    })
}

/// See [`super::ports::Ports::pointer`].
fn pointer() -> Option<Point<Pixels>> {
    let at = cursor()?;
    let area = RECT {
        left: at.x,
        top: at.y,
        right: at.x,
        bottom: at.y,
    };
    Some(points(&monitors(), area)?.origin)
}

/// See [`super::ports::Ports::held`]. GPUI has a tile's window hear all of the mouse from
/// the press until the button is let go. Windows' own answer (`GetAsyncKeyState`) is always
/// "no" while a program run as administrator is in front.
fn held() -> bool {
    HELD.get()
}

fn warn(what: &str, done: Result<()>) {
    if let Err(e) = done {
        log::warn!("{what}: {e}");
    }
}

fn cursor() -> Option<POINT> {
    let mut at = POINT::default();
    // SAFETY: answered into a place of ours. It fails on the lock screen.
    unsafe { GetCursorPos(&mut at) }.ok().map(|()| at)
}

/// Have `window` never come to the front by itself or by a click, and without the unseen
/// frame that Windows gives GPUI's pop-ups, so that it covers what it's told to.
fn refuse_the_keyboard(window: HWND) -> Result<()> {
    // SAFETY: a window of this thread's, and a procedure of the right shape that needs
    // nothing kept for it. The styles are numbers.
    unsafe {
        // The style alone isn't enough: GPUI says yes to every click that asks.
        SetWindowSubclass(window, Some(procedure), OURS, 0).ok()?;
        let more = GetWindowLongPtrW(window, GWL_EXSTYLE) | WS_EX_NOACTIVATE.0 as isize;
        SetWindowLongPtrW(window, GWL_EXSTYLE, more);
        SetWindowLongPtrW(window, GWL_STYLE, WS_POPUP.0 as isize);
    }
    Ok(())
}

/// Hears each message to a tile's window before GPUI does.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let is_carried = || CARRIED.get().is_some_and(|tile| tile.window == window);
    match message {
        // Windows' own, by where most of it is. It's told that once it's put somewhere.
        WM_DPICHANGED if !RESCALES.take() && is_carried() => return LRESULT(0),
        WM_LBUTTONDOWN => {
            // SAFETY: handed on as it came. GPUI takes the mouse with that.
            let heard = unsafe { DefSubclassProc(window, message, w, l) };
            HELD.set(true);
            return heard;
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => HELD.set(false),
        // At any other button that comes up, GPUI would let go of the mouse, and of the tile.
        WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN
        | WM_XBUTTONUP
            if HELD.get() =>
        {
            return LRESULT(0);
        }
        // Not to the front, and the press counts all the same: a mouse, and a finger or a pen.
        WM_MOUSEACTIVATE | WM_POINTERACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        TAKE_KEYBOARD => {
            // SAFETY: a plain call. Windows allows it as YAPP is in front, where it was asked.
            if !unsafe { SetForegroundWindow(window) }.as_bool() {
                log::warn!("Windows didn't let a tile have the keyboard");
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            if is_carried() {
                CARRIED.set(None);
            }
            HELD.set(false);
            // SAFETY: takes off what `refuse_the_keyboard` put on, on the same thread.
            let _ = unsafe { RemoveWindowSubclass(window, Some(procedure), OURS) };
        }
        _ => {}
    }
    // SAFETY: handed on as it came.
    unsafe { DefSubclassProc(window, message, w, l) }
}

/// Where `window` is, in pixels.
fn area_of(window: HWND) -> Result<RECT> {
    let mut area = RECT::default();
    // SAFETY: answered into a place of ours; a handle whose window is gone is refused.
    unsafe { GetWindowRect(window, &mut area) }?;
    Ok(area)
}

/// Put `window` exactly on `area`, above other windows. `more`: whether to show it.
///
/// It stays above them because GPUI made it so. A window made otherwise may not become so
/// later: some time after YAPP started, Windows says "done" and does nothing.
fn put(window: HWND, area: RECT, more: SET_WINDOW_POS_FLAGS) -> Result<()> {
    let was_carried = CARRIED.get().is_some_and(|tile| tile.window == window);
    if was_carried {
        CARRIED.set(None);
        // First: GPUI draws with a new scale only once the window changes after it was told.
        // SAFETY: a plain question; a handle whose window is gone is refused.
        rescale(window, unsafe { GetDpiForWindow(window) }, area);
    }
    // On a display of another scale, GPUI takes the size that Windows suggests as it comes
    // there, which is this one scaled once more. The second time it's there already.
    for _ in 0..2 {
        // SAFETY: a plain call with values only; a handle whose window is gone is refused.
        unsafe {
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                SWP_NOACTIVATE | SWP_FRAMECHANGED | more,
            )
        }?;
        if area_of(window)? == area {
            break;
        }
    }
    Ok(())
}

/// Tell GPUI that `window` has this many dots per inch now, and to cover `area`, as Windows
/// does. No message of our own, as that would carry an address, which others could make up.
fn rescale(window: HWND, dpi: u32, area: RECT) {
    let (dpi, area) = (dpi as usize, LPARAM(&raw const area as isize));
    // SAFETY: to a tile's window, on its own thread; the place outlives the call.
    unsafe {
        RESCALES.set(true);
        let dpi = WPARAM((dpi << 16) | dpi);
        SendMessageW(window, WM_DPICHANGED, Some(dpi), Some(area));
        RESCALES.set(false);
    }
}

/// Have the point `by` of `window` come under the `pointer`, in pixels all the way: near the
/// edge of two displays with different scales, points would leave the pointer. Its scale is
/// that of the display the pointer is on, until it's [`put`] somewhere.
fn carry(window: HWND, by: Point<Pixels>, pointer: POINT, monitors: &[Monitor]) -> Result<()> {
    let tile = match CARRIED.get().filter(|tile| tile.window == window) {
        Some(tile) => tile,
        None => {
            // SAFETY: a plain question; a handle whose window is gone is refused.
            let dpi = unsafe { GetDpiForWindow(window) };
            let (now, scale) = (area_of(window)?, scale_of(dpi));
            let points = |pixels: i32| px(pixels as f32 / scale);
            let size = size(points(now.right - now.left), points(now.bottom - now.top));
            Carried { window, dpi, size }
        }
    };
    let at = RECT {
        left: pointer.x,
        top: pointer.y,
        right: pointer.x + 1,
        bottom: pointer.y + 1,
    };
    let dpi = monitor_of(monitors, at).map_or(tile.dpi, |on| dpi_of(on.scale));
    CARRIED.set(Some(Carried { dpi, ..tile }));
    let scale = scale_of(dpi);
    let (left, top) = (
        pointer.x - scaled(by.x, scale),
        pointer.y - scaled(by.y, scale),
    );
    if dpi != tile.dpi {
        let area = RECT {
            left,
            top,
            right: left + scaled(tile.size.width, scale),
            bottom: top + scaled(tile.size.height, scale),
        };
        rescale(window, dpi, area);
        return Ok(());
    }
    let how = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE;
    // SAFETY: a plain call with values only; a handle whose window is gone is refused.
    unsafe { SetWindowPos(window, None, left, top, 0, 0, how) }
}

fn scale_of(dpi: u32) -> f32 {
    dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32
}

fn dpi_of(scale: f32) -> u32 {
    (scale * USER_DEFAULT_SCREEN_DPI as f32).round() as u32
}

fn scaled(points: Pixels, scale: f32) -> i32 {
    (f32::from(points) * scale).round() as i32
}

/// A display as Windows has it, in pixels.
#[derive(Debug, Clone, PartialEq)]
struct Monitor {
    name: String,
    all: RECT,
    /// Without the taskbar.
    room: RECT,
    /// Pixels to a point.
    scale: f32,
}

impl Monitor {
    fn to_points(&self, area: RECT) -> Bounds<Pixels> {
        let (left, top) = (self.all.left, self.all.top);
        let along = |from: i32, at: i32| px(from as f32 + (at - from) as f32 / self.scale);
        Bounds::from_corners(
            point(along(left, area.left), along(top, area.top)),
            point(along(left, area.right), along(top, area.bottom)),
        )
    }

    fn to_pixels(&self, at: Bounds<Pixels>) -> RECT {
        let along = |from: i32, at: Pixels| from + scaled(at - px(from as f32), self.scale);
        let (left, top) = (
            along(self.all.left, at.left()),
            along(self.all.top, at.top()),
        );
        RECT {
            left,
            top,
            right: left + scaled(at.size.width, self.scale),
            bottom: top + scaled(at.size.height, self.scale),
        }
    }

    fn display(&self) -> Display {
        Display {
            name: self.name.clone(),
            all: self.to_points(self.all),
            room: self.to_points(self.room),
        }
    }
}

/// `area` in points of the display its middle is on, or the nearest one.
fn points(monitors: &[Monitor], area: RECT) -> Option<Bounds<Pixels>> {
    Some(monitor_of(monitors, area)?.to_points(area))
}

/// The display that the middle of `area` is on, or the nearest one.
fn monitor_of(monitors: &[Monitor], area: RECT) -> Option<&Monitor> {
    // Pixels, for once, in the type that points have: only to find the display.
    let plain = |area: RECT| {
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        Bounds::new(
            point(px(area.left as f32), px(area.top as f32)),
            size(px(width as f32), px(height as f32)),
        )
    };
    let all: Vec<_> = monitors.iter().map(|m| (m, plain(m.all))).collect();
    display_of(&all, plain(area))
}

/// The pixels a tile `at` this place covers.
fn pixels(monitors: &[Monitor], at: Bounds<Pixels>) -> Option<RECT> {
    let all: Vec<_> = monitors.iter().map(|m| (m, m.to_points(m.all))).collect();
    Some(display_of(&all, at)?.to_pixels(at))
}

/// The displays there are, the main one first.
fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn found(monitor: HMONITOR, _: HDC, _: *mut RECT, all: LPARAM) -> BOOL {
        // SAFETY: the list below, which outlives the call that hands it here.
        unsafe { &mut *(all.0 as *mut Vec<HMONITOR>) }.push(monitor);
        true.into()
    }
    let mut all: Vec<HMONITOR> = Vec::new();
    // SAFETY: `found` runs only during this call, with the list as it was given.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(found), LPARAM(&raw mut all as isize)) };
    let mut read: Vec<(bool, Monitor)> = all.into_iter().filter_map(monitor).collect();
    read.sort_by_key(|(is_main, _)| !is_main);
    read.into_iter().map(|(_, monitor)| monitor).collect()
}

/// What Windows says of a display, and whether it's the main one. None: it's gone already.
fn monitor(handle: HMONITOR) -> Option<(bool, Monitor)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    let (mut across, mut down) = (0, 0);
    // SAFETY: plain questions, answered into values of ours that say their own size. The name
    // that is read ends with a zero, and is ours too.
    let has_name = unsafe {
        GetMonitorInfoW(handle, (&raw mut info).cast()).ok().ok()?;
        GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut across, &mut down).ok()?;
        let on = PCWSTR(info.szDevice.as_ptr());
        EnumDisplayDevicesW(on, 0, &mut device, EDD_GET_DEVICE_INTERFACE_NAME).as_bool()
    };
    // The monitor's own: "DISPLAY1" may be another one tomorrow.
    let name = match has_name && device.DeviceID[0] != 0 {
        true => &device.DeviceID[..],
        false => &info.szDevice[..],
    };
    let name = name.split(|c| *c == 0).next().unwrap_or_default();
    let info = info.monitorInfo;
    let monitor = Monitor {
        name: String::from_utf16_lossy(name),
        all: info.rcMonitor,
        room: info.rcWork,
        scale: scale_of(across),
    };
    Some((info.dwFlags & MONITORINFOF_PRIMARY != 0, monitor))
}

#[cfg(test)]
mod by_hand;
#[cfg(test)]
mod tests;
