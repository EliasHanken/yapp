//! What `yapp-term` needs of macOS and Linux.

mod guard;
mod inside;
mod io;
mod shell;

use std::path::PathBuf;

pub use guard::{Before, Signals};
pub use inside::{Waker, pass_through};

/// How to start `yapp-term` where [`crate::shell::MARK`] is left over.
pub const WITHOUT_MARK: &str = "env -u YAPP_TERM yapp-term";

/// Writes to the person's terminal, as it is.
pub fn print(bytes: &[u8]) -> std::io::Result<()> {
    io::write(rustix::stdio::stdout(), bytes)
}

/// The same, for what comes in pieces.
#[derive(Default)]
pub struct Output {}

impl Output {
    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        print(bytes)
    }
}

/// The data folder of the app that opened this, else found the way the app finds it.
pub fn data_dir() -> Option<PathBuf> {
    let opened_by = std::env::current_exe().ok();
    if let Some(dir) = opened_by.and_then(|me| yapp_terminal::opened::take_word(&me)) {
        return Some(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())?;
    let shared = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"))
    };
    Some(shared.join("yapp"))
}
