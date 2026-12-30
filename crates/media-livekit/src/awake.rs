//! Keeping the screen on while your camera is on in a call, or you share a screen in it. You
//! may only be talking, or watching a film together, with no hand on the keyboard: the
//! screen would go off, the system lock, and that ends both (as it should when you walk away
//! and lock it yourself).
//!
//! Only for what others see: a preview you forgot may still end with the screen. Not on
//! Linux yet.

/// The screen stays on while this lives.
pub(crate) struct DisplayAwake {
    #[cfg(target_os = "macos")]
    _activity: crate::capture::mac::KeepAwake,
    #[cfg(target_os = "windows")]
    _request: Option<windows_power::Request>,
}

impl DisplayAwake {
    /// `reason` is shown where the system lists what keeps it awake.
    pub(crate) fn new(reason: &str) -> Self {
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = reason;
        DisplayAwake {
            #[cfg(target_os = "macos")]
            _activity: crate::capture::mac::KeepAwake::screen(reason),
            #[cfg(target_os = "windows")]
            _request: windows_power::Request::new(reason)
                .inspect_err(|e| tracing::warn!(error = %e, "can't keep the screen on"))
                .ok(),
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)] // Windows' power requests; each block says why it is sound.
mod windows_power {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::{
        PowerCreateRequest, PowerRequestDisplayRequired, PowerSetRequest,
    };
    use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
    use windows::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };
    use windows::core::{Owned, PWSTR};

    /// A request that the display stay on, which ends when its handle is closed.
    pub(super) struct Request {
        _handle: Owned<HANDLE>,
    }

    // SAFETY: a handle to a kernel object, only closed here, from any thread.
    unsafe impl Send for Request {}

    impl Request {
        pub(super) fn new(reason: &str) -> windows::core::Result<Self> {
            let mut reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
            let context = REASON_CONTEXT {
                Version: POWER_REQUEST_CONTEXT_VERSION,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 {
                    SimpleReasonString: PWSTR(reason.as_mut_ptr()),
                },
            };
            // SAFETY: a filled-in context whose string ends in a zero and outlives the
            // call, which copies it; the handle returned is ours to close.
            let handle = unsafe { Owned::new(PowerCreateRequest(&context)?) };
            // SAFETY: a request made above.
            unsafe { PowerSetRequest(*handle, PowerRequestDisplayRequired)? };
            Ok(Request { _handle: handle })
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod tests {
    use std::process::Command;

    use super::*;

    /// Whether macOS lists this process as keeping the screen on for `reason`.
    pub(crate) fn kept_on(reason: &str) -> bool {
        let listed = Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .expect("pmset runs");
        let mine = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&listed.stdout).lines().any(|line| {
            line.contains(&mine)
                && line.contains("PreventUserIdleDisplaySleep")
                && line.contains(reason)
        })
    }

    #[test]
    fn the_screen_stays_on_until_its_let_go_of() {
        let reason = "YAPP's test of keeping the screen on";
        assert!(!kept_on(reason));
        let awake = DisplayAwake::new(reason);
        assert!(kept_on(reason));
        drop(awake);
        assert!(!kept_on(reason));
    }
}
