//! The songs in the owner's folder. They're only read, and only from that folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::words::tidy;

/// The most songs, and how deep folders are looked into.
const MOST_SONGS: usize = 10_000;
const DEEPEST: usize = 8;
/// Words that say nothing about what to play: "play something calm, please".
const FILLERS: &[&str] = &[
    "a",
    "an",
    "any",
    "from",
    "music",
    "please",
    "some",
    "something",
    "song",
    "songs",
    "the",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub artist: Option<String>,
    /// The folder it's in, if that isn't the owner's own one.
    pub folder: Option<String>,
    pub path: PathBuf,
}

#[derive(Debug, Default)]
pub struct Library {
    songs: Vec<Arc<Song>>,
}

impl Library {
    /// What's in `folder` now, in the order of its names.
    pub fn read(folder: &Path) -> Result<Library> {
        let root = folder.canonicalize();
        let root = root.with_context(|| format!("can't open {}", folder.display()))?;
        let mut songs = Vec::new();
        look(&root, &root, 0, &mut songs);
        songs.sort_by(|a, b| a.path.cmp(&b.path));
        let songs = songs.into_iter().map(Arc::new).collect();
        Ok(Library { songs })
    }

    pub fn songs(&self) -> &[Arc<Song>] {
        &self.songs
    }

    /// The folders, with how many songs each has.
    pub fn folders(&self) -> Vec<(String, usize)> {
        let mut folders: Vec<(String, usize)> = Vec::new();
        for folder in self.songs.iter().filter_map(|song| song.folder.as_ref()) {
            match folders.iter_mut().find(|(name, _)| name == folder) {
                Some((_, songs)) => *songs += 1,
                None => folders.push((folder.clone(), 1)),
            }
        }
        folders
    }

    /// The songs that `wanted` means: the one with that title, or else all that have each of its
    /// words in their title, artist or folder. Words that say nothing don't count, and nothing
    /// else but those means every song.
    pub fn find(&self, wanted: &str) -> Vec<Arc<Song>> {
        let wanted = wanted.trim().to_lowercase();
        let titled = |song: &&Arc<Song>| song.title.to_lowercase() == wanted;
        if let Some(song) = self.songs.iter().find(titled) {
            return vec![Arc::clone(song)];
        }
        let words = wanted.split(|c: char| !c.is_alphanumeric());
        let words: Vec<&str> = words
            .filter(|word| !word.is_empty() && !FILLERS.contains(word))
            .collect();
        let has_all = |song: &&Arc<Song>| {
            let of = [
                Some(&song.title),
                song.artist.as_ref(),
                song.folder.as_ref(),
            ];
            let all = of.into_iter().flatten().map(|s| s.to_lowercase());
            let all: Vec<String> = all.collect();
            words
                .iter()
                .all(|word| all.iter().any(|s| s.contains(word)))
        };
        self.songs.iter().filter(has_all).cloned().collect()
    }
}

/// Adds the songs in `folder`, and in those in it. What can't be read is left out.
fn look(root: &Path, folder: &Path, depth: usize, songs: &mut Vec<Song>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if songs.len() >= MOST_SONGS {
            return;
        }
        // Hidden files are the system's own. A link may point anywhere: only what's really in
        // the owner's folder counts.
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        let Some(path) = entry
            .path()
            .canonicalize()
            .ok()
            .filter(|p| p.starts_with(root))
        else {
            continue;
        };
        if hidden {
            continue;
        }
        if path.is_dir() {
            // A link to a folder further up would go round and round.
            let link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
            if depth < DEEPEST && !link {
                look(root, &path, depth + 1, songs);
            }
        } else if let Some(song) = song(root, &path) {
            songs.push(song);
        }
    }
}

/// The song in `path`, named by its file: "03 The Harbour Lights - Paper lanterns.mp3".
fn song(root: &Path, path: &Path) -> Option<Song> {
    let kind = path.extension()?.to_str()?.to_lowercase();
    if !["mp3", "wav"].contains(&kind.as_str()) {
        return None;
    }
    let name = path.file_stem()?.to_string_lossy().replace('_', " ");
    let numbered = name.trim_start_matches(|c: char| c.is_ascii_digit());
    let numbered = numbered.trim_start_matches(['.', '-', ' ']);
    let name = if numbered.is_empty() { &name } else { numbered };
    let (artist, title) = match name.split_once(" - ") {
        Some((artist, title)) => (Some(tidy(artist)), tidy(title)),
        None => (None, tidy(name)),
    };
    let folder = path.parent().filter(|folder| *folder != root);
    let folder = folder.and_then(|folder| folder.file_name());
    Some(Song {
        title,
        artist: artist.filter(|artist| !artist.is_empty()),
        folder: folder.map(|name| tidy(&name.to_string_lossy())),
        path: path.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own that goes away with the test.
    struct Folder(PathBuf);

    impl Folder {
        fn with(name: &str, files: &[&str]) -> Folder {
            let name = format!("yapp-music-{name}-{}", std::process::id());
            let folder = Folder(std::env::temp_dir().join(name));
            for file in files {
                let path = folder.0.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
            folder
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn titles(songs: &[Arc<Song>]) -> Vec<&str> {
        songs.iter().map(|song| song.title.as_str()).collect()
    }

    #[test]
    fn songs_are_found_by_title_artist_folder_and_loose_words() {
        let folder = Folder::with(
            "find",
            &[
                "Calm/01 The Harbour Lights - Paper lanterns.mp3",
                "Calm/02 Low_tide.wav",
                "Loud/Up the stairs.mp3",
                "Loud/cover.jpg",
                ".hidden.mp3",
            ],
        );
        let library = Library::read(&folder.0).unwrap();
        let found = |words: &str| titles(&library.find(words)).join(", ");
        assert_eq!(found("low tide"), "Low tide");
        assert_eq!(found("something calm, please"), "Paper lanterns, Low tide");
        assert_eq!(found("harbour"), "Paper lanterns");
        assert_eq!(found("music"), "Paper lanterns, Low tide, Up the stairs");
        assert_eq!(found("polka"), "");
        let folders = [("Calm".to_owned(), 2), ("Loud".to_owned(), 1)];
        assert_eq!(library.folders(), folders);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_left_out() {
        let outside = Folder::with("outside", &["secret.mp3", "more/secret.mp3"]);
        let folder = Folder::with("links", &["own.mp3"]);
        let link = |from: &str, to: PathBuf| {
            std::os::unix::fs::symlink(to, folder.0.join(from)).unwrap();
        };
        link("song.mp3", outside.0.join("secret.mp3"));
        link("album", outside.0.join("more"));
        link("round", folder.0.clone());
        assert_eq!(titles(Library::read(&folder.0).unwrap().songs()), ["own"]);
    }
}
