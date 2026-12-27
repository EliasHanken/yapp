//! Which Windows this is, by its build number.
#![allow(unsafe_code)] // Win32; the block says why it is sound.

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

/// The build number, such as 26100 for Windows 11 24H2; `None` if Windows doesn't say.
pub(super) fn number() -> Option<u32> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: a structure of ours that says its own size, only written during the call.
    let answer = unsafe { RtlGetVersion(&mut version) };
    answer.is_ok().then_some(version.dwBuildNumber)
}
