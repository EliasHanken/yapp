//! What a server left on this computer, deleted without signing in to it: for one that's
//! forgotten after its session ran out.

use std::borrow::Cow;
use std::io::ErrorKind::NotFound;
use std::path::{Path, PathBuf};

use crate::client::{ClientConfig, ClientHandle, remove_if_exists, session_storage};
use crate::error::Result;
use crate::open_here;
use crate::paths::instance_dir;

impl ClientHandle {
    /// Delete the saved session for `config`'s server, and every account's cache and files
    /// there: messages, drafts, and what wasn't sent yet. [`ClientError::OpenThere`] while
    /// a client is open on it, here or in another program.
    ///
    /// The server isn't told, for now: a session that still works ends there when it runs
    /// out, or from another device. Its folder stays, with whatever else is in it: a
    /// running app may hold it.
    ///
    /// [`ClientError::OpenThere`]: crate::ClientError::OpenThere
    pub fn delete_kept(config: &ClientConfig) -> Result<()> {
        let folder = folder(config);
        let _alone = match folder.try_exists()? {
            true => Some(open_here::alone(&folder)?),
            false => None,
        };
        session_storage(config).delete()?;
        for path in kept(config)? {
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                remove_if_exists(&path)?;
            }
        }
        Ok(())
    }

    /// Whether `config`'s server left messages or files here, for asking before they go.
    pub fn keeps_messages(config: &ClientConfig) -> Result<bool> {
        Ok(kept(config)?
            .iter()
            .any(|path| !name(path).starts_with(SESSION)))
    }
}

/// The saved session's file, as `client.rs` names it.
const SESSION: &str = "session.token";

fn folder(config: &ClientConfig) -> PathBuf {
    instance_dir(&config.data_dir, &config.server_origin)
}

fn name(path: &Path) -> Cow<'_, str> {
    path.file_name().unwrap_or_default().to_string_lossy()
}

/// What accounts left in the server's folder, as `paths.rs` names it: each one's cache with
/// SQLite's own files beside it, its attachments, and the session.
fn kept(config: &ClientConfig) -> Result<Vec<PathBuf>> {
    let found = match std::fs::read_dir(folder(config)) {
        Ok(found) => found,
        Err(e) if e.kind() == NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut kept = Vec::new();
    for file in found {
        let path = file?.path();
        let name = name(&path);
        if name.ends_with("-attachments") || name.contains(".sqlite3") || name.starts_with(SESSION)
        {
            kept.push(path);
        }
    }
    Ok(kept)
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
            let client = open_here::beside_others(&folder).unwrap();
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
        let clients = [(); 2].map(|()| open_here::beside_others(&folder(&a)).unwrap());
        for client in clients {
            let refused = ClientHandle::delete_kept(&a);
            assert!(matches!(refused, Err(crate::ClientError::OpenThere)));
            assert_eq!(left(&a).len(), 6, "all of it, and the clients' lock");
            drop(client);
        }
        ClientHandle::delete_kept(&a).unwrap();
        assert_eq!(left(&a), ["client.lock", "instance.lock"]);
        assert_eq!(left(&b).len(), 6, "another server's are its own");
        assert!(!ClientHandle::keeps_messages(&a).unwrap());
    }
}
