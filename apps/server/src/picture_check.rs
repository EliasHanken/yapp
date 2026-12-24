//! Whether a file is a picture that clients can show ([`yapp_picture_size`]), and what its
//! sender is told if it isn't.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use yapp_domain::UserId;
use yapp_picture_size::{Kind, MAX_PIXELS, NotShown, Picture, measure, measure_light};

use crate::error::AppError;
use crate::{picture_turns, slots};

/// A picture that moves and is larger than this is offered as a plain file, as is one with
/// more pixels than [`MAX_PIXELS`]: clients decode every frame into memory, so a huge or
/// long animation could exhaust it.
const MAX_ANIMATED_PREVIEW_BYTES: u64 = 10 * 1024 * 1024;

/// The picture in `user`'s file at `path`, `size` bytes long, or why clients can't show it.
/// An error if that can't be told now: they may try again.
pub(crate) async fn picture_in(
    path: &Path,
    size: u64,
    user: UserId,
) -> Result<Result<Picture, NotShown>, AppError> {
    match looked_at(path.to_owned(), size, user).await? {
        Err(why @ (NotShown::OutOfTime | NotShown::Unreadable(_))) => Err(refusal("it", why)),
        told => Ok(told),
    }
}

async fn looked_at(
    path: PathBuf,
    size: u64,
    user: UserId,
) -> Result<Result<Picture, NotShown>, AppError> {
    let file = path.clone();
    let light = at_the_file(move || Ok(measure_light(open(&file)?))).await?;
    let measured = match light {
        Some(measured) => measured,
        None => {
            let file = path.clone();
            in_turn(user, move || Ok(measure(open(&file)?))).await?
        }
    };
    let picture = match measured {
        Ok(picture) => picture,
        Err(why) => return Ok(Err(why)),
    };
    let heavy = matches!(picture.kind, Kind::Gif | Kind::WebP) && size > MAX_ANIMATED_PREVIEW_BYTES;
    if heavy || !picture.fits(MAX_PIXELS) {
        return Ok(Err(NotShown::TooLarge));
    }
    if picture.kind == Kind::Gif {
        let read = in_turn(user, move || Ok(picture.read_whole(open(&path)?))).await?;
        return Ok(read.map(|()| picture));
    }
    Ok(Ok(picture))
}

fn open(path: &Path) -> io::Result<BufReader<File>> {
    File::open(path).map(BufReader::new)
}

/// [`at_the_file`], for work that takes time or memory: when it's `user`'s turn.
pub(crate) async fn in_turn<T: Send + 'static>(
    user: UserId,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, AppError> {
    let done = picture_turns::run(user, work).await?;
    done.map_err(|e| AppError::Internal(e.into()))
}

/// Run `work`, which reads or writes a file, off the async threads.
pub(crate) async fn at_the_file<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, AppError> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(io::Error::other)
        .flatten()
        .map_err(|e| AppError::Internal(e.into()))
}

/// What the sender of something that has to be a picture is told, saying what `needed` one.
pub(crate) fn refusal(needed: &str, why: NotShown) -> AppError {
    let must_be = match why {
        NotShown::OtherKind => "a PNG, JPEG, GIF or WebP image",
        NotShown::Damaged => "a whole image: this one is damaged",
        NotShown::TooLarge => "a smaller image: this one is too large",
        NotShown::OutOfTime => return slots::busy(),
        NotShown::Unreadable(kind) => return AppError::Internal(io::Error::from(kind).into()),
    };
    AppError::InvalidRequest(format!("{needed} must be {must_be}"))
}

/// What the stored pictures looked at since the server started were found to be. One stored
/// by an earlier version was looked at by its rules, so it's looked at again before it goes
/// anywhere else, once.
#[derive(Debug, Default)]
pub struct Looked(Mutex<HashMap<String, Result<Picture, NotShown>>>);

/// Files remembered. Past that it begins anew, and looks at those still used again.
const REMEMBERED: usize = 10_000;

impl Looked {
    /// [`picture_in`], for a copy at `path` of the file stored as `key`.
    pub(crate) async fn picture_in(
        &self,
        key: &str,
        path: &Path,
        size: u64,
        user: UserId,
    ) -> Result<Result<Picture, NotShown>, AppError> {
        let before = self.lock().get(key).copied();
        if let Some(found) = before {
            return Ok(found);
        }
        let found = picture_in(path, size, user).await?;
        self.remember(key.to_owned(), found);
        Ok(found)
    }

