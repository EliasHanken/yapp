//! The window settings GPUI doesn't offer. On macOS closing YAPP's window hides the app
//! (`lifecycle`), and a hidden app's windows don't show unless they say they can't be
//! hidden.
#![allow(unsafe_code)] // AppKit, through GPUI's raw handle; the block says why it's sound.

use gpui::Window;
use objc2_app_kit::NSView;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Show `window` even while the app is hidden, without unhiding the rest of it.
pub(crate) fn float(window: &Window) {
    let handle = match HasWindowHandle::window_handle(window) {
        Ok(handle) => handle,
        Err(e) => return log::warn!("quick capture may not show while YAPP is hidden: {e}"),
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: GPUI's handle holds its window's live view, borrowed for this call, on the
    // main thread, where GPUI runs all window code.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    if let Some(window) = view.window() {
        window.setCanHide(false);
        window.orderFrontRegardless();
    }
}
