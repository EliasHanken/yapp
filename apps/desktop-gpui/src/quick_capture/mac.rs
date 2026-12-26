//! The window settings GPUI doesn't offer. On macOS closing YAPP's window hides the app
//! (`lifecycle`), and a hidden app's windows don't show unless they say they can't be
//! hidden.
#![allow(unsafe_code)] // AppKit, through GPUI's raw handle; the block says why it's sound.

use gpui::Window;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow, NSWindowStyleMask};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Show `window` even while the app is hidden, without unhiding the rest of it. Answers
/// with its window number, which is what ScreenCaptureKit knows it by.
pub(crate) fn float(window: &Window) -> Option<u64> {
    let window = appkit_window(window)?;
    window.setCanHide(false);
    window.orderFrontRegardless();
    // It has one only now that it's on screen; below 1 it still has none.
    u64::try_from(window.windowNumber()).ok().filter(|n| *n > 0)
}

/// Spread `window` over all of its display, menu bar included. GPUI gives every window a
/// title bar, if an unseen one, so macOS rounds its corners and keeps it below the menu
/// bar: the still would stand lower than the screen it's of. Answers with the change
/// itself, for when GPUI isn't in the middle of something: AppKit tells it at once.
pub(crate) fn cover(window: &Window) -> Option<super::ports::Spread> {
    let window = appkit_window(window)?;
    Some(Box::new(move || {
        let Some(screen) = window.screen() else {
            return;
        };
        // A new style forgets who has the keyboard.
        let keyboard = window.firstResponder();
        window.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
        window.setFrame_display(screen.frame(), true);
        window.makeFirstResponder(keyboard.as_deref());
    }))
}

pub(crate) fn appkit_window(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = match HasWindowHandle::window_handle(window) {
        Ok(handle) => handle,
        Err(e) => {
            log::warn!("a floating window can't be set up: {e}");
            return None;
        }
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI's handle holds its window's live view, borrowed for this call, on the
    // main thread, where GPUI runs all window code.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
}
