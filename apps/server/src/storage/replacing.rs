//! Putting one stored file in place of another. What points at them is in the database, so
//! a process can be killed when that has changed and the old file is still there, and no
//! row names it any more. A mark on the disk, made first, names both until that's settled.

use std::io;
use std::path::{Path, PathBuf};

use super::{ObjectStore, object_path};

/// The file `new` goes in place of `old`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacing {
    pub old: String,
    pub new: String,
}

impl Replacing {
    /// The mark has nothing in it, so there's no half of one.
    fn mark(&self, root: &Path) -> PathBuf {
        marks(root).join(format!("{}.{}", self.old, self.new))
    }
}

fn marks(root: &Path) -> PathBuf {
    root.join("replacing")
}

impl ObjectStore {
    /// Mark `these` before `new` is stored. The mark is on the disk when this returns.
    pub async fn begin_replacing(&self, these: &Replacing) -> io::Result<()> {
        let ObjectStore::Local { root } = self;
        let (root, mark) = (root.clone(), these.mark(root));
        blocking(move || {
            std::fs::create_dir_all(marks(&root))?;
            std::fs::File::create(mark)?.sync_all()?;
            sync_folder(&marks(&root))?;
            sync_folder(&root)
        })
        .await
    }

    /// The marks there are: what was begun and never settled.
    pub async fn replacing(&self) -> io::Result<Vec<Replacing>> {
        let ObjectStore::Local { root } = self;
        let mut dir = match tokio::fs::read_dir(marks(root)).await {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut found = Vec::new();
        while let Some(entry) = dir.next_entry().await? {
            let name = entry.file_name();
            if let Some((old, new)) = name.to_str().and_then(|name| name.split_once('.')) {
                let (old, new) = (old.to_owned(), new.to_owned());
                found.push(Replacing { old, new });
            }
        }
        Ok(found)
    }

    /// One of the two files is gone for good, so the mark goes too.
    pub async fn done_replacing(&self, these: &Replacing) -> io::Result<()> {
        let ObjectStore::Local { root } = self;
        let mark = these.mark(root);
        let folders = [&these.old, &these.new].map(|key| folder_of(root, key));
        blocking(move || {
            // The removal first: a mark that went before it wouldn't bring it back.
            for folder in folders.iter().filter(|folder| folder.exists()) {
                sync_folder(folder)?;
            }
            std::fs::remove_file(mark)
        })
        .await
    }

    /// The stored file `key` is still there, whole, if the power goes now.
    pub async fn put_on_disk(&self, key: &str) -> io::Result<()> {
        let ObjectStore::Local { root } = self;
        let (file, folder) = (object_path(root, key), folder_of(root, key));
        let objects = root.join("objects");
        blocking(move || {
            // Windows syncs only a file opened to be written.
            let file = std::fs::OpenOptions::new().write(true).open(file)?;
            file.sync_all()?;
            sync_folder(&folder)?;
            sync_folder(&objects)
        })
        .await
    }
}

fn folder_of(root: &Path, key: &str) -> PathBuf {
    let mut path = object_path(root, key);
    path.pop();
    path
}

async fn blocking(run: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    let ran = tokio::task::spawn_blocking(run).await;
    ran.map_err(io::Error::other)?
}

/// Which names are in it is on the disk.
#[cfg(unix)]
fn sync_folder(folder: &Path) -> io::Result<()> {
    std::fs::File::open(folder)?.sync_all()
}

/// Windows keeps names in its journal, and has no such call.
#[cfg(not(unix))]
fn sync_folder(_: &Path) -> io::Result<()> {
    Ok(())
}
