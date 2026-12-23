//! The start key's file: how the key gets from the server to the bots' process, and to
//! nobody else.
//!
//! The folder is the operator's to make (`/run/yapp-bots`), and only the server's user
//! may write in it. If it's set-group-id, the file is readable by the folder's group too:
//! that's the bots' process, running as a user of its own. Otherwise the file is the
//! server's user's alone.

use std::io::Write as _;
use std::path::Path;

use anyhow::Context as _;
use yapp_protocol::official::StartKey;

/// Write `start` to `path`, in place of an earlier start's: whole or not at all, and never
/// readable by more people on the way.
pub(super) fn write(path: &Path, start: &StartKey) -> anyhow::Result<()> {
    let shown = path.display();
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .with_context(|| format!("the bots' key file needs a folder: {shown}"))?;
    let mode = mode_in(folder)?;
    let new = path.with_extension(format!("{}.new", std::process::id()));
    // Left by a server that died here, with this process id.
    let _ = std::fs::remove_file(&new);
    let written = write_new(&new, mode, &serde_json::to_vec(start)?)
        .and_then(|()| std::fs::rename(&new, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written.with_context(|| format!("writing the bots' key file {shown}"))
}

/// Who may read a key file in `folder`, as a file mode. Fails if others may write there:
/// they could put a file of their own in its place.
fn mode_in(folder: &Path) -> anyhow::Result<u32> {
    let shown = folder.display();
    let about = std::fs::metadata(folder).with_context(|| format!("the folder {shown}"))?;
    anyhow::ensure!(about.is_dir(), "{shown} isn't a folder");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = about.permissions().mode();
        anyhow::ensure!(
            mode & 0o022 == 0,
            "others may write in {shown} (mode {:o})",
            mode & 0o7777
        );
        if mode & 0o2000 != 0 {
            return Ok(0o640);
        }
    }
    Ok(0o600)
}

fn write_new(path: &Path, mode: u32, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(mode);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // Whatever the umask took away.
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    let _ = mode;
    file.write_all(bytes)
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn start(key: &str) -> StartKey {
        StartKey {
            server: ([127, 0, 0, 1], 40123).into(),
            key: key.into(),
        }
    }

    fn folder(mode: u32) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        dir
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_key_file_is_its_users_alone() {
        let dir = folder(0o755);
        let path = dir.path().join("key");
        write(&path, &start("one")).unwrap();
        assert_eq!(mode_of(&path), 0o600);
        // The next start's takes its place, whoever could read the old one.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        write(&path, &start("two")).unwrap();
        assert_eq!(mode_of(&path), 0o600);
        let kept: StartKey = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(kept, start("two"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_set_group_id_folder_lets_its_group_read_and_nobody_else() {
        let dir = folder(0o2750);
        let path = dir.path().join("key");
        write(&path, &start("one")).unwrap();
        assert_eq!(mode_of(&path), 0o640);
    }

    #[test]
    fn no_key_goes_where_others_may_write() {
        for mode in [0o770, 0o2770, 0o703, 0o1777] {
            let dir = folder(mode);
            let path = dir.path().join("key");
            assert!(write(&path, &start("one")).is_err(), "{mode:o}");
            assert!(!path.exists());
        }
        let dir = folder(0o700);
        assert!(write(&dir.path().join("missing/key"), &start("one")).is_err());
        assert!(write(Path::new("key"), &start("one")).is_err());
    }
}
