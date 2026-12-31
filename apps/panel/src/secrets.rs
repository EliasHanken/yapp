//! Where a bot project keeps its secrets: `.yapp/bot-token` and `.yapp/webhook-secret`,
//! each readable by its owner alone (`0600`, in a `0700` folder), written so they are
//! never readable by others even for a moment, and git is told to leave them alone. Their
//! values are never printed.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use yapp_bot::BotToken;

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

/// More than any file here has.
const MOST_BYTES: u64 = 64 * 1024;

/// The bot's token in `project`, if it's a file of that folder and for its owner alone.
pub fn token_in(project: &Path) -> Result<BotToken> {
    let file = token_file(project);
    let read = || -> Result<BotToken> {
        let mut opened = open_own(project, &file)?;
        #[cfg(unix)]
        if std::os::unix::fs::PermissionsExt::mode(&opened.metadata()?.permissions()) & 0o077 != 0 {
            anyhow::bail!("others can read it too: run `chmod 600` on it");
        }
        Ok(BotToken::new(text_of(&mut opened)?)?)
    };
    read().with_context(|| format!("Can't use {}", file.display()))
}

/// What's in `file`, which is in the secrets folder of `project`.
pub fn read_own(project: &Path, file: &Path) -> io::Result<String> {
    text_of(&mut open_own(project, file)?)
}

/// Whether the secrets folder of `project` is there and only leads somewhere else.
pub fn leads_elsewhere(project: &Path) -> bool {
    std::fs::symlink_metadata(dir(project)).is_ok_and(|there| !there.is_dir())
}

fn text_of(file: &mut File) -> io::Result<String> {
    let mut text = String::new();
    file.take(MOST_BYTES).read_to_string(&mut text)?;
    Ok(text)
}

/// What's in `path`, a file somebody may have been given: a plain one that isn't longer than any
/// here, so that neither a pipe nor a disk full of it holds this up.
pub fn read_plain(path: &Path) -> io::Result<String> {
    let no = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let mut how = File::options();
    how.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut how,
        nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK,
    );
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(no("it isn't a plain file"));
    }
    let file = how.open(path)?;
    let mut text = String::new();
    match file.metadata()?.is_file() {
        true => file.take(MOST_BYTES + 1).read_to_string(&mut text)?,
        false => return Err(no("it isn't a plain file")),
    };
    match text.len() as u64 > MOST_BYTES {
        true => Err(no("it's longer than 64 KB")),
        false => Ok(text),
    }
}

fn open_own(project: &Path, file: &Path) -> io::Result<File> {
    open_plain(project, file, File::options().read(true))
}

/// The file `name` in the secrets folder of `project`, to lock: an empty one if there's none.
/// `NotFound` if there's no such folder.
pub fn open_lock(project: &Path, name: &str) -> io::Result<File> {
    let mut how = File::options();
    how.create(true).truncate(false).write(true);
    open_plain(project, &dir(project).join(name), &mut how)
}

/// Open `file` in the secrets folder of `project` as `how` says, if both are really there. Whoever
/// hands somebody a folder can put a link in it, and another file of theirs would be used.
fn open_plain(project: &Path, file: &Path, how: &mut OpenOptions) -> io::Result<File> {
    let no = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    if !std::fs::symlink_metadata(dir(project))?.is_dir() {
        return Err(no("its folder leads somewhere else"));
    }
    // The link itself is opened, or nothing. Nor does this wait for a pipe.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        how,
        nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK,
    );
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(how, FILE_FLAG_OPEN_REPARSE_POINT);
    let opened = how.open(file)?;
    let there = opened.metadata()?;
    // Another name of a file elsewhere is as good as a link.
    #[cfg(unix)]
    let is_only_here = std::os::unix::fs::MetadataExt::nlink(&there) == 1;
    #[cfg(not(unix))]
    let is_only_here = true;
    if !there.is_file() || !is_only_here {
        return Err(no("it isn't a plain file of this folder"));
    }
    Ok(opened)
}

/// Opens a link as itself, on Windows.
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Write `secret` to `path`, creating it `0600` (its folder `0700`) and replacing what
/// was there. All of it or nothing: after an error, or if the computer stops, the old one is there.
pub fn write(path: &Path, secret: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
        keep_out_of_git(parent)?;
    }
    // By one name, so what a stopped computer left of a secret goes with the next.
    put(path, NEW, &format!("{secret}\n")).with_context(|| format!("writing {}", path.display()))
}

/// What a new file ends with until it's whole.
const NEW: &str = "new";

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".");
    beside.push(ending);
    PathBuf::from(beside)
}

