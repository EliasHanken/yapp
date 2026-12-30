//! Your own pictures behind you: up to [`MOST_PICTURES`], each our own copy beside the
//! account's cache, so they're deleted with it when you sign out.
//!
//! The files are all there is to know: no list is kept beside them that could say
//! something else. A file's name has the picture's id, and its ending the kind. A YAPP
//! that doesn't know a kind leaves its files alone.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use uuid::Uuid;

use super::backgrounds::{self, BackgroundError};
use super::effects::{BackgroundPicture, BlurStrength, CameraEffect};
use crate::client::ClientHandle;
use crate::error::ClientError;

/// How many pictures of your own there can be.
pub const MOST_PICTURES: usize = 6;

/// One of your own pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PictureId(Uuid);

impl PictureId {
    /// The one picture there could be before there were more, under its name from then,
    /// so an older YAPP still finds it.
    pub const FIRST: Self = Self(Uuid::nil());

    /// Ids sort by when they were made, the first before all.
    pub(crate) fn new() -> Self {
        Self(Uuid::now_v7())
    }

    /// Read back from how it's shown, and only as written there: a picture has one name.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        let id = Self(Uuid::try_parse(name).ok()?);
        (id.to_string() == name).then_some(id)
    }
}

impl fmt::Display for PictureId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What sort of picture it is. Moving ones may come: match with a wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PictureKind {
    Still,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnPicture {
    pub id: PictureId,
    pub kind: PictureKind,
}

/// How a picture's name goes on after the account's.
const NAME: &str = "-camera-background";
const STILL: &str = ".png";

fn stem(cache_path: &Path) -> String {
    let stem = cache_path.file_stem().unwrap_or_default();
    format!("{}{NAME}", stem.to_string_lossy())
}

/// Where the picture `id` is kept: beside the account's cache, as its attachments are.
pub(crate) fn path(cache_path: &Path, id: PictureId) -> PathBuf {
    let stem = stem(cache_path);
    cache_path.with_file_name(match id {
        PictureId::FIRST => format!("{stem}{STILL}"),
        id => format!("{stem}-{id}{STILL}"),
    })
}

/// The pictures there are, the oldest first.
fn kept(cache_path: &Path) -> std::io::Result<Vec<OwnPicture>> {
    let stem = stem(cache_path);
    let of_name = |name: &str| {
        let id = name.strip_prefix(&stem)?.strip_suffix(STILL)?;
        let id = match id.strip_prefix('-') {
            Some(id) => PictureId::from_name(id)?,
            None if id.is_empty() => PictureId::FIRST,
            None => return None,
        };
        Some(OwnPicture {
            id,
            kind: PictureKind::Still,
        })
    };
    let files = match std::fs::read_dir(cache_path.parent().unwrap_or(Path::new("."))) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        files => files?,
    };
    let mut kept = Vec::new();
    for file in files {
        kept.extend(file?.file_name().to_str().and_then(of_name));
    }
    kept.sort_unstable_by_key(|picture| picture.id);
    Ok(kept)
}

/// Whether the picture `id` can be kept: not if it would be one too many.
fn room_for(cache_path: &Path, id: PictureId) -> Result<(), BackgroundError> {
    let kept = kept(cache_path).map_err(|e| BackgroundError::not_kept(&e))?;
    match kept.iter().filter(|picture| picture.id != id).count() < MOST_PICTURES {
        true => Ok(()),
        false => Err(BackgroundError::TooMany),
    }
}

/// How old a half-written picture is before it's taken for one a crash left. Another YAPP
/// may be writing a younger one.
const LEFT_BEHIND: Duration = Duration::from_secs(60 * 60);

