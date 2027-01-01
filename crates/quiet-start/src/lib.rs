//! How YAPP starts another program. On Windows a program for the console opens one of its own
//! when whoever starts it has none, as the app people get: a black window, on the screen for a
//! moment. Started with this, it has a console that nobody sees.
//!
//! `tests/all_of_them.rs` finds a program that YAPP starts without it.

use std::ffi::OsStr;
use std::process::Command;

/// What starts `program`. For tokio: `tokio::process::Command::from(command(…))`.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// Windows' own name for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
