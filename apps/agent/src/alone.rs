//! Starting a program away from its person's terminal.
//!
//! Whatever runs in the terminal's session can open it as `/dev/tty` and type there, also a "yes" to
//! its own question. So an AI tool gets a session of its own, which has no terminal. Only a new
//! program can begin one, before it becomes the other: that's `yapp-agent alone`.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use anyhow::Result;
use tokio::process::Command;

/// The part of us that does it.
pub const ALONE: &str = "alone";

/// A program that will start in a session of its own.
#[derive(Debug)]
pub struct Alone(Command);

impl Alone {
    /// `ours` is this `yapp-agent`.
    pub fn new(ours: &Path, program: impl AsRef<OsStr>) -> Alone {
        let mut command = Command::new(ours);
        command.arg(ALONE).arg("--").arg(program);
        Alone(command)
    }

    /// For its arguments and its environment, which are the program's.
    pub fn command(&mut self) -> &mut Command {
        &mut self.0
    }
}

/// Leave the terminal, and become `program`. It comes back only if that failed.
#[cfg(unix)]
pub fn becomes(program: &OsStr, args: &[OsString]) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    nix::unistd::setsid()?;
    Err(std::process::Command::new(program).args(args).exec().into())
}
