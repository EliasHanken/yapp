//! The channel on Windows: a named pipe with a random name, written to a file in the
//! folder. Its default access lets only the user who made it (besides LocalSystem and
//! administrators) write to it; remote clients are refused.

use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

use crate::pipe_name;

const PIPE_FILE: &str = "instance.pipe";

#[derive(Debug)]
pub(crate) struct Listener {
    name: String,
    /// The pipe instance the next start connects to.
    server: NamedPipeServer,
}

impl Listener {
    /// Makes a pipe under a new name, then writes the name to `dir`. A name someone
    /// already has is not shared (`first_pipe_instance`): another is tried.
    pub(crate) fn bind(dir: &Path) -> io::Result<Listener> {
        for _ in 0..3 {
            let name = pipe_name::new();
            match ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&name)
            {
                Ok(server) => {
                    write_name(dir, &name)?;
                    return Ok(Listener { name, server });
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free name for the hand-over pipe",
        ))
    }

    /// The next connection. A new instance of the pipe is made before it's returned, so
    /// a start that is slow to talk doesn't keep the next from connecting.
    pub(crate) async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        let connected = self.server.connect().await;
        let next = ServerOptions::new()
            .reject_remote_clients(true)
            .create(&self.name)?;
        let current = std::mem::replace(&mut self.server, next);
        connected.map(|()| current)
    }
}

/// The running start's pipe, by the name in `dir`, if that name is one this crate makes.
pub(crate) async fn connect(dir: &Path) -> io::Result<NamedPipeClient> {
    let name = std::fs::read_to_string(dir.join(PIPE_FILE))?;
    if !pipe_name::is_ours(&name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the data folder names a pipe this app didn't make",
        ));
    }
    // Each instance takes one client; the running start makes the next only after it
    // has taken one. Starts at once can find every instance busy (ERROR_PIPE_BUSY), so
    // try again briefly, as the pipe's own documentation says to.
    let mut tries = 0;
    loop {
        match ClientOptions::new().open(&name) {
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) && tries < BUSY_TRIES => {
                tries += 1;
                tokio::time::sleep(BUSY_WAIT).await;
            }
            other => return other,
        }
    }
}

/// `ERROR_PIPE_BUSY`: every instance of the pipe has a client.
const PIPE_BUSY: i32 = 231;
/// How often, and how long between, a start retries a busy pipe: two seconds at most.
const BUSY_TRIES: u32 = 100;
const BUSY_WAIT: Duration = Duration::from_millis(20);

/// Writes the name whole or not at all: a start reading it never sees half.
fn write_name(dir: &Path, name: &str) -> io::Result<()> {
    let part = dir.join(format!("{PIPE_FILE}.part"));
    std::fs::write(&part, name)?;
    std::fs::rename(&part, dir.join(PIPE_FILE))
}
