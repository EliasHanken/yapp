//! What the app must still do as it crashes, once the crash was written down.

use std::sync::OnceLock;

static LAST_STEP: OnceLock<fn()> = OnceLock::new();

/// The threads whose panic ends the app: the main one, and the one of Windows' icon by the
/// clock, which panics inside a call from Windows.
const END_THE_APP: [&str; 2] = ["main", ICON_THREAD];
pub const ICON_THREAD: &str = "yapp-clock-icon";

/// Do `step` last in a crash that ends the app: a native one, or a panic that does.
/// It runs in a crashed process, so it may only do what can't wait for a lock or need
/// anything of the app's. Only the first one given counts.
pub fn set(step: fn()) {
    let _ = LAST_STEP.set(step);
}

pub(crate) fn take() {
    if let Some(step) = LAST_STEP.get() {
        step();
    }
}

/// A panic on this thread: the last step, if it ends the app.
pub(crate) fn after_panic() {
    if (std::thread::current().name()).is_some_and(|name| END_THE_APP.contains(&name)) {
        take();
    }
}
