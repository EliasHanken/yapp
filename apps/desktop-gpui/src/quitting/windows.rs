//! What GPUI leaves behind on Windows when the app quits.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::RevokeDragDrop;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, EnumThreadWindows, GCLP_HMODULE, GetClassLongPtrW,
};
use windows::core::BOOL;

/// Close every window that the app opened on this thread. GPUI only hides them, and closes them
/// once it's handed the next messages: after quitting there are none. A window that's still open
/// is told things while Windows takes the program down. If anything ever asked what's in it, as a
/// screen reader does, GPUI then reaches for what's gone already, and the app crashes at its end.
pub(crate) fn close_what_is_left() {
    for window in ours() {
        // SAFETY: windows of this thread, which may close them; a handle whose window went with
        // the one before is refused. The first is what GPUI does before it closes one.
        unsafe {
            let _ = RevokeDragDrop(window);
            let _ = DestroyWindow(window);
        }
    }
}

/// This thread's windows of a kind that the app made up, not Windows itself.
fn ours() -> Vec<HWND> {
    // SAFETY: the name of no module asks for the program itself, which stays loaded.
    let Ok(program) = (unsafe { GetModuleHandleW(None) }) else {
        return Vec::new();
    };
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `note` has the right shape and is only called before this returns, while `all` is
    // there and nobody else has it.
    let _ = unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(note),
            LPARAM(&raw mut all as isize),
        )
    };
    // SAFETY: a plain question about each.
    all.retain(|&window| unsafe { GetClassLongPtrW(window, GCLP_HMODULE) } == program.0 as usize);
    all
}

extern "system" fn note(window: HWND, all: LPARAM) -> BOOL {
    // SAFETY: the list that `ours` passes on, which waits for this.
    unsafe { &mut *(all.0 as *mut Vec<HWND>) }.push(window);
    BOOL(1)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, IsWindow, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW,
        WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    use super::*;

    extern "system" fn procedure(
        window: HWND,
        message: u32,
        w: windows::Win32::Foundation::WPARAM,
        l: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        // SAFETY: the arguments are the ones Windows gave this window.
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    /// One that is never shown.
    fn open(class: PCWSTR) -> HWND {
        // SAFETY: the names are static, and the window belongs to this thread.
        unsafe {
            let (style, title) = (WINDOW_EX_STYLE::default(), w!("left"));
            CreateWindowExW(
                style,
                class,
                title,
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        }
    }

    #[test]
    fn those_of_the_app_are_closed_and_no_others() {
        let class = w!("YAPPQuittingTest");
        // SAFETY: the class's name is static and its procedure has the right shape.
        unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: class,
                hInstance: GetModuleHandleW(None).unwrap().into(),
                ..Default::default()
            });
        }
        let (first, second, windows_own) = (open(class), open(class), open(w!("STATIC")));
        close_what_is_left();
        // SAFETY: plain questions.
        let there = [first, second, windows_own].map(|w| unsafe { IsWindow(Some(w)) }.as_bool());
        assert_eq!(there, [false, false, true]);
        assert!(ours().is_empty());
        // SAFETY: this thread's own.
        unsafe { DestroyWindow(windows_own) }.unwrap();
    }
}
