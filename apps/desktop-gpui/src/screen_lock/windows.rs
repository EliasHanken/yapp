//! Windows tells a window that asked when its session locks or is switched away
//! (`WM_WTSSESSION_CHANGE`), and when the computer goes to sleep (`WM_POWERBROADCAST`).
//! GPUI's window doesn't pass that on, so a window of our own that is never shown, on a
//! thread of its own, asks for it. Sleep must be asked for by name: such a window gets no
//! broadcasts.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::cell::RefCell;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW, GetMessageW,
    HWND_MESSAGE, MSG, PBT_APMSUSPEND, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_CONSOLE_DISCONNECT,
    WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK,
};
use windows::core::w;

use super::News;
use crate::lifecycle::PutAway;

type Tell = Box<dyn Fn(News)>;

thread_local! {
    /// What the window on this thread calls with its news.
    static TELL: RefCell<Option<Tell>> = const { RefCell::new(None) };
}

/// Call `tell` each time the session locks or is switched away, or the computer goes to
/// sleep, on a thread of its own, while the app runs. Before that, once Windows has promised
/// to say both, that it will.
pub(super) fn watch(tell: impl Fn(News) + Send + 'static) {
    let started = std::thread::Builder::new()
        .name("yapp-screen-lock".into())
        .spawn(move || {
            TELL.with(|t| *t.borrow_mut() = Some(Box::new(tell)));
            if let Err(e) = listen() {
                log::warn!("a locked screen won't end the camera or a shared terminal: {e}");
            }
        });
    if let Err(e) = started {
        log::warn!("a locked screen won't end the camera or a shared terminal: {e}");
    }
}

/// Make the window, ask for the news, and hand it on until the app ends.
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
        // Without the one, the other is still worth having.
        let sleep =
            RegisterSuspendResumeNotification(HANDLE(window.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION)?;
        match sleep {
            Ok(_) => say(News::TellsOfLocks(true)),
            Err(e) => {
                log::warn!("sleep won't end the camera or a shared terminal: {e}");
            }
        }
        let mut message = MSG::default();
        // 0 when asked to quit, -1 on an error: either way there's nothing more to hear.
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

fn say(news: News) {
    TELL.with(|tell| {
        if let Some(tell) = tell.borrow().as_ref() {
            tell(news);
        }
    });
}

/// The window's messages.
extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(away) = put_away(message, w) {
        say(News::Away(away));
    }
    // SAFETY: the arguments are the ones Windows gave this window.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// How `message` says the app is put away, if it does.
fn put_away(message: u32, w: WPARAM) -> Option<PutAway> {
    match (message, u32::try_from(w.0).ok()?) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some(PutAway::ScreenLocked),
        (WM_WTSSESSION_CHANGE, WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT) => {
            Some(PutAway::SwitchedUser)
        }
        (WM_POWERBROADCAST, PBT_APMSUSPEND) => Some(PutAway::Asleep),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        PBT_APMRESUMEAUTOMATIC, WM_CLOSE, WTS_SESSION_UNLOCK,
    };

    use super::*;

    #[test]
    fn a_lock_a_switch_and_sleep_put_the_app_away_and_nothing_else() {
        let away = |message, w: u32| put_away(message, WPARAM(w as usize));
        let session = |change| away(WM_WTSSESSION_CHANGE, change);
        assert_eq!(session(WTS_SESSION_LOCK), Some(PutAway::ScreenLocked));
        assert_eq!(session(WTS_CONSOLE_DISCONNECT), Some(PutAway::SwitchedUser));
        assert_eq!(session(WTS_REMOTE_DISCONNECT), Some(PutAway::SwitchedUser));
        assert_eq!(session(WTS_SESSION_UNLOCK), None);
        let power = |change| away(WM_POWERBROADCAST, change);
        assert_eq!(power(PBT_APMSUSPEND), Some(PutAway::Asleep));
        assert_eq!(power(PBT_APMRESUMEAUTOMATIC), None);
        assert_eq!(away(WM_CLOSE, WTS_SESSION_LOCK), None);
    }
}
