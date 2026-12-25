//! A client that's open on a server holds two locks in that server's folder, together with
//! the others there (another copy of the app, the command line): the server's, and its
//! account's. So nothing deletes what one of them is using ([`crate::kept_here`]). The
//! system lets go of them when its program ends, however that ends.
//!
//! The server's is always taken first. Whoever has that one alone has the accounts' too.

use std::fs::{File, TryLockError};
use std::path::Path;

use yapp_domain::UserId;

use crate::error::{ClientError, Result};
use crate::session::private_dir;

const SERVER: &str = "client.lock";
const SESSION: &str = "session.lock";
/// How the name of an account's lock ends, after its id.
pub(crate) const ACCOUNT: &str = ".lock";

/// Held while a client is open, or while what it would use is deleted.
#[derive(Debug)]
pub(crate) struct OpenHere(Vec<File>);

impl Drop for OpenHere {
    /// Closing the files isn't enough: a program this one is just starting has a copy of them
    /// until it runs, and would hold the locks that long.
    fn drop(&mut self) {
        for file in &self.0 {
            if let Err(e) = file.unlock() {
                tracing::warn!(error = %e, "a client lock goes only as its file closes");
            }
        }
    }
}

/// For a client of `user`'s on the server that `folder` belongs to. Waits for a delete to
/// end. Where there can be no lock the client opens without: only deleting needs one.
pub(crate) fn beside_others(folder: &Path, user: UserId) -> Option<OpenHere> {
    let locked = [SERVER.to_owned(), format!("{user}{ACCOUNT}")].map(|name| {
        let file = file(folder, &name)?;
        file.lock_shared()?;
        Ok(file)
    });
    (locked.into_iter().collect::<Result<_>>())
        .inspect_err(|e| tracing::warn!(error = %e, "opening without the client locks"))
        .ok()
        .map(OpenHere)
}

/// For deleting what's in `folder`: refused while a client is open there, or if that can't
/// be told.
pub(crate) fn alone(folder: &Path) -> Result<OpenHere> {
    Ok(OpenHere(vec![unless_held(file(folder, SERVER)?)?]))
}

/// For deleting what `user` has in `folder`, beside other accounts' clients: refused while
/// one of `user`'s is open. Waits for another delete to end.
pub(crate) fn alone_as(folder: &Path, user: UserId) -> Result<OpenHere> {
    let server = file(folder, SERVER)?;
    server.lock_shared()?;
    let mut held = OpenHere(vec![server]);
    let account = unless_held(file(folder, &format!("{user}{ACCOUNT}"))?)?;
    held.0.insert(0, account);
    Ok(held)
}

/// Whether a client of `user`'s is open in `folder`. Not if that can't be told.
pub(crate) fn is_open(folder: &Path, user: UserId) -> bool {
    matches!(alone_as(folder, user), Err(ClientError::OpenThere))
}

/// Held for a moment, to read or change which session is saved in `folder`: nobody else
/// does meanwhile. None where there can be no lock.
pub(crate) fn at_the_session(folder: &Path) -> Option<File> {
    let locked = file(folder, SESSION).and_then(|file| {
        file.lock()?;
        Ok(file)
    });
    locked
        .inspect_err(|e| tracing::warn!(error = %e, "at the saved session without its lock"))
        .ok()
}

fn unless_held(file: File) -> Result<File> {
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(ClientError::OpenThere),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// `folder`'s file `name`, made if it isn't there, for this user only.
fn file(folder: &Path, name: &str) -> Result<File> {
    private_dir(folder)?;
    let mut how = File::options();
    how.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        how.mode(0o600);
    }
    Ok(how.open(folder.join(name))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that's being started has a copy of every open file until it runs.
    #[test]
    fn a_closed_client_holds_nothing_even_while_a_program_is_being_started() {
        let dir = tempfile::tempdir().unwrap();
        let user = UserId::new();
        let client = beside_others(dir.path(), user).unwrap();
        let copies = client.0.iter().map(|file| file.try_clone().unwrap());
        let copies: Vec<_> = copies.collect();
        assert!(is_open(dir.path(), user));
        drop(client);
        assert!(!is_open(dir.path(), user));
        alone(dir.path()).unwrap();
        drop(copies);
    }
}
