//! What a server left on this computer, deleted without signing in to it: for one that's
//! forgotten after its session ran out.

use std::io::ErrorKind::NotFound;

use crate::client::{ClientConfig, ClientHandle, remove_if_exists, session_storage};
use crate::error::Result;
use crate::paths::instance_dir;

impl ClientHandle {
    /// Delete the saved session for `config`'s server, and every account's cache and files
    /// there. For when no client is open on it. The server isn't told: a session that
    /// still works ends there when it runs out, or from another device.
    ///
    /// Its folder stays, with whatever else is in it: a running app may hold it.
    pub fn delete_kept(config: &ClientConfig) -> Result<()> {
        session_storage(config).delete()?;
        let folder = instance_dir(&config.data_dir, &config.server_origin);
        let kept = match std::fs::read_dir(folder) {
            Ok(kept) => kept,
            Err(e) if e.kind() == NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for file in kept {
            let path = file?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            // As `paths.rs` and `session.rs` name them, SQLite's own beside each cache too.
            if name.ends_with("-attachments") {
                std::fs::remove_dir_all(&path)?;
            } else if name.contains(".sqlite3") || name.starts_with("session.token") {
                remove_if_exists(&path)?;
            }
        }
        Ok(())
    }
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
            let cache = cache_path(dir.path(), &config.server_origin, UserId::new());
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
            (names.map(|f| f.unwrap().file_name().into_string().unwrap())).collect::<Vec<_>>()
        };
        ClientHandle::delete_kept(&a).unwrap();
        assert_eq!(left(&a), ["instance.lock"]);
        assert_eq!(left(&b).len(), 5, "another server's are its own");
    }
}
