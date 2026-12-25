//! Where a bot project keeps its secrets: `.yapp/bot-token` and `.yapp/webhook-secret`,
//! each readable by its owner alone (`0600`, in a `0700` folder), written so they are
//! never readable by others even for a moment, and git is told to leave them alone. Their
//! values are never printed.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

/// The project's secrets folder.
pub fn dir(project: &Path) -> PathBuf {
    project.join(".yapp")
}

/// The bot's token.
pub fn token_file(project: &Path) -> PathBuf {
    dir(project).join("bot-token")
}

/// The app's webhook secret (for bots that take webhooks).
pub fn webhook_secret_file(project: &Path) -> PathBuf {
    dir(project).join("webhook-secret")
}

/// Write `secret` to `path`, creating it `0600` (its folder `0700`) and replacing what
/// was there.
pub fn write(path: &Path, secret: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
        keep_out_of_git(parent)?;
    }
    // A fresh file each time, so an old one's looser mode can't carry over.
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("replacing {}", path.display())),
    }
    let mut file = open_private(path).with_context(|| format!("creating {}", path.display()))?;
    writeln!(file, "{secret}").with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// With a file of its own in `dir`: the project's `.gitignore` is its maker's to write.
fn keep_out_of_git(dir: &Path) -> Result<()> {
    const ALL: &str = "*\n";
    let file = dir.join(".gitignore");
    if std::fs::read_to_string(&file).is_ok_and(|there| there == ALL) {
        return Ok(());
    }
    std::fs::write(&file, ALL).with_context(|| format!("writing {}", file.display()))
}

#[cfg(unix)]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    // A user's own folders are private to them through their ACLs.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(unix)]
pub fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("making {} private", dir.display()))
}

#[cfg(not(unix))]
pub fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_token_reads_back_on_every_platform() {
        let project =
            std::env::temp_dir().join(format!("yapp-panel-readback-{}", std::process::id()));
        let path = token_file(&project);
        write(&path, "yapp_b_first").unwrap();
        write(&path, "yapp_b_second").unwrap();
        let token = yapp_bot::BotToken::from_file(&path).unwrap();
        assert_eq!(token.expose(), "yapp_b_second");
        std::fs::remove_dir_all(project).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn secrets_are_written_for_their_owner_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let project =
            std::env::temp_dir().join(format!("yapp-panel-secrets-{}", std::process::id()));
        let path = token_file(&project);
        write(&path, "yapp_b_first").unwrap();
        // Loosen it, as a careless copy might; the next write makes a private file again.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write(&path, "yapp_b_second").unwrap();

        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir(&project)), 0o700);
        let token = yapp_bot::BotToken::from_file(&path).unwrap();
        assert_eq!(token.expose(), "yapp_b_second");
        std::fs::remove_dir_all(project).unwrap();
    }
}
