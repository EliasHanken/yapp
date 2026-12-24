//! What `yapp-term` needs of Windows: the person's console, and one of our own for their
//! shell (ConPTY).
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

mod command;
mod console;
mod inside;
mod parents;
mod shell;

use std::io;
use std::os::windows::io::{FromRawHandle as _, OwnedHandle};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::core::BOOL;

pub use console::{Before, Output, Signals, print};
pub use inside::{Waker, pass_through};

/// How to start `yapp-term` where [`crate::shell::MARK`] is left over.
pub const WITHOUT_MARK: &str = "$env:YAPP_TERM = $null in PowerShell, then the same again";

/// The data folder of the app, found the way the app finds it.
pub fn data_dir() -> Option<PathBuf> {
    let shared = std::env::var_os("APPDATA").map(PathBuf::from);
    Some(shared.filter(|dir| dir.is_absolute())?.join("yapp"))
}

/// A number returned that isn't zero, or the error.
fn worked(returned: BOOL) -> io::Result<()> {
    match returned {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// A handle just made, unless making it failed.
///
/// # Safety
///
/// It is null or -1, or an open handle that nobody else closes.
unsafe fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle as isize == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller's word.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