/// Deletes the half-written pictures a crash left. One that can't be is there until the
/// next is added, or you sign out.
fn clear_left_behind(cache_path: &Path) {
    let stem = stem(cache_path);
    let files = std::fs::read_dir(cache_path.parent().unwrap_or(Path::new(".")));
    for file in files.into_iter().flatten().flatten() {
        let name = file.file_name();
        let name = name.to_str().unwrap_or_default();
        let half = name.starts_with(&stem) && name.contains(".part-");
        let written = file.metadata().and_then(|about| about.modified());
        let old = written.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LEFT_BEHIND));
        if half && old {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Keeps `bytes` as the picture `id`, unless that would be one too many.
fn keep(cache_path: &Path, id: PictureId, bytes: &[u8]) -> Result<(), BackgroundError> {
    room_for(cache_path, id)?;
    clear_left_behind(cache_path);
    backgrounds::keep(&path(cache_path, id), bytes).map_err(|e| BackgroundError::not_kept(&e))
}

/// Keeps `bytes` as one more picture, or finds the one that's the same already.
fn keep_one_more(cache_path: &Path, bytes: &[u8]) -> Result<PictureId, BackgroundError> {
    let kept = kept(cache_path).map_err(|e| BackgroundError::not_kept(&e))?;
    let same = |id| std::fs::read(path(cache_path, id)).is_ok_and(|file| file == bytes);
    if let Some(same) = kept.iter().find(|picture| same(picture.id)) {
        return Ok(same.id);
    }
    let id = PictureId::new();
    keep(cache_path, id, bytes)?;
    Ok(id)
}

impl ClientHandle {
    /// Your own pictures on this device, the oldest first.
    pub async fn camera_pictures(&self) -> Vec<OwnPicture> {
        let cache = self.shared.cache_path.clone();
        let read = tokio::task::spawn_blocking(move || kept(&cache)).await;
        match read {
            Ok(Ok(pictures)) => pictures,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "couldn't look for your backgrounds");
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    }

    /// Make the picture at `path` one of your own, to choose with
    /// [`CameraEffect::YourPicture`]: decoded here, cropped to fill 1280×720, kept as our
    /// own copy in the app's data folder (the original isn't kept or watched; its name,
    /// path and metadata go nowhere). At most 20 MB and 8192 pixels a side, and at most
    /// [`MOST_PICTURES`] of them. A moving one stands still, at its first picture. One you
    /// have already is that one.
    pub async fn add_camera_picture(&self, path: &Path) -> Result<PictureId, BackgroundError> {
        self.keep_camera_picture(PictureId::new(), path, keep_one_more)
            .await
    }

    /// [`Self::add_camera_picture`] in place of the first, and choose it: for the picker
    /// that knows of only one. On an error your choice stays as it was.
    pub async fn import_camera_background(&self, path: &Path) -> Result<(), BackgroundError> {
        let first = |cache: &Path, bytes: &[u8]| keep(cache, PictureId::FIRST, bytes);
        self.keep_camera_picture(PictureId::FIRST, path, first)
            .await?;
        self.set_camera_effect(CameraEffect::YourPicture(PictureId::FIRST));
        Ok(())
    }

    /// Prepare the picture at `path` and `keep` it, if there's room for `id`.
    async fn keep_camera_picture<T: Send + 'static>(
        &self,
        id: PictureId,
        path: &Path,
        keep: impl FnOnce(&Path, &[u8]) -> Result<T, BackgroundError> + Send + 'static,
    ) -> Result<T, BackgroundError> {
        let from = path.to_owned();
        let cache = self.shared.cache_path.clone();
        let into = cache.clone();
        let import = move || {
            // Before the work, not only after it.
            room_for(&into, id)?;
            backgrounds::import(&from)
        };
        let picture = tokio::task::spawn_blocking(import)
            .await
            .map_err(|e| BackgroundError::not_kept(&e))??;
        // Counted and kept in one go: only one of these runs at a time.
        let keep = move || Ok(keep(&cache, &picture));
        (self.shared.kept_files.unless_ended(keep).await)
            .map_err(|e| BackgroundError::not_kept(&e))?
    }

    /// Delete the picture `id`. If it's the one behind you, strong blur is chosen instead,
    /// never no effect. One that's gone already is no error.
    pub async fn remove_camera_picture(&self, id: PictureId) -> Result<(), ClientError> {
        let file = path(&self.shared.cache_path, id);
        let remove = move || match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
        let removed = self.shared.kept_files.unless_ended(remove).await;
        if let Err(error) = &removed {
            tracing::warn!(%error, "couldn't remove a background");
        }
        removed?;
        if self.camera_effect() == CameraEffect::YourPicture(id) {
            self.set_camera_effect(CameraEffect::Blur(BlurStrength::STRONG));
        }
        Ok(())
    }

    /// Your picture `id`, small: cropped to fill `width`×`height`, for choosing it by.
    /// `None` if there's none that can be read.
    pub async fn camera_picture_thumbnail(
        &self,
        id: PictureId,
        width: u32,
        height: u32,
    ) -> Option<BackgroundPicture> {
        let kept = path(&self.shared.cache_path, id);
        let small = move || backgrounds::thumbnail(&kept, (width.max(1), height.max(1)));
        tokio::task::spawn_blocking(small).await.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(cache: &Path) -> Vec<PictureId> {
        kept(cache).unwrap().iter().map(|p| p.id).collect()
    }

    #[test]
    fn pictures_are_kept_beside_the_cache_the_first_under_its_old_name() {
        let cache = Path::new("/data/instances/ab/u1.sqlite3");
        assert_eq!(
            path(cache, PictureId::FIRST),
            Path::new("/data/instances/ab/u1-camera-background.png")
        );
        let id = "01941f29-7c00-7aaa-aaaa-aaaaaaaaaaaa";
        assert_eq!(
            path(cache, PictureId::from_name(id).unwrap()),
            Path::new(&format!("/data/instances/ab/u1-camera-background-{id}.png"))
        );
    }

    #[test]
    fn six_are_kept_and_a_seventh_only_in_place_of_one() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("u1.sqlite3");
        assert_eq!(ids(&cache), []);
        let mut all = vec![PictureId::FIRST];
        all.extend((1..MOST_PICTURES).map(|_| PictureId::new()));
        for id in &all {
            keep(&cache, *id, b"one").unwrap();
        }
        assert_eq!(ids(&cache), all, "the oldest first");
        let one_more = keep(&cache, PictureId::new(), b"more");
        assert_eq!(one_more, Err(BackgroundError::TooMany));
        assert_eq!(ids(&cache), all);
        keep(&cache, PictureId::FIRST, b"another").unwrap();
        let first = std::fs::read(path(&cache, PictureId::FIRST)).unwrap();
        assert_eq!(first, b"another");
    }

    #[test]
    fn a_picture_you_have_already_takes_no_second_place() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("u1.sqlite3");
        let beach = keep_one_more(&cache, b"beach").unwrap();
        let hills = keep_one_more(&cache, b"hills").unwrap();
        assert_ne!(beach, hills);
        assert_eq!(keep_one_more(&cache, b"beach"), Ok(beach));
        assert_eq!(ids(&cache), [beach, hills]);
    }

    #[test]
    fn what_a_crash_left_half_written_goes_when_a_picture_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("u1.sqlite3");
        let id = PictureId::new();
        let write = |name: &str, age: Duration| {
            let file = std::fs::File::create(dir.path().join(name)).unwrap();
            file.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
        };
        let old = 2 * LEFT_BEHIND;
        write("u1-camera-background.part-7", old);
        write(&format!("u1-camera-background-{id}.part-8"), old);
        let stay = [
            "u1-camera-background.part-9",
            "u1.part-1",
            "u2-camera-background.part-7",
        ];
        write(stay[0], Duration::ZERO);
        write(stay[1], old);
        write(stay[2], old);
        keep(&cache, PictureId::FIRST, b"one").unwrap();
        let left = std::fs::read_dir(dir.path()).unwrap();
        let mut left: Vec<_> = left.map(|f| f.unwrap().file_name()).collect();
        left.sort();
        let mut expected = vec!["u1-camera-background.png"];
        expected.extend(stay);
        expected.sort_unstable();
        assert_eq!(left, expected);
    }

    /// Of another account, cut off while written, of a kind a newer YAPP keeps, or not ours.
    #[test]
    fn other_files_are_no_pictures_of_yours() {
        let dir = tempfile::tempdir().unwrap();
        let id = PictureId::new();
        for name in [
            "u1.sqlite3".to_owned(),
            "u2-camera-background.png".to_owned(),
            "u1-camera-background.part-7".to_owned(),
            format!("u1-camera-background-{id}.part-7"),
            format!("u1-camera-background-{id}.webm"),
            format!("u1-camera-background-{}.png", id.to_string().to_uppercase()),
            "u1-camera-background-beach.png".to_owned(),
            "u1-camera-backgrounds.png".to_owned(),
        ] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        assert_eq!(ids(&dir.path().join("u1.sqlite3")), []);
    }
}
