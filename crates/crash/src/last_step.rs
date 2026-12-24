//! What the app must still do as it crashes, once the crash was written down.

use std::sync::OnceLock;

static LAST_STEP: OnceLock<fn()> = OnceLock::new();

/// Do `step` last in a crash that ends the app: a native one, or a panic on the main thread.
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
    if std::thread::current().name() == Some("main") {
        take();
    }
}
