//! What accounts left on this computer, and deleting it: a whole server's that's forgotten,
//! or one account's that signed out here or gave way to another.
//!
//! An account's goes by way of a mark beside it, which says which session signed out. So a
//! sign-out that was cut off, that failed, or that had to leave things to a client that's
//! still open is finished later: when that one closes, and at the next start ([`settle`]).
//! The mark says nothing about a later session of the account: that takes it away.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::ErrorKind::NotFound;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;
use yapp_domain::UserId;

use crate::cache::Cache;
use crate::client::{ClientConfig, ClientHandle, LeftHere, session_storage};
use crate::error::{ClientError, Result};
use crate::known_servers::KnownServers;
use crate::open_here;
use crate::paths::{cache_path_in, instance_dir};
use crate::session::{SavedSession, SessionStorage, save_file};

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

/// The saved session's file, as `client.rs` names it, and what a save leaves beside it.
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

/// What a mark says of a session, never the token itself.
pub(crate) fn hash_of(token: &str) -> String {
    let hash = Sha256::digest(token);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Mark what `user` has in `folder` as to be deleted: the session with the hash
/// `signed_out` did.
pub(crate) fn mark(folder: &Path, user: UserId, signed_out: &str) -> Result<()> {
    save_file(&mark_of(folder, user), signed_out.as_bytes())
}

/// It's in use again, or gone.
pub(crate) fn unmark(folder: &Path, user: UserId) -> Result<()> {
    remove_if_exists(&mark_of(folder, user))
}

pub(crate) fn is_marked(folder: &Path, user: UserId) -> bool {
    mark_of(folder, user).exists()
}

/// [`settle`] every mark there is for the servers known here, and `config`'s.
pub(crate) fn settle_all(config: &ClientConfig) {
    let known = KnownServers::in_dir(&config.data_dir).list().into_iter();
    let servers = known.map(|server| server.address);
    let servers: BTreeSet<_> = servers.chain([config.server_origin.clone()]).collect();
    for server_origin in servers {
        let config = ClientConfig {
            server_origin,
            ..config.clone()
        };
        let (folder, storage) = (folder(&config), session_storage(&config));
        let kept = kept(&folder).unwrap_or_default().into_iter();
        let marks = kept.filter(|path| name(path).ends_with(MARK));
        for user in marks.filter_map(|path| whose(&path)) {
            if let Err(e) = settle(&folder, &storage, user) {
                tracing::warn!(error = %e, "couldn't finish an account's sign-out");
            }
        }
    }
}

/// `user`'s mark in `folder`, if there is one: taken away if another session of theirs is
/// still signed in here, else its sign-out is finished. An error leaves it.
pub(crate) fn settle(folder: &Path, storage: &SessionStorage, user: UserId) -> Result<()> {
    let signed_out = {
        let _alone = open_here::at_the_session(folder);
        let Ok(signed_out) = std::fs::read_to_string(mark_of(folder, user)) else {
            return Ok(());
        };
        if storage.load_unless_corrupt()?.is_some_and(|saved| {
            saved.user.id == user
                && saved.expires_at > OffsetDateTime::now_utc()
                && hash_of(&saved.token) != signed_out
        }) {
            return unmark(folder, user);
        }
        signed_out
    };
    finish(folder, storage, user, &signed_out, true).map(drop)
}

/// Finish signing `user` out: all they have in `folder` goes, then the saved session if
/// it's still the one with the hash `signed_out`, then the mark. If it wasn't `marked`
/// yet, it is once nobody has it open. Answers whether it's gone: not while a client of
/// theirs is open.
pub(crate) fn finish(
    folder: &Path,
    storage: &SessionStorage,
    user: UserId,
    signed_out: &str,
    marked: bool,
) -> Result<bool> {
    let gone = delete(folder, user, || {
        if !marked {
            if let Err(e) = mark(folder, user, signed_out) {
                tracing::warn!(error = %e, "deleting without a mark");
            }
            return true;
        }
        // Signing in again may have taken it away meanwhile.
        is_marked(folder, user)
    });
    let _alone = open_here::at_the_session(folder);
    delete_session(storage, signed_out)?;
    let gone = gone?;
    if gone {
        unmark(folder, user)?;
    }
    Ok(gone)
}

/// [`finish`], and what that left. `marked` is how marking went.
pub(crate) fn sign_out(
    folder: &Path,
    storage: &SessionStorage,
    user: UserId,
    signed_out: &str,
    marked: Result<()>,
) -> Result<LeftHere> {
    match finish(folder, storage, user, signed_out, marked.is_ok()) {
        Ok(true) => Ok(LeftHere::Nothing),
        Ok(false) => marked.map(|()| LeftHere::ForAnotherClient),
        // Only then does the next start know.
        Err(e) if is_marked(folder, user) => Err(ClientError::NotAllDeleted(e.to_string())),
        Err(e) => Err(e),
    }
}

/// Sign out the session in `storage` if it ran out. `None` if there's none that did.
pub(crate) fn sign_out_ended(folder: &Path, storage: &SessionStorage) -> Result<Option<LeftHere>> {
    if !folder.exists() {
        return Ok(None);
    }
    let (user, signed_out, marked) = {
        let _alone = open_here::at_the_session(folder);
        let ended = |saved: &SavedSession| saved.expires_at <= OffsetDateTime::now_utc();
        let Some(saved) = storage.load()?.filter(ended) else {
            return Ok(None);
        };
        let signed_out = hash_of(&saved.token);
        let marked = mark(folder, saved.user.id, &signed_out);
        (saved.user.id, signed_out, marked)
    };
    sign_out(folder, storage, user, &signed_out, marked).map(Some)
}

/// Delete the saved session if it's the one with the hash `signed_out`, or corrupt: that's
/// no use to anyone. For whoever is [`open_here::at_the_session`].
pub(crate) fn delete_session(storage: &SessionStorage, signed_out: &str) -> Result<()> {
    match storage.load() {
        Ok(Some(saved)) if hash_of(&saved.token) == signed_out => storage.delete(),
        Err(ClientError::Corrupt(_)) => storage.delete(),
        other => other.map(drop),
    }
}

/// An account that gave way to another's sign-in.
pub(crate) struct GaveWay {
    user: UserId,
    /// The hash of its session, or nothing if that can't be read any more.
    signed_out: String,
    marked: bool,
}

/// `user`'s new session is saved, in place of `last`: who gives way to it, for
/// [`make_room`]. That's `last`'s account, marked here where no other sign-in can come
/// between. If `last` can't be read, it's all others, unmarked: one that's open stays.
/// For whoever is [`open_here::at_the_session`].
pub(crate) fn takes_over(
    folder: &Path,
    user: UserId,
    last: &Result<Option<SavedSession>>,
) -> Vec<GaveWay> {
    if let Err(e) = unmark(folder, user) {
        tracing::warn!(error = %e, "an old mark stays until the next start");
    }
    let gave_way = |user, signed_out, marked| GaveWay {
        user,
        signed_out,
        marked,
    };
    match last {
        Ok(Some(last)) if last.user.id != user => {
            let signed_out = hash_of(&last.token);
            let marked = mark(folder, last.user.id, &signed_out);
            if let Err(e) = &marked {
                tracing::warn!(error = %e, "couldn't mark an account that gave way");
            }
            vec![gave_way(last.user.id, signed_out, marked.is_ok())]
        }
        Err(ClientError::Corrupt(_)) => {
            let kept = kept(folder).unwrap_or_default();
            let all: BTreeSet<_> = kept.iter().filter_map(|path| whose(path)).collect();
            let others = all.into_iter().filter(|other| *other != user);
            others.map(|o| gave_way(o, String::new(), false)).collect()
        }
        Err(e) => {
            tracing::warn!(error = %e, "can't tell who was signed in, so what they left stays");
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Delete what those who `gave_way` left in `folder` (threat model T9), but for what a
/// client has open.
pub(crate) fn make_room(folder: &Path, storage: &SessionStorage, gave_way: Vec<GaveWay>) {
    for other in gave_way {
        let done = finish(folder, storage, other.user, &other.signed_out, other.marked);
        if let Err(e) = done {
            tracing::warn!(error = %e, "couldn't delete what an account left here yet");
        }
    }
}

/// Delete all that `user` has in `folder`, but for the mark, if it's `still` to go once
/// nobody can open it. Answers whether it's gone: not while a client of theirs is open.
/// Where there can be no lock that can't be told, and it goes.
fn delete(folder: &Path, user: UserId, still: impl FnOnce() -> bool) -> Result<bool> {
    let alone = open_here::alone(folder);
    if !matches!(alone, Err(ClientError::OpenThere)) {
        let gone = delete_content(folder, user, still)?;
        remove_locks(folder)?;
        return Ok(gone);
    }
    let gone = match open_here::alone_as(folder, user) {
        Err(ClientError::OpenThere) => Ok(content_of(folder, user)?.is_empty()),
        _lock => delete_content(folder, user, still),
    };
    // Another that signed out may have deleted the account's lock while this waited, and
    // taking it made it again. Whoever is the last here sees to it.
    if let Ok(_alone) = open_here::alone(folder)
        && let Err(e) = remove_locks(folder)
    {
        tracing::warn!(error = %e, "couldn't delete a lock nobody holds");
    }
    gone
}

fn content_of(folder: &Path, user: UserId) -> Result<Vec<PathBuf>> {
    let mut content = kept(folder)?;
    content.retain(|path| whose(path) == Some(user) && is_content(path));
    Ok(content)
}

/// [`delete`], for whoever has the locks for it.
fn delete_content(folder: &Path, user: UserId, still: impl FnOnce() -> bool) -> Result<bool> {
    let content = content_of(folder, user)?;
    if !still() {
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
    Ok(true)
}

/// The accounts' locks, for whoever is alone in `folder`: nobody can be waiting for one,
/// nor for that of an account which gave way before.
fn remove_locks(folder: &Path) -> Result<()> {
    let kept = kept(folder)?.into_iter();
    let mut locks = kept.filter(|path| name(path).ends_with(open_here::ACCOUNT));
    locks.try_for_each(|path| remove_if_exists(&path))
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

    /// Two sign out at once: the second waits while the first deletes everything, the lock
    /// that the second is about to take too.
    #[test]
    fn whoever_signs_out_second_leaves_no_lock_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, user) = (dir.path().to_owned(), UserId::new());
        let first = open_here::alone(&folder).unwrap();
        let second = std::thread::spawn(move || delete(&folder, user, || false));
        // Time to find the first one there. Where that's too short it only shows less.
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(first);
        assert!(second.join().unwrap().unwrap());
        let left = std::fs::read_dir(dir.path()).unwrap();
        let left: Vec<_> = left.map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left, ["client.lock"]);
    }
}
