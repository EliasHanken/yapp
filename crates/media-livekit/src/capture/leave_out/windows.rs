//! This process's windows, as Windows lists them, and `SetWindowDisplayAffinity`.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::ffi::c_void;
use std::sync::Mutex;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetPropW, GetWindowDisplayAffinity, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, SetPropW, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    WINDOW_DISPLAY_AFFINITY,
};
use windows::core::{BOOL, PCWSTR, w};

use super::{CaptureError, LeftOut, OurWindow, OurWindows, Shares};
use crate::capture::win_build;

/// Windows 10 2004, the first that leaves a window out. Before it the same call paints the
/// window black in every capture instead, hiding what is behind it.
const FIRST_BUILD: u32 = 19041;

/// What we note on a window that stays out always. It goes with the window, so another one
/// that gets its number later doesn't have it.
const ALWAYS_OUT: PCWSTR = w!("YAPP.AlwaysOutOfCaptures");
/// Any value but none.
const NOTED: HANDLE = HANDLE(std::ptr::dangling_mut());

static SHARES: Mutex<Shares> = Mutex::new(Shares::none());

/// Whether this Windows can leave a window out of captures.
pub(in crate::capture) fn supported() -> bool {
    win_build::number().is_some_and(|build| build >= FIRST_BUILD)
}

/// Keep this app's windows out of every capture while the answer lives; none where
/// Windows can't.
pub(in crate::capture) fn leave_out() -> Option<LeftOut<'static, ThisProcess>> {
    supported().then(|| LeftOut::new(&SHARES, ThisProcess))
}

/// Keep this window of ours out of every capture until it closes, also when a share ends.
/// Takes no lock: a share may hold it while it waits for the thread with our windows.
pub(in crate::capture) fn keep_out(window: u64) -> Result<(), CaptureError> {
    let id = window as isize;
    // First, so that a share that ends right now sees it.
    // SAFETY: Windows checks the handle. The value is a number that nobody uses as a handle.
    let noted = unsafe { SetPropW(HWND(id as *mut c_void), ALWAYS_OUT, Some(NOTED)) };
    // Out for now at least, if it couldn't be noted.
    set(id, WDA_EXCLUDEFROMCAPTURE)
        .and(noted)
        .map_err(|e| CaptureError::Failed(e.to_string()))
}

/// Those of `windows` that stay out always are out now, whatever happened since. Others are
/// left as they are: a closed one's number may be another window's by now.
pub(in crate::capture) fn still_out(windows: &[u64]) {
    for window in windows {
        let id = *window as isize;
        if ThisProcess.is_always_out(id) {
            ThisProcess.leave_out(id);
        }
    }
}

/// The top-level windows of this process.
pub(in crate::capture) struct ThisProcess;

impl OurWindows for ThisProcess {
    fn all(&self) -> Result<Vec<OurWindow>, CaptureError> {
        let mut ours: Vec<OurWindow> = Vec::new();
        // SAFETY: `note` takes the parameter as the list it is, which outlives the call;
        // Windows calls it on this thread, before returning.
        unsafe { EnumWindows(Some(note), LPARAM(&raw mut ours as isize)) }
            .map_err(|e| CaptureError::Failed(e.to_string()))?;
        Ok(ours)
    }

    fn is_left_out(&self, id: isize) -> bool {
        affinity(id).is_ok_and(|now| now == WDA_EXCLUDEFROMCAPTURE)
    }

    fn leave_out(&self, id: isize) -> bool {
        set(id, WDA_EXCLUDEFROMCAPTURE)
            // Refused again at each look, ten times a second: too often for `debug`.
            .inspect_err(|e| tracing::trace!(error = %e, "a window stays in the share"))
            .is_ok()
    }

    fn put_back(&self, id: isize) {
        // It may have closed since.
        let _ = set(id, WDA_NONE);
    }

    fn is_always_out(&self, id: isize) -> bool {
        // SAFETY: Windows checks the handle.
        unsafe { GetPropW(HWND(id as *mut c_void), ALWAYS_OUT) == NOTED }
    }
}

fn affinity(id: isize) -> windows::core::Result<WINDOW_DISPLAY_AFFINITY> {
    let mut affinity = 0;
    // SAFETY: Windows checks the handle; a number of ours to write to.
    unsafe { GetWindowDisplayAffinity(HWND(id as *mut c_void), &mut affinity) }?;
    Ok(WINDOW_DISPLAY_AFFINITY(affinity))
}

fn set(id: isize, affinity: WINDOW_DISPLAY_AFFINITY) -> windows::core::Result<()> {
    // SAFETY: Windows checks the handle, and refuses one that is gone or another
    // process's.
    unsafe { SetWindowDisplayAffinity(HWND(id as *mut c_void), affinity) }
}

/// Whether the window `id`, as the capturer numbers it, is this process's; `None` if
/// Windows doesn't say, as for one that closed.
pub(in crate::capture) fn is_ours(id: u64) -> Option<bool> {
    process_of(HWND(id as usize as *mut c_void)).map(|process| process == std::process::id())
}

