//! The thread that broke, asked from inside the panic hook, where a second panic ends the app
//! at once and nobody hears of the first.

/// Goes with what the thread keeps for itself.
struct Kept;

impl Drop for Kept {
    fn drop(&mut self) {}
}

thread_local! {
    static KEPT: Kept = const { Kept };
}

/// This thread, or none once what it kept is gone: `std::thread::current()` panics there. The
/// thread that ends the app gets there while it does, and Windows may still call it then. A
/// thread has to have asked before to be known to be gone.
pub(crate) fn current() -> Option<std::thread::Thread> {
    KEPT.try_with(|_| ()).ok()?;
    Some(std::thread::current())
}
