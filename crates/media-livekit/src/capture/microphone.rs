//! Whether this app may use the microphone, and asking for it. The microphone itself is
//! opened elsewhere (a call's by LiveKit, a voice message's by the app).
//!
//! Only macOS has a question to ask. Elsewhere the microphone is opened, and fails if the
//! system says no.
//!
//! No test looks or asks: in this crate's test builds, and in those of an app that takes
//! its `testing` feature, there's no code here that could.

use super::Permission;

/// Whether the app may use the microphone, without asking.
pub fn permission() -> Permission {
    system::permission()
}

/// Bring up the system's question, if it hasn't been answered. Only from the person's own
/// press of something that records. Comes back at once: [`permission`] has the answer,
/// once there is one.
pub fn ask() {
    system::ask();
}

#[cfg(all(target_os = "macos", not(any(test, feature = "testing"))))]
use super::mac_microphone as system;

#[cfg(all(not(target_os = "macos"), not(any(test, feature = "testing"))))]
mod system {
    use super::Permission;

    pub(super) fn permission() -> Permission {
        Permission::Granted
    }

    pub(super) fn ask() {}
}

#[cfg(any(test, feature = "testing"))]
mod system {
    use super::Permission;

    pub(super) fn permission() -> Permission {
        Permission::Denied
    }

    pub(super) fn ask() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_never_has_the_microphone() {
        ask();
        assert_eq!(permission(), Permission::Denied);
    }
}
