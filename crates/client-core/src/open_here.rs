//! A client that's open on a server holds a lock in that server's folder, together with
//! the others there: another copy of the app, the command line. So nothing deletes what
//! one of them is using ([`crate::ClientHandle::delete_kept`]). The system lets go of it
//! when its program ends, however that ends.

use std::fs::{File, TryLockError};
use std::path::Path;

use crate::error::{ClientError, Result};
use crate::session::private_dir;

const FILE: &str = "client.lock";

/// Held while a client is open, or while what it would use is deleted.
#[derive(Debug)]
pub(crate) struct OpenHere(#[allow(dead_code, reason = "held, not read")] File);

/// For a client on the server that `folder` belongs to. Waits for a delete to end. Where
/// there can be no lock the client opens without: only deleting needs one.
pub(crate) fn beside_others(folder: &Path) -> Option<OpenHere> {
    let locked = file(folder).and_then(|file| {
        file.lock_shared()?;
        Ok(OpenHere(file))
    });
    locked
        .inspect_err(|e| tracing::warn!(error = %e, "opening without the client lock"))
        .ok()
}

/// For deleting what's in `folder`: refused while a client is open there, or if that can't
/// be told.
pub(crate) fn alone(folder: &Path) -> Result<OpenHere> {
    let file = file(folder)?;
    match file.try_lock() {
        Ok(()) => Ok(OpenHere(file)),
        Err(TryLockError::WouldBlock) => Err(ClientError::OpenThere),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn file(folder: &Path) -> Result<File> {
    private_dir(folder)?;
    let mut how = File::options();
    how.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        how.mode(0o600);
    }
    Ok(how.open(folder.join(FILE))?)
}
