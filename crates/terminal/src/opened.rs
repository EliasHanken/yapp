//! Which YAPP opened this `yapp-term`, when the app opened it and not the person.
//!
//! A program opened by the system in a new terminal window gets no arguments and nothing
//! of the app's environment. An app with a data folder of its own (`YAPP_DATA_DIR`) would
//! not be found, so it leaves word first: a small file in this user's temporary folder that
//! names the helper it's for and the data folder. The helper takes it away as it reads it,
//! and only believes one that is this user's alone, meant for it and from just now.
//!
//! It gives nobody anything new: a program of this user can offer itself as the app anyway
//! ([`crate::local`]), and the file says nothing but where a folder is.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long word is good for: a slow terminal has started by then.
const FRESH: Duration = Duration::from_secs(60);

/// The most that is read: two paths.
const MOST: u64 = 16 * 1024;

const NAME: &str = "yapp-term-opened";

/// Says that the `helper` about to be opened belongs to the app with the folder `data`.
pub fn leave_word(helper: &Path, data: &Path) -> io::Result<()> {
    leave_word_in(&std::env::temp_dir(), helper, data)
}

/// The data folder of the app that has just opened this `helper`, if one did and said so.
/// Once: the word is gone afterwards.
pub fn take_word(helper: &Path) -> Option<PathBuf> {
    take_word_in(&std::env::temp_dir(), helper)
}

fn leave_word_in(folder: &Path, helper: &Path, data: &Path) -> io::Result<()> {
    let helper = helper.canonicalize()?;
    let data = std::path::absolute(data)?;
    let place = folder.join(NAME);
    match std::fs::remove_file(&place) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // Never into a file, or through a link, that someone else put there.
    let mut word = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(place)?;
    // No path has a zero byte in it.
    word.write_all(
        &[helper.as_os_str(), data.as_os_str()]
            .map(OsStr::as_bytes)
            .join(&0),
    )
}

fn take_word_in(folder: &Path, helper: &Path) -> Option<PathBuf> {
    let place = folder.join(NAME);
    let about = std::fs::symlink_metadata(&place).ok()?;
    let me = rustix::process::geteuid().as_raw();
    if !about.is_file() || about.uid() != me || about.mode() & 0o077 != 0 {
        return None;
    }
    let mut word = Vec::new();
    let file = File::open(&place).ok()?;
    file.take(MOST).read_to_end(&mut word).ok()?;
    let mut parts = word.splitn(2, |byte| *byte == 0);
    let (meant, data) = (parts.next()?, parts.next()?);
    if meant != helper.canonicalize().ok()?.as_os_str().as_bytes() {
        return None;
    }
    std::fs::remove_file(&place).ok()?;
    let fresh = about
        .modified()
        .ok()?
        .elapsed()
        .is_ok_and(|age| age < FRESH);
    let data = PathBuf::from(std::ffi::OsString::from_vec(data.to_vec()));
    (fresh && data.is_absolute()).then_some(data)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::SystemTime;

    use super::*;

    /// A temporary folder with a helper in it.
    fn folder() -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().expect("a folder");
        let helper = folder.path().join("yapp-term");
        std::fs::write(&helper, "").expect("a helper");
        (folder, helper)
    }

    #[test]
    fn the_helper_reads_once_which_app_opened_it() {
        let (folder, helper) = folder();
        let data = Path::new("/Users/me/YAPP's data/ü");
        leave_word_in(folder.path(), &helper, Path::new("/earlier")).expect("left");
        leave_word_in(folder.path(), &helper, data).expect("left again");
        assert_eq!(take_word_in(folder.path(), &helper).as_deref(), Some(data));
        assert_eq!(take_word_in(folder.path(), &helper), None);
    }

    #[test]
    fn word_for_another_helper_is_left_alone() {
        let (folder, helper) = folder();
        let (_other, theirs) = self::folder();
        leave_word_in(folder.path(), &theirs, Path::new("/data")).expect("left");
        assert_eq!(take_word_in(folder.path(), &helper), None);
        assert!(take_word_in(folder.path(), &theirs).is_some());
    }

    #[test]
    fn old_word_counts_for_nothing_and_goes() {
        let (folder, helper) = folder();
        leave_word_in(folder.path(), &helper, Path::new("/data")).expect("left");
        let word = File::options().write(true).open(folder.path().join(NAME));
        (word.expect("the word"))
            .set_modified(SystemTime::now() - FRESH)
            .expect("made old");
        assert_eq!(take_word_in(folder.path(), &helper), None);
        assert!(!folder.path().join(NAME).exists());
    }

    #[test]
    fn a_link_and_a_file_others_can_reach_arent_believed() {
        let (folder, helper) = folder();
        let place = folder.path().join(NAME);
        leave_word_in(folder.path(), &helper, Path::new("/data")).expect("left");
        std::fs::set_permissions(&place, std::fs::Permissions::from_mode(0o644)).expect("loose");
        assert_eq!(take_word_in(folder.path(), &helper), None);

        let aside = folder.path().join("aside");
        std::fs::set_permissions(&place, std::fs::Permissions::from_mode(0o600)).expect("tight");
        std::fs::rename(&place, &aside).expect("moved");
        std::os::unix::fs::symlink(&aside, &place).expect("a link");
        assert_eq!(take_word_in(folder.path(), &helper), None);

        // Leaving word replaces the link and doesn't write through it.
        let before = std::fs::read(&aside).expect("the target");
        leave_word_in(folder.path(), &helper, Path::new("/new")).expect("left");
        assert_eq!(std::fs::read(&aside).expect("the target"), before);
        assert_eq!(
            take_word_in(folder.path(), &helper).as_deref(),
            Some(Path::new("/new"))
        );
    }
}
