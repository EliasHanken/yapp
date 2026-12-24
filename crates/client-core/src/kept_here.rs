//! What accounts left on this computer, and deleting it: a whole server's that's forgotten,
//! or one account's that signed out here or gave way to another.
//!
//! An account's goes by way of a mark beside it, "to be deleted", so that a delete that
//! was cut off, that failed, or that had to leave it to a client that's still open is done
//! later: when a client closes, and at the next start ([`delete_marked`]). Signing in to
//! the account again takes the mark away.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::ErrorKind::NotFound;
use std::path::{Path, PathBuf};

use yapp_domain::UserId;

use crate::cache::Cache;
use crate::client::{ClientConfig, ClientHandle, session_storage};
use crate::error::{ClientError, Result};
use crate::open_here;
use crate::paths::{cache_path_in, instance_dir, instances_dir};

impl ClientHandle {
    /// Delete the saved session for `config`'s server, and every account's cache and files
    /// there: messages, drafts, and what wasn't sent yet. [`ClientError::OpenThere`] while
    /// a client is open on it, here or in another program. Where that can't be told,
    /// because there can be no lock, only a server that keeps no messages here goes.
    ///
    /// The server isn't told, for now: a session that still works ends there when it runs
    /// out, or from another device. Its folder stays, with whatever else is in it: a
    /// running app may hold it.
    ///
    /// [`ClientError::OpenThere`]: crate::ClientError::OpenThere
    pub fn delete_kept(config: &ClientConfig) -> Result<()> {
        let folder = folder(config);
        let lock = (folder.try_exists()?).then(|| open_here::alone(&folder));
        let _alone = match lock {
            Some(Err(ClientError::OpenThere)) => return Err(ClientError::OpenThere),
            // An open client has a cache here, so where none is, none is open.
            Some(Err(_)) if !Self::keeps_messages(config)? => None,
            lock => lock.transpose()?,
        };
        session_storage(config).delete()?;
        kept(&folder)?.iter().try_for_each(|path| remove(path))
    }

    /// Whether `config`'s server left messages or files here, for asking before they go.
    pub fn keeps_messages(config: &ClientConfig) -> Result<bool> {
        Ok(kept(&folder(config))?.iter().any(|path| is_content(path)))
    }
}

/// The saved session's file, as `client.rs` names it.
const SESSION: &str = "session.token";
/// How the name of an account's mark ends, after its id.
const MARK: &str = ".delete";

fn folder(config: &ClientConfig) -> PathBuf {
    instance_dir(&config.data_dir, &config.server_origin)
}

fn name(path: &Path) -> Cow<'_, str> {
    path.file_name().unwrap_or_default().to_string_lossy()
}

/// Whose `path` is: all of an account's in a server's folder has a name that starts with
/// its id (`paths.rs`).
fn whose(path: &Path) -> Option<UserId> {
    let id = 36; // a UUID, with its hyphens
    name(path).get(..id)?.parse().ok()
}

/// Something of an account's own, not a lock, a mark or the session.
fn is_content(path: &Path) -> bool {
    let name = name(path);
    whose(path).is_some() && !name.ends_with(open_here::ACCOUNT) && !name.ends_with(MARK)
}