/// Take the bot's token out of `project`, and a new one that was never finished.
pub fn remove_token(project: &Path) -> io::Result<()> {
    let file = token_file(project);
    for file in [beside(&file, NEW), file] {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Put a private file with `text` at `path`, in place of what's there. It's written beside it
/// first, under the same name with `ending`: a fresh one each time, so an old one's looser mode
/// can't carry over, and a link there is replaced and not followed.
fn put(path: &Path, ending: &str, text: &str) -> io::Result<()> {
    let beside = beside(path, ending);
    match std::fs::remove_file(&beside) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = open_private(&beside).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let done = written.and_then(|()| std::fs::rename(&beside, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done?;
    // That it has its name now, too: something else may be deleted next because of it. Not every
    // disk can say so.
    #[cfg(unix)]
    if let Some(parent) = path.parent().and_then(|parent| File::open(parent).ok()) {
        let _ = parent.sync_all();
    }
    Ok(())
}

/// Whether `path` could hold a token: written, and read back as one will be.
pub fn try_out(path: &Path) -> Result<()> {
    let kept = write(path, "yapp_b_only-a-trial").and_then(|()| Ok(BotToken::from_file(path)?));
    let _ = std::fs::remove_file(path);
    kept.map(drop)
}

/// With a file of its own in `dir`: the project's `.gitignore` is its maker's to write.
fn keep_out_of_git(dir: &Path) -> Result<()> {
    const ALL: &str = "*\n";
    let file = dir.join(".gitignore");
    let is_file = std::fs::symlink_metadata(&file).is_ok_and(|there| there.is_file());
    if is_file && std::fs::read_to_string(&file).is_ok_and(|there| there == ALL) {
        return Ok(());
    }
    // Two helpers may do this at once, in the folder for all tokens.
    let ending = format!("new-{}", std::process::id());
    put(&file, &ending, ALL).with_context(|| format!("writing {}", file.display()))
}

#[cfg(unix)]
fn open_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> io::Result<File> {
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
        let token = BotToken::from_file(&path).unwrap();
        assert_eq!(token.expose(), "yapp_b_second");
        std::fs::remove_dir_all(project).unwrap();
    }

    /// Whoever hands somebody a folder can put one in it.
    #[cfg(unix)]
    #[test]
    fn a_link_in_the_folder_is_never_followed() {
        use std::os::unix::fs::symlink;
        let (project, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (project, elsewhere) = (project.path(), elsewhere.path());
        let other = elsewhere.join("bot-token");
        write(&other, "yapp_b_another").unwrap();
        create_private_dir(&dir(project)).unwrap();
        let file = token_file(project);

        symlink(&other, &file).unwrap();
        assert!(token_in(project).is_err() && read_own(project, &file).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::hard_link(&other, &file).unwrap();
        assert!(token_in(project).is_err());
        std::fs::remove_file(&file).unwrap();
        let pipe = std::process::Command::new("mkfifo").arg(&file).status();
        assert!(pipe.unwrap().success());
        assert!(token_in(project).is_err(), "and it doesn't wait");
        std::fs::remove_file(&file).unwrap();

        // Nor is one written into.
        let precious = elsewhere.join("precious");
        std::fs::write(&precious, "mine").unwrap();
        symlink(&precious, dir(project).join(".gitignore")).unwrap();
        write(&file, "yapp_b_own").unwrap();
        assert_eq!(std::fs::read_to_string(&precious).unwrap(), "mine");
        assert_eq!(token_in(project).unwrap().expose(), "yapp_b_own");

        std::fs::remove_dir_all(dir(project)).unwrap();
        assert!(!leads_elsewhere(project));
        symlink(elsewhere, dir(project)).unwrap();
        assert!(leads_elsewhere(project) && token_in(project).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_is_a_plain_file_of_the_folder() {
        use std::os::unix::fs::symlink;
        let (project, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let project = project.path();
        let none = open_lock(project, "turn").unwrap_err();
        assert_eq!(none.kind(), io::ErrorKind::NotFound);
        create_private_dir(&dir(project)).unwrap();
        for _ in 0..2 {
            open_lock(project, "turn").unwrap();
        }
        let (there, made) = (
            elsewhere.path().join("there"),
            elsewhere.path().join("made"),
        );
        std::fs::write(&there, "mine").unwrap();
        for (name, to) in [("a", &there), ("b", &made)] {
            symlink(to, dir(project).join(name)).unwrap();
            assert!(open_lock(project, name).is_err());
        }
        assert!(!made.exists(), "nothing is made through a link");
        std::fs::hard_link(&there, dir(project).join("c")).unwrap();
        assert!(open_lock(project, "c").is_err());
    }

    /// Something is in the way of the new one, as a full disk would be.
    #[test]
    fn the_old_one_stays_until_the_new_one_is_whole() {
        let project = tempfile::tempdir().unwrap();
        let path = token_file(project.path());
        write(&path, "yapp_b_first").unwrap();
        let beside = dir(project.path()).join("bot-token.new");
        std::fs::create_dir(&beside).unwrap();
        assert!(write(&path, "yapp_b_second").is_err());
        assert_eq!(token_in(project.path()).unwrap().expose(), "yapp_b_first");
        std::fs::remove_dir(&beside).unwrap();
        // What a computer that stopped left there.
        std::fs::write(&beside, "yapp_b_ha").unwrap();
        write(&path, "yapp_b_second").unwrap();
        assert_eq!(token_in(project.path()).unwrap().expose(), "yapp_b_second");
        assert!(!beside.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_token_others_can_read_isnt_taken() {
        use std::os::unix::fs::PermissionsExt as _;
        let project = tempfile::tempdir().unwrap();
        let path = token_file(project.path());
        write(&path, "yapp_b_first").unwrap();
        for (mode, is_taken) in [(0o640, false), (0o604, false), (0o600, true)] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(token_in(project.path()).is_ok(), is_taken, "{mode:o}");
        }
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
        let token = BotToken::from_file(&path).unwrap();
        assert_eq!(token.expose(), "yapp_b_second");
        std::fs::remove_dir_all(project).unwrap();
    }
}
