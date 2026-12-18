//! The channel on Unix: a socket in the folder, 0600, and a same-user check at both ends.

use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use tokio::net::{UnixListener, UnixStream};

const SOCKET: &str = "instance.sock";

#[derive(Debug)]
pub(crate) struct Listener {
    listener: UnixListener,
    /// This process's user: the only one whose connections are read.
    uid: u32,
}

impl Listener {
    /// Listens in `dir`. The caller holds the folder's lock, so a socket already there
    /// is a start's that has ended.
    pub(crate) fn bind(dir: &Path) -> io::Result<Listener> {
        let path = dir.join(SOCKET);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(&path)?;
        // Before anything is read; a connection made sooner still meets the user check.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener {
            listener,
            uid: own_uid()?,
        })
    }

    /// The next connection from this user; anyone else's is closed unread.
    pub(crate) async fn accept(&mut self) -> io::Result<UnixStream> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            match stream.peer_cred() {
                Ok(peer) if peer.uid() == self.uid => return Ok(stream),
                Ok(peer) => tracing::warn!("refused a hand-over from user {}", peer.uid()),
                Err(e) => tracing::warn!("refused a hand-over from an unknown user: {e}"),
            }
        }
    }
}

/// The running start's socket in `dir`, if this user's.
pub(crate) async fn connect(dir: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(dir.join(SOCKET)).await?;
    if stream.peer_cred()?.uid() != own_uid()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the socket in the data folder is another user's",
        ));
    }
    Ok(stream)
}

/// This process's user, as a socket reports it to its other end.
fn own_uid() -> io::Result<u32> {
    let (one, _other) = UnixStream::pair()?;
    Ok(one.peer_cred()?.uid())
}
