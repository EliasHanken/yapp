//! The person's shell, in a terminal of its own that this program holds the other end of.

use std::ffi::{CString, OsStr, OsString};
use std::fs::OpenOptions;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};

use rustix::pty::OpenptFlags;
use rustix::termios::{Termios, Winsize};

use crate::grid::Size;

/// Set in the shell, so that a terminal isn't shared inside a shared one.
pub const MARK: &str = "YAPP_TERM";

/// Bytes read from the person's own keyboard. Nothing else may be typed into their shell,
/// so nothing else can be made into this: only [`crate::inside`]'s keyboard thread does.
pub struct LocalKeys<'a>(pub &'a [u8]);

/// Types into the shell.
pub struct Input(OwnedFd);

impl Input {
    /// Passes keys on, waiting while the program doesn't read.
    pub fn type_in(&self, keys: LocalKeys<'_>) -> io::Result<()> {
        crate::io::write(&self.0, keys.0)
    }
}

/// The running shell. Its terminal closes with this program, by whatever cause, and the
/// shell then hears that its window is gone, as when a window is closed.
pub struct Shell {
    /// This program's end of the terminal.
    pub end: OwnedFd,
    child: Child,
}

impl Shell {
    /// Starts `command`, or the person's shell. It gets the environment and the folder
    /// this program has, and a terminal set up as `like`, theirs, is.
    pub fn start(command: &[OsString], like: &Termios, size: Size) -> io::Result<Shell> {
        let end = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        // Not for the shell: with this end it could read what the person types.
        rustix::io::fcntl_setfd(&end, rustix::io::FdFlags::CLOEXEC)?;
        rustix::pty::grantpt(&end)?;
        rustix::pty::unlockpt(&end)?;
        let name: CString = rustix::pty::ptsname(&end, Vec::new())?;
        let theirs: OwnedFd = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NOCTTY.bits() as i32)
            .open(OsStr::from_bytes(name.as_bytes()))?
            .into();
        rustix::termios::tcsetattr(&theirs, rustix::termios::OptionalActions::Now, like)?;
        set_size(&end, size)?;

        let mut command = match command {
            [program, args @ ..] => {
                let mut c = Command::new(program);
                c.args(args);
                c
            }
            [] => Command::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into())),
        };
        command
            .env(MARK, "1")
            .stdin(theirs.try_clone()?)
            .stdout(theirs.try_clone()?)
            .stderr(theirs);
        #[allow(unsafe_code)] // The only way to give a new process its own terminal.
        // SAFETY: runs in the child between fork and exec, where only async-signal-safe
        // calls are allowed. Both are plain system calls and allocate nothing.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        Ok(Shell { end, child })
    }

    /// The writing half, for the keyboard.
    pub fn input(&self) -> io::Result<Input> {
        Ok(Input(self.end.try_clone()?))
    }

    /// The shell's terminal has another size now.
    pub fn resize(&self, size: Size) {
        // Fails only when the shell is gone, which shows elsewhere.
        let _ = set_size(&self.end, size);
    }

    /// The code to leave with, once the shell has ended.
    pub fn ended(&mut self) -> Option<u8> {
        use std::os::unix::process::ExitStatusExt as _;
        let status = self.child.try_wait().ok()??;
        // As shells say it: 128 and the signal's number.
        let code = status.code().or(status.signal().map(|s| 128 + s));
        Some(code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
    }
}

fn set_size(end: &OwnedFd, size: Size) -> io::Result<()> {
    rustix::termios::tcsetwinsize(
        end,
        Winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )?;
    Ok(())
}