/// The program `window` belongs to.
fn process_of(window: HWND) -> Option<u32> {
    let mut process = 0;
    // SAFETY: Windows checks the handle; a number of ours to write to.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (thread != 0 && process != 0).then_some(process)
}

/// Adds `window` to the list behind `ours`, if it is this process's.
extern "system" fn note(window: HWND, ours: LPARAM) -> BOOL {
    if process_of(window) == Some(std::process::id()) {
        // SAFETY: the list `all` passed, which nothing else touches during its call.
        let ours = unsafe { &mut *(ours.0 as *mut Vec<OurWindow>) };
        ours.push(OurWindow {
            id: window.0 as isize,
            visible: on_screen(window),
        });
    }
    true.into()
}

/// Whether a capture of the screen could show `window`. Windows calls one of no size
/// visible too: a program started from a terminal has such a console window, which it
/// can't leave out, and which shows nothing.
fn on_screen(window: HWND) -> bool {
    let mut place = RECT::default();
    // SAFETY: only reads the window's state, the second into a place of ours.
    let (visible, placed) = unsafe {
        (
            IsWindowVisible(window).as_bool(),
            GetWindowRect(window, &mut place),
        )
    };
    let empty = placed.is_ok() && (place.right <= place.left || place.bottom <= place.top);
    visible && !empty
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetDesktopWindow, MSG, PM_REMOVE,
        PeekMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WS_POPUP, WS_VISIBLE,
    };

    use super::*;

    fn affinity(window: HWND) -> WINDOW_DISPLAY_AFFINITY {
        super::affinity(window.0 as isize).expect("the window is open")
    }

    /// Run `work` on another thread, as a share does, while this one answers its window's
    /// messages, as the app does.
    fn meanwhile<T: Send>(work: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|s| {
            let working = s.spawn(work);
            while !working.is_finished() {
                let mut message = MSG::default();
                // SAFETY: a message of ours to write to, handed on as it came.
                unsafe {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                }
                std::thread::yield_now();
            }
            working.join().expect("no panic")
        })
    }

    /// A window of this process, shown, this many pixels wide and high.
    fn shown(side: i32) -> HWND {
        window(side, WS_POPUP | WS_VISIBLE)
    }

    fn window(side: i32, style: WINDOW_STYLE) -> HWND {
        // SAFETY: a plain window of a class Windows has, which the test closes on this
        // thread.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("YAPP's test of leaving a window out"),
                style,
                0,
                0,
                side,
                side,
                None,
                None,
                None,
                None,
            )
        }
        .expect("a window opens")
    }

    #[test]
    fn a_window_of_no_size_isnt_on_screen_even_if_windows_calls_it_visible() {
        let (window, empty) = (shown(64), shown(0));
        let on_screen = |window: HWND| {
            let ours = ThisProcess.all().expect("they are listed");
            let found = ours.iter().find(|w| w.id == window.0 as isize);
            found.expect("it is listed").visible
        };
        assert!(on_screen(window));
        assert!(!on_screen(empty));
        for window in [window, empty] {
            // SAFETY: the windows made above, on their own thread.
            unsafe { DestroyWindow(window) }.expect("it closes");
        }
    }

    #[test]
    fn a_window_is_known_as_ours_or_another_programs_until_it_closes() {
        let window = shown(64);
        let id = window.0 as usize as u64;
        assert_eq!(is_ours(id), Some(true));
        // SAFETY: a plain getter. The desktop is Windows' own.
        let desktop = unsafe { GetDesktopWindow() };
        assert_eq!(is_ours(desktop.0 as usize as u64), Some(false));
        // SAFETY: the window made above, on its own thread.
        unsafe { DestroyWindow(window) }.expect("it closes");
        assert_eq!(is_ours(id), None);
    }

    // One test for both: the shares of this process are counted together.
    #[test]
    fn windows_leaves_a_window_of_ours_out_until_the_share_ends_and_a_card_always() {
        let (window, card) = (shown(64), window(64, WS_POPUP));
        assert_eq!(affinity(window), WDA_NONE);
        keep_out(card.0 as u64).expect("it's ours");
        assert_eq!(affinity(card), WDA_EXCLUDEFROMCAPTURE);

        let share = meanwhile(|| {
            let share = leave_out().expect("Windows 10 2004 or later");
            share.look_again();
            share
        });
        assert_eq!(affinity(window), WDA_EXCLUDEFROMCAPTURE);
        assert_eq!(affinity(card), WDA_EXCLUDEFROMCAPTURE);

        meanwhile(move || drop(share));
        assert_eq!(affinity(window), WDA_NONE, "screenshots show it again");
        assert_eq!(affinity(card), WDA_EXCLUDEFROMCAPTURE, "it never does");
        for window in [window, card] {
            // SAFETY: the windows made above, on their own thread.
            unsafe { DestroyWindow(window) }.expect("it closes");
        }
        assert!(
            keep_out(card.0 as u64).is_err(),
            "a window that's gone is said"
        );
    }
}
