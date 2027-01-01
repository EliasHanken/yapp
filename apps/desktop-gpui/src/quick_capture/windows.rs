//! The window settings GPUI doesn't offer, on Windows. Its pop-ups are above other windows
//! already, YAPP's own window open or not; these keep them out of every capture (somebody
//! may be watching the screen, and the next picture mustn't have them in it), and lay one
//! over all of its display.
#![allow(unsafe_code)] // Win32, through GPUI's raw handle; each block says why it's sound.

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, HWND_TOPMOST, SWP_NOACTIVATE, SetWindowDisplayAffinity,
    SetWindowPos, WDA_EXCLUDEFROMCAPTURE,
};
use windows::core::Result;

/// Keep `window` out of captures. Answers with its handle, which is what a still leaves it
/// out by.
pub(crate) fn float(window: &Window) -> Option<u64> {
    let window = handle(window)?;
    if let Err(e) = keep_out_of_captures(window) {
        log::warn!("a quick capture window may be seen by people watching the screen: {e}");
    }
    Some(window.0 as u64)
}

/// Lay `window` over all of its display, taskbar included. GPUI takes a window's place from
/// the main display's corner, so on another display it opens somewhere in the middle; and
/// the frame that Windows gives it, if an unseen one, would leave a gap at the edges.
/// Answers with the change itself, for when GPUI isn't in the middle of something: Windows
/// tells it at once.
pub(crate) fn cover(window: &Window) -> Option<super::ports::Spread> {
    let window = handle(window)?;
    Some(Box::new(move || {
        if let Err(e) = display_of(window).and_then(|display| lay_over(window, display)) {
            log::warn!("a quick capture overlay doesn't cover its display: {e}");
        }
    }))
}

fn handle(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

pub(crate) fn keep_out_of_captures(window: HWND) -> Result<()> {
    // SAFETY: Windows checks the handle, and refuses one that's gone or another program's.
    unsafe { SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) }
}

/// The display `window` is on, all of it.
fn display_of(window: HWND) -> Result<RECT> {
    let mut display = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Windows checks the handles, and writes to a structure of ours that says its
    // own size.
    unsafe {
        let on = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(on, &mut display).ok()?;
    }
    Ok(display.rcMonitor)
}

/// Move `window` so that what's inside its frame is exactly `area`.
fn lay_over(window: HWND, area: RECT) -> Result<()> {
    let (mut outside, mut inside, mut corner) =
        (RECT::default(), RECT::default(), POINT::default());
    // SAFETY: Windows checks the handle, and writes to places of ours.
    unsafe {
        GetWindowRect(window, &mut outside)?;
        GetClientRect(window, &mut inside)?;
        ClientToScreen(window, &mut corner).ok()?;
    }
    let (left, top) = (corner.x - outside.left, corner.y - outside.top);
    let frame_width = (outside.right - outside.left) - inside.right;
    let frame_height = (outside.bottom - outside.top) - inside.bottom;
    // SAFETY: as above. It takes no keyboard: which overlay has it was decided before.
    unsafe {
        SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            area.left - left,
            area.top - top,
            area.right - area.left + frame_width,
            area.bottom - area.top + frame_height,
            SWP_NOACTIVATE,
        )
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindowDisplayAffinity, WINDOW_EX_STYLE, WINDOW_STYLE,
        WS_POPUP,
    };
    use windows::core::w;

    use super::*;

    /// A window of this test's that's never shown, closed at the end.
    struct Unseen(HWND);

    impl Unseen {
        fn new(style: WINDOW_STYLE) -> Unseen {
            // SAFETY: a plain window of a class Windows has, closed on this thread.
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("YAPP's test of a capture window"),
                    style,
                    0,
                    0,
                    64,
                    64,
                    None,
                    None,
                    None,
                    None,
                )
            };
            Unseen(window.unwrap())
        }

        /// What's inside its frame, on the screen.
        fn inside(&self) -> RECT {
            let (mut size, mut corner) = (RECT::default(), POINT::default());
            // SAFETY: reads this test's own window into places of ours.
            unsafe {
                GetClientRect(self.0, &mut size).unwrap();
                ClientToScreen(self.0, &mut corner).unwrap();
            }
            RECT {
                left: corner.x,
                top: corner.y,
                right: corner.x + size.right,
                bottom: corner.y + size.bottom,
            }
        }
    }

    impl Drop for Unseen {
        fn drop(&mut self) {
            // SAFETY: the window made above, on its own thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn a_window_shows_exactly_the_area_its_laid_over_whatever_its_frame() {
        let area = RECT {
            left: 120,
            top: 90,
            right: 760,
            bottom: 510,
        };
        // As GPUI makes its pop-ups, which Windows gives a frame; and one without.
        for style in [WINDOW_STYLE(0), WS_POPUP] {
            let window = Unseen::new(style);
            assert_ne!(window.inside(), area);
            lay_over(window.0, area).unwrap();
            assert_eq!(window.inside(), area, "{style:?}");
        }
    }

    #[test]
    fn a_window_is_on_a_display_that_has_a_size() {
        let display = display_of(Unseen::new(WS_POPUP).0).unwrap();
        assert!(display.right > display.left && display.bottom > display.top);
    }

    #[test]
    fn a_capture_window_is_kept_out_of_captures() {
        let window = Unseen::new(WS_POPUP);
        keep_out_of_captures(window.0).unwrap();
        let mut now = 0;
        // SAFETY: reads this test's own window into a number of ours.
        unsafe { GetWindowDisplayAffinity(window.0, &mut now) }.unwrap();
        assert_eq!(now, WDA_EXCLUDEFROMCAPTURE.0);
    }
}
