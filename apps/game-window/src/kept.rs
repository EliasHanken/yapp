//! What a game keeps on this computer, and the most it may.
//!
//! On a Mac the web view itself holds a page to [`MOST`], and tells it when that is full.
//! Windows has no such setting. So on both the store's folder is measured, before the game
//! opens and once a second after: past [`MOST_ON_DISK`] or [`MOST_FILES`] the game is ended. A
//! page can write for up to a second more than that.

use std::fs::{self, DirEntry, Metadata};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

/// The most a page keeps, in bytes.
pub const MOST: u64 = 64 * 1024 * 1024;
/// The most its folder takes, with what the web view needs around it.
pub const MOST_ON_DISK: u64 = 2 * MOST;
/// The most files and folders in it. Empty ones weigh nothing, and looking at them all takes
/// longer and longer. An empty page's folder has under 100 on a Mac, some hundreds on Windows.
const MOST_FILES: usize = 10_000;

const EVERY: Duration = Duration::from_secs(1);

/// The folder a store is in.
#[derive(Clone, Debug)]
pub struct Folder {
    pub path: PathBuf,
    /// Folders in it, by name, with what the web view can make again.
    pub besides: &'static [&'static str],
    /// Folders in it, from its top, with what the web view leaves of a page that crashed.
    pub remains: &'static [&'static str],
}

impl Folder {
    /// Take away what crashes left the last times, or a few of them would fill it for good.
    /// What can't go yet, as the last browser still ends, counts like all else.
    pub fn tidy(&self) {
        for name in self.remains {
            let _ = fs::remove_dir_all(self.path.join(name));
        }
    }

    /// Whether it takes more than `most` bytes, or too many files: which, in words for the
    /// log. A file that goes while this looks counts for nothing.
    pub fn full(&self, most: u64) -> Option<String> {
        let (mut size, mut files, mut left) = (0, 0, vec![self.path.clone()]);
        while let Some(folder) = left.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                files += 1;
                // Of the entry itself: a link isn't followed.
                match size_now(&entry) {
                    Ok(it) if !it.is_dir() => size += it.len(),
                    Ok(_) if !self.besides.iter().any(|name| entry.file_name() == *name) => {
                        left.push(entry.path());
                    }
                    _ => {}
                }
                if size > most {
                    return Some(format!("over {} MB", most >> 20));
                }
                if files > MOST_FILES {
                    return Some(format!("over {MOST_FILES} files"));
                }
            }
        }
        None
    }

    /// Call `then` once it's [`full`](Self::full).
    pub fn watch(self, most: u64, then: impl FnOnce(String) + Send + 'static) {
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(EVERY);
                if let Some(why) = self.full(most) {
                    return then(why);
                }
            }
        });
    }
}

/// Of the file itself where that's possible: for one that somebody still writes, a folder on
/// Windows goes on saying what it was before.
fn size_now(entry: &DirEntry) -> io::Result<Metadata> {
    fs::symlink_metadata(entry.path()).or_else(|_| entry.metadata())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn folder(name: &str) -> Folder {
        let name = format!("yapp-game-{name}-{}", std::process::id());
        Folder {
            path: std::env::temp_dir().join(name),
            besides: &["Cache"],
            remains: &["Web/Crashes"],
        }
    }

    #[test]
    fn a_folder_is_all_its_files_but_what_can_be_made_again() {
        let folder = folder("kept");
        assert_eq!(folder.full(0), None);
        for (name, size) in [("a", 5), ("in/b", 7), ("in/in/c", 11), ("Cache/d", 100)] {
            let file = folder.path.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, vec![0; size]).unwrap();
        }
        assert_eq!(folder.full(23), None);
        let (tell, told) = std::sync::mpsc::channel();
        let path = folder.path.clone();
        folder.watch(22, move |why| tell.send(why).unwrap());
        assert_eq!(told.recv_timeout(EVERY * 10).unwrap(), "over 0 MB");
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn what_a_crash_left_counts_until_the_next_time() {
        let folder = folder("crashed");
        for name in ["Web/Crashes/a", "Web/Saves/Crashes/b"] {
            let file = folder.path.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, [0; 10]).unwrap();
        }
        assert_eq!(folder.full(19).unwrap(), "over 0 MB");
        folder.tidy();
        assert_eq!(folder.full(10), None);
        assert_eq!(folder.full(9).unwrap(), "over 0 MB");
        // Nothing there is nothing to do.
        folder.tidy();
        fs::remove_dir_all(&folder.path).unwrap();
    }

    #[test]
    fn a_file_somebody_still_writes_counts_as_it_is_now() {
        use std::io::Write as _;

        let folder = folder("open");
        fs::create_dir_all(&folder.path).unwrap();
        let mut file = fs::File::create(folder.path.join("a")).unwrap();
        file.write_all(&[0; 100]).unwrap();
        assert_eq!(folder.full(99).unwrap(), "over 0 MB");
        drop(file);
        fs::remove_dir_all(&folder.path).unwrap();
    }

    #[test]
    fn empty_files_fill_it_too() {
        let folder = folder("many");
        fs::create_dir_all(&folder.path).unwrap();
        for i in 0..MOST_FILES {
            fs::write(folder.path.join(i.to_string()), "").unwrap();
        }
        assert_eq!(folder.full(1), None);
        fs::create_dir(folder.path.join("one more")).unwrap();
        assert_eq!(folder.full(1).unwrap(), "over 10000 files");
        fs::remove_dir_all(&folder.path).unwrap();
    }
}
