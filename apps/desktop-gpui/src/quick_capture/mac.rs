//! The window settings GPUI doesn't offer. On macOS closing YAPP's window hides the app
//! (`lifecycle`), and a hidden app's windows don't show unless they say they can't be
//! hidden.
#![allow(unsafe_code)] // AppKit, through GPUI's raw handle; the block says why it's sound.

use gpui::Window;
use objc2_app_kit::NSView;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Show `window` even while the app is hidden, without unhiding the rest of it. Answers
/// with its window number, which is what ScreenCaptureKit knows it by.
pub(crate) fn float(window: &Window) -> Option<u64> {
    let handle = match HasWindowHandle::window_handle(window) {
        Ok(handle) => handle,
        Err(e) => {
            log::warn!("quick capture may not show while YAPP is hidden: {e}");
            return None;
        }
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI's handle holds its window's live view, borrowed for this call, on the
    // main thread, where GPUI runs all window code.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let window = view.window()?;
    window.setCanHide(false);
    window.orderFrontRegardless();
    // It has one only now that it's on screen; below 1 it still has none.
    u64::try_from(window.windowNumber()).ok().filter(|n| *n > 0)
}
