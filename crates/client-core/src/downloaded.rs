//! Files from somebody else, on their way to the disk. [`write`] is the only way one gets
//! there: whole or not at all, never as a program that can be started, and marked as from
//! the internet, so the system can check it or warn before it's opened.
//!
//! Everything that comes from the server counts, your own files included: what comes back
//! needn't be what you sent. What YAPP makes for you (your export, your recovery codes,
//! your camera background) doesn't.
//!
//! - macOS: the quarantine attribute.
//! - Windows: the `Zone.Identifier` stream.
//! - Linux has no such mark. There a file only runs once it's made executable, which a new
//!   file isn't.
//!
//! Other programs can read the mark, so it never says who sent the file, where, or from
//! which server.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

/// Write `contents` to `path`, replacing a file that's there, and mark it. A disk that
/// can't hold the mark still gets the file.
pub(crate) fn write(path: &Path, contents: impl Read) -> io::Result<()> {
    write_marked_by(mark, path, contents)
}

fn write_marked_by(
    mark: impl Fn(&Path) -> io::Result<()>,
    path: &Path,
    mut contents: impl Read,
) -> io::Result<()> {
    // Marked under a temporary name beside it, so it's never there without its mark.
    let partial = path.with_file_name(format!(".yapp-{:016x}.part", fastrand::u64(..)));
    let written = File::create_new(&partial)
        .and_then(|mut file| io::copy(&mut contents, &mut file))
        .and_then(|_| {
            if let Err(e) = mark(&partial) {
                // Without the file's name, which is private.
                tracing::warn!("a downloaded file couldn't be marked as downloaded: {e}");
            }
            fs::rename(&partial, path)
        });
    if written.is_err() {
        let _ = fs::remove_file(&partial);
    }
    written
}

#[cfg(target_os = "macos")]
const QUARANTINE: &str = "com.apple.quarantine";

#[cfg(target_os = "macos")]
fn mark(file: &Path) -> io::Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_err(io::Error::other)?.as_secs();
    // The flags browsers give a download, when, and the app. Last would be an id in the
    // system's own list of downloads, which YAPP adds nothing to.
    let value = format!("0081;{now:08x};YAPP;");
    let flags = rustix::fs::XattrFlags::empty();
    Ok(rustix::fs::setxattr(
        file,
        QUARANTINE,
        value.as_bytes(),
        flags,
    )?)
}

#[cfg(windows)]
fn mark(file: &Path) -> io::Result<()> {
    let mut stream = file.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    // Zone 3 is the internet.
    fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(not(any(target_os = "macos", windows)))]
fn mark(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_replaced_whole_and_nothing_else_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "an older, longer file").unwrap();
        write(&path, &b"new"[..]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_download_that_fails_leaves_what_was_there() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("cut off"))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "old").unwrap();
        let failed = write(&path, (&b"ne"[..]).chain(Broken));
        assert_eq!(failed.unwrap_err().to_string(), "cut off");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_disk_that_cant_hold_the_mark_still_gets_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        let unsupported = |_: &Path| Err(io::ErrorKind::Unsupported.into());
        write_marked_by(unsupported, &path, &b"hello"[..]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_downloaded_file_can_never_be_started_as_it_is() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        // Not even over a file that could.
        fs::write(&path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        write(&path, &b"#!/bin/sh\n"[..]).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0, "{mode:o}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn on_a_mac_a_downloaded_file_is_quarantined_and_the_mark_names_only_yapp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a private name.txt");
        write(&path, &b"hello"[..]).unwrap();
        let mut value = [0u8; 256];
        let read = rustix::fs::getxattr(&path, QUARANTINE, &mut value).unwrap();
        let value = std::str::from_utf8(&value[..read]).unwrap();
        let parts: Vec<&str> = value.split(';').collect();
        let [flags, when, "YAPP", ""] = parts[..] else {
            panic!("{value}");
        };
        assert_eq!(flags, "0081");
        let when = u64::from_str_radix(when, 16).unwrap();
        let now = std::time::SystemTime::now();
        let now = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert!((now - 60..=now).contains(&when), "{value}");
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_a_downloaded_file_is_from_the_internet_and_the_mark_says_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a private name.txt");
        write(&path, &b"hello"[..]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        let mark = dir.path().join("a private name.txt:Zone.Identifier");
        assert_eq!(
            fs::read_to_string(mark).unwrap(),
            "[ZoneTransfer]\r\nZoneId=3\r\n"
        );
    }
}
