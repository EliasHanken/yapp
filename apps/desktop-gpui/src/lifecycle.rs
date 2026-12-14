//! The window's life. On macOS an app keeps running without windows, so closing YAPP's
//! window hides the app instead of destroying the window: the connection, unread state
//! and notifications carry on, and clicking the Dock icon brings the window back as it
//! was. Elsewhere there's no Dock to come back from, so closing the window quits.

use gpui::{App, Window};

/// Set up what closing `window`, the app's only window, does on this platform.
pub fn manage(window: &Window, cx: &mut App) {
    if cfg!(target_os = "macos") {
        hide_on_close(window, cx, |cx| cx.hide());
    } else {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    }
}

/// Closing `window` hides the app (by `hide`) and keeps the window.
pub(crate) fn hide_on_close(window: &Window, cx: &App, hide: impl Fn(&mut App) + 'static) {
    window.on_window_should_close(cx, move |_, cx| {
        hide(cx);
        false
    });
}

/// The Dock icon was clicked with no window showing (say, all minimized): show them.
/// Registered with the application at start.
pub fn bring_back(cx: &mut App) {
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
    cx.activate(true);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    #[gpui::test]
    fn closing_the_window_hides_the_app_and_keeps_the_window(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let hidden = Rc::new(Cell::new(false));
        let flag = hidden.clone();
        cx.update(|window, cx| hide_on_close(window, cx, move |_| flag.set(true)));

        assert!(!cx.simulate_close(), "the window stays");
        assert!(hidden.get(), "the app is hidden");
    }
}
