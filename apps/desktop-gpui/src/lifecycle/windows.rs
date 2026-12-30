//! Putting a window right that Windows opened somewhere else than it was asked to.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use gpui::{Bounds, Pixels, Size, point, px, size};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, IsIconic, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    USER_DEFAULT_SCREEN_DPI,
};

/// Have `window`, just opened, stand whole on its display with `inside` in it.
pub(super) fn settle(window: HWND, inside: Size<Pixels>) {
    if let Err(e) = put_right(window, inside) {
        log::warn!("the window stays as Windows opened it: {e}");
    }
}

fn put_right(window: HWND, inside: Size<Pixels>) -> windows::core::Result<()> {
    let (mut whole, mut within) = (RECT::default(), RECT::default());
    let mut display = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain questions, answered into values of our own that say their size; a handle
    // whose window is gone is refused.
    let scale = unsafe {
        if IsZoomed(window).as_bool() || IsIconic(window).as_bool() {
            return Ok(());
        }
        GetWindowRect(window, &mut whole)?;
        GetClientRect(window, &mut within)?;
        GetMonitorInfoW(
            MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
            &mut display,
        )
        .ok()?;
        GetDpiForWindow(window) as f32 / USER_DEFAULT_SCREEN_DPI as f32
    };
    let points = |pixels: i32| px(pixels as f32 / scale);
    let place = |r: RECT| {
        Bounds::from_corners(
            point(points(r.left), points(r.top)),
            point(points(r.right), points(r.bottom)),
        )
    };
    let adds = size(
        points(whole.right - whole.left - within.right),
        points(whole.bottom - whole.top - within.bottom),
    );
    let Some(right) = super::fitting::corrected(place(whole), place(display.rcWork), inside, adds)
    else {
        return Ok(());
    };
    let pixels = |points: Pixels| (f32::from(points) * scale).round() as i32;
    let (left, top) = (pixels(right.left()), pixels(right.top()));
    let (width, height) = (pixels(right.right()) - left, pixels(right.bottom()) - top);
    log::info!("the window opened at {whole:?}: now {width}x{height} at {left},{top}");
    // SAFETY: a plain call with values only; a handle whose window is gone is refused.
    unsafe {
        SetWindowPos(
            window,
            None,
            left,
            top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    use super::*;

    /// A window of the size given, with its corner above and left of the main display. It's
    /// never shown.
    fn hidden(width: i32, height: i32) -> HWND {
        // SAFETY: a class that is always there, static strings, and a window of this thread.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("settling"),
                WS_OVERLAPPEDWINDOW,
                -20,
                -20,
                width,
                height,
                None,
                None,
                None,
                None,
            )
        }
        .expect("a window")
    }

    /// Where the window is, and the free space of its display.
    fn place_and_room(window: HWND) -> (RECT, RECT) {
        let mut place = RECT::default();
        let mut display = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: plain questions about this thread's window, answered into values of ours.
        unsafe {
            GetWindowRect(window, &mut place).expect("its place");
            let on = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(on, &mut display).expect("its display");
        }
        (place, display.rcWork)
    }

    #[test]
    fn a_window_that_opened_too_large_is_put_whole_on_its_display() {
        let window = hidden(1800, 1200);
        settle(window, size(px(600.0), px(400.0)));
        let (place, room) = place_and_room(window);
        assert!(place.left >= room.left && place.top >= room.top);
        assert!(place.right <= room.right && place.bottom <= room.bottom);
        let mut within = RECT::default();
        // SAFETY: as in `place_and_room`; and it's done with after that.
        unsafe {
            GetClientRect(window, &mut within).expect("its inside");
            DestroyWindow(window).expect("it's gone");
        }
        assert_eq!((within.right, within.bottom), (600, 400));
    }
}
