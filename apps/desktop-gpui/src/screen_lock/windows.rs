//! Windows tells a window that asked when its session locks (`WM_WTSSESSION_CHANGE`).
//! GPUI's window doesn't pass that on, so a window of our own that is never shown, on a
//! thread of its own, asks for it.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
    RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_WTSSESSION_CHANGE, WNDCLASSW,
    WTS_SESSION_LOCK,
};
use windows::core::w;

thread_local! {
    /// What the window on this thread calls when the session locks.
    static LOCKED: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Call `locked` each time the session locks, on a thread of its own, while the app runs.
pub(super) fn watch(locked: impl Fn() + Send + 'static) {
    let started = std::thread::Builder::new()
        .name("yapp-screen-lock".into())
        .spawn(move || {
            LOCKED.with(|l| *l.borrow_mut() = Some(Box::new(locked)));
            if let Err(e) = listen() {
                log::warn!("the camera won't turn off when the screen locks: {e}");
            }
        });
    if let Err(e) = started {
        log::warn!("the camera won't turn off when the screen locks: {e}");
    }
}

/// Make the window, ask for its session's changes, and hand them on until the app ends.
fn listen() -> windows::core::Result<()> {
    let class = w!("YAPPScreenLock");
    // SAFETY: the class's strings are static and its procedure has the right shape; the
    // window belongs to this thread, which hands its messages on right below.
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            class,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )?;
        WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION)?;
        let mut message = MSG::default();
        // 0 when asked to quit, -1 on an error: either way there's nothing more to hear.
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// The window's messages.
extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_WTSSESSION_CHANGE && w.0 == WTS_SESSION_LOCK as usize {
        LOCKED.with(|locked| {
            if let Some(locked) = locked.borrow().as_ref() {
                locked();
            }
        });
    }
    // SAFETY: the arguments are the ones Windows gave this window.
    unsafe { DefWindowProcW(window, message, w, l) }
}