    /// The file stored as `key` was `found` to be this.
    pub(crate) fn remember(&self, key: String, found: Result<Picture, NotShown>) {
        let mut known = self.lock();
        if known.len() >= REMEMBERED {
            known.clear();
        }
        known.insert(key, found);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Result<Picture, NotShown>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use yapp_picture_notes::samples::{KINDS, plain, segment};
    use yapp_protocol::http::RateLimitKind;

    use super::*;

    fn file(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> (PathBuf, u64) {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (path, bytes.len() as u64)
    }

    /// Most pictures don't wait for anybody. Those that take time or memory do.
    #[tokio::test]
    async fn what_takes_much_waits_for_its_senders_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (UserId::new(), UserId::new());
        let (started, has_started) = tokio::sync::oneshot::channel();
        let (finish, may_finish) = std::sync::mpsc::channel::<()>();
        let last = tokio::spawn(picture_turns::run(one, move || {
            let _ = started.send(());
            let _ = may_finish.recv();
        }));
        has_started.await.unwrap();
        let photo = plain(yapp_picture_notes::Kind::Jpeg);
        let depth = segment(0xE1, &[&vec![0; 65_000]]).repeat(20);
        let deep = [&photo[..2], &depth, &photo[2..]].concat();
        let few = KINDS.map(|kind| (plain(kind), kind == yapp_picture_notes::Kind::Gif));
        for (n, (bytes, waits)) in few.into_iter().chain([(&deep[..], true)]).enumerate() {
            let (path, size) = file(&dir, &n.to_string(), bytes);
            let theirs = picture_in(&path, size, two).await.unwrap();
            assert!(theirs.is_ok(), "{n}: {theirs:?}");
            let own = picture_in(&path, size, one);
            if waits {
                let waited = tokio::time::timeout(Duration::from_millis(100), own).await;
                assert!(waited.is_err(), "{n} waits for the last one");
            } else {
                assert!(own.await.unwrap().is_ok(), "{n}");
            }
        }
        drop(finish);
        last.await.unwrap().unwrap();
    }

    #[test]
    fn only_a_damaged_one_is_called_that() {
        let said = |why| refusal("it", why).to_string();
        assert!(said(NotShown::Damaged).contains("damaged"));
        for why in [
            NotShown::OtherKind,
            NotShown::TooLarge,
            NotShown::OutOfTime,
            NotShown::Unreadable(io::ErrorKind::Other),
        ] {
            assert!(!said(why).contains("damaged"), "{why:?}");
        }
        let late = refusal("it", NotShown::OutOfTime);
        let busy = Some(RateLimitKind::ServerBusy);
        assert!(matches!(late, AppError::RateLimited { limit, .. } if limit == busy));
    }

    #[tokio::test]
    async fn a_stored_picture_is_looked_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (looked, user) = (Looked::default(), UserId::new());
        let (good, size) = file(&dir, "good", plain(yapp_picture_notes::Kind::Png));
        let (bad, _) = file(&dir, "bad", b"<svg/>");
        let look = async |key: &str, path| looked.picture_in(key, path, size, user).await;
        assert!(look("one", &good).await.unwrap().is_ok());
        assert!(look("one", &bad).await.unwrap().is_ok(), "known");
        assert!(look("two", &bad).await.unwrap().is_err());
        assert!(look("two", &good).await.unwrap().is_err(), "known");
        let gone = dir.path().join("gone");
        assert!(look("three", &gone).await.is_err());
        assert!(look("three", &good).await.unwrap().is_ok(), "not known");

        // Full, it begins anew.
        let found = look("three", &good).await.unwrap();
        let known = looked.lock().len();
        for n in known..REMEMBERED {
            looked.remember(n.to_string(), found);
        }
        assert!(look("one", &bad).await.unwrap().is_ok(), "still known");
        looked.remember("one more".to_owned(), found);
        assert_eq!(looked.lock().len(), 1);
        assert!(look("one", &bad).await.unwrap().is_err(), "looked at again");
    }
}