/// What accounts left in the server's `folder`, and the session.
fn kept(folder: &Path) -> Result<Vec<PathBuf>> {
    let found = match std::fs::read_dir(folder) {
        Ok(found) => found,
        Err(e) if e.kind() == NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut kept = Vec::new();
    for file in found {
        let path = file?.path();
        if whose(&path).is_some() || name(&path).starts_with(SESSION) {
            kept.push(path);
        }
    }
    Ok(kept)
}

fn remove(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(std::fs::remove_dir_all(path)?);
    }
    remove_if_exists(path)
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn mark_of(folder: &Path, user: UserId) -> PathBuf {
    folder.join(format!("{user}{MARK}"))
}

/// Mark what `user` has in `folder` as to be deleted.
pub(crate) fn mark(folder: &Path, user: UserId) -> Result<()> {
    open_here::file(folder, &name(&mark_of(folder, user))).map(drop)
}

/// It's in use again.
pub(crate) fn unmark(folder: &Path, user: UserId) -> Result<()> {
    remove_if_exists(&mark_of(folder, user))
}

pub(crate) fn is_marked(folder: &Path, user: UserId) -> bool {
    mark_of(folder, user).exists()
}

/// Delete all that's marked in `folder`, but for accounts with a client open. What fails
/// stays marked.
pub(crate) fn delete_marked(folder: &Path) {
    let marked = kept(folder).unwrap_or_default();
    let marked = marked.iter().filter(|path| name(path).ends_with(MARK));
    (marked.filter_map(|path| whose(path))).for_each(|user| delete_if_marked(folder, user));
}

fn delete_if_marked(folder: &Path, user: UserId) {
    if let Err(e) = delete(folder, user, || is_marked(folder, user)) {
        tracing::warn!(error = %e, "couldn't delete what an account left here");
    }
}

/// [`delete_marked`] for every server in `data_dir`.
pub(crate) fn delete_marked_everywhere(data_dir: &Path) {
    let folders = std::fs::read_dir(instances_dir(data_dir))
        .into_iter()
        .flatten();
    for folder in folders.flatten() {
        delete_marked(&folder.path());
    }
}

/// `user` signs in: all that others left in `folder` goes (threat model T9). Fails only if
/// it can't even be marked.
pub(crate) fn delete_others(folder: &Path, user: UserId) -> Result<()> {
    let others: BTreeSet<_> = kept(folder)?
        .iter()
        .filter_map(|path| whose(path))
        .collect();
    for other in others.into_iter().filter(|other| *other != user) {
        mark(folder, other)?;
        delete_if_marked(folder, other);
    }
    Ok(())
}

/// Delete all that `user` has in `folder`, its mark last, if it's `still` to go once
/// nobody can open it. Answers whether it's gone: not while a client of theirs is open.
/// Where there can be no lock that can't be told, and it goes.
pub(crate) fn delete(folder: &Path, user: UserId, still: impl FnOnce() -> bool) -> Result<bool> {
    let (lock, all_alone) = match open_here::alone(folder) {
        Err(ClientError::OpenThere) => (open_here::alone_as(folder, user), false),
        lock => (lock, true),
    };
    let its = kept(folder)?
        .into_iter()
        .filter(|path| whose(path) == Some(user));
    let (content, others): (Vec<_>, Vec<_>) = its.partition(|path| is_content(path));
    if matches!(lock, Err(ClientError::OpenThere)) || !still() {
        return Ok(content.is_empty());
    }
    // As much as can be, then the first that couldn't.
    let removed: Vec<_> = content.iter().map(|path| remove(path)).collect();
    let cache = cache_path_in(folder, user);
    if cache.exists()
        && let Err(e) = Cache::empty(&cache)
    {
        tracing::warn!(error = %e, "couldn't empty a cache that couldn't be deleted");
    }
    removed.into_iter().collect::<Result<()>>()?;
    for path in others {
        // Its lock only if nobody can be waiting for it.
        if all_alone || name(&path).ends_with(MARK) {
            remove(&path)?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

    use super::*;
    use crate::paths::{attachments_dir, cache_path};

    #[test]
    fn only_that_servers_things_go_and_its_folder_stays() {
        let dir = tempfile::tempdir().unwrap();
        let at = |server: &str| ClientConfig::new(server.parse().unwrap(), dir.path().into());
        let (a, b) = (at("https://a.example"), at("https://b.example"));
        ClientHandle::delete_kept(&a).expect("nothing kept is fine");
        for config in [&a, &b] {
            let folder = instance_dir(dir.path(), &config.server_origin);
            // A client that has saved nothing yet counts too.
            let client = open_here::beside_others(&folder, UserId::new()).unwrap();
            let refused = ClientHandle::delete_kept(config);
            assert!(matches!(refused, Err(crate::ClientError::OpenThere)));
            drop(client);
            let cache = cache_path(dir.path(), &config.server_origin, UserId::new());
            assert!(!ClientHandle::keeps_messages(config).unwrap());
            std::fs::create_dir_all(attachments_dir(&cache)).unwrap();
            std::fs::write(attachments_dir(&cache).join("photo.png"), "p").unwrap();
            std::fs::write(&cache, "c").unwrap();
            for name in ["session.token", "instance.lock"] {
                std::fs::write(folder.join(name), "x").unwrap();
            }
            let wal = cache.with_extension("sqlite3-wal");
            std::fs::write(wal, "w").unwrap();
            let stem = cache.file_stem().unwrap().to_str().unwrap();
            let background = folder.join(format!("{stem}-camera-background.png"));
            std::fs::write(background, "b").unwrap();
        }
        let left = |config: &ClientConfig| {
            let folder = instance_dir(dir.path(), &config.server_origin);
            let names = std::fs::read_dir(folder).unwrap();
            let mut names: Vec<_> =
                (names.map(|f| f.unwrap().file_name().into_string().unwrap())).collect();
            names.sort();
            names
        };
        assert!(ClientHandle::keeps_messages(&a).unwrap());

        // Two clients there: both have to be closed first.
        let clients =
            [(); 2].map(|()| open_here::beside_others(&folder(&a), UserId::new()).unwrap());
        for client in clients {
            let refused = ClientHandle::delete_kept(&a);
            assert!(matches!(refused, Err(crate::ClientError::OpenThere)));
            assert_eq!(left(&a).len(), 10, "all of it, and the clients' locks");
            drop(client);
        }
        ClientHandle::delete_kept(&a).unwrap();
        assert_eq!(left(&a), ["client.lock", "instance.lock"]);
        assert_eq!(left(&b).len(), 8, "another server's are its own");
        assert!(!ClientHandle::keeps_messages(&a).unwrap());
    }

    #[test]
    fn where_there_can_be_no_lock_only_a_server_with_nothing_kept_goes() {
        let dir = tempfile::tempdir().unwrap();
        let config = ClientConfig::new("https://a.example".parse().unwrap(), dir.path().into());
        let folder = folder(&config);
        // Something else has the lock's name.
        std::fs::create_dir_all(folder.join("client.lock")).unwrap();
        let session = folder.join("session.token");
        std::fs::write(&session, "ended").unwrap();
        ClientHandle::delete_kept(&config).expect("no messages are kept");
        assert!(!session.exists());

        let cache = cache_path(dir.path(), &config.server_origin, UserId::new());
        std::fs::write(&cache, "c").unwrap();
        ClientHandle::delete_kept(&config).unwrap_err();
        assert!(cache.exists());
    }
}
