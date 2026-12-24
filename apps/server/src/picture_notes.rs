//! Pictures without their hidden notes (yapp-picture-notes), whichever app sent them:
//! profile pictures and banners, custom emoji and stickers as they arrive, and once for the
//! profile pictures that were stored before that ([`clean_stored`]).

use std::io::{self, Write as _};
use std::path::Path;

use anyhow::Context as _;
use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::ProfileImageId;
use yapp_picture_notes::{Error, without_notes};

use crate::storage::ObjectStore;

mod replace;

use replace::{replace, settle};

/// Take the notes out of the picture in the file at `path`, before it's stored: how long it
/// is now, or `None` if it had none.
pub(crate) fn take_out(path: &Path) -> io::Result<Result<Option<u64>, Error>> {
    Ok(match without_notes(&std::fs::read(path)?) {
        Ok(Some(clean)) => {
            write_over(path, &clean)?;
            Ok(Some(clean.len() as u64))
        }
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    })
}

/// Write `bytes` over the file at `path`. If its sender gave up and it's gone by now, it
/// stays gone.
fn write_over(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::File::options();
    let mut file = options.write(true).truncate(true).open(path)?;
    file.write_all(bytes)
}

/// Whether files made by whoever runs this belong to the owner of `dir`, the server's
/// files: made by someone else (root), the server couldn't delete or replace them later.
#[cfg(unix)]
pub fn are_ours(dir: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let probe = dir.join(format!("whose-{}", ProfileImageId::new()));
    let made = std::fs::File::create(&probe)?.metadata();
    std::fs::remove_file(&probe)?;
    Ok(made?.uid() == std::fs::metadata(dir)?.uid())
}

/// Windows gives what's made in a folder the folder's own rights.
#[cfg(not(unix))]
pub fn are_ours(_: &Path) -> io::Result<bool> {
    Ok(true)
}

/// What [`clean_stored`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Had notes, and has none now.
    pub cleaned: usize,
    /// Had none.
    pub clean: usize,
    /// Changed or removed by its owner meanwhile.
    pub gone: usize,
    /// Left as they are, and why.
    pub left: Vec<(ProfileImageId, String)>,
    /// Begun by an earlier run and finished by this one; with `look_only`, still to finish.
    pub finished: usize,
    /// Files nobody's profile shows any more that couldn't be deleted, and why. Running it
    /// again tries again.
    pub undeleted: Vec<(String, String)>,
    /// It was asked to stop before the last picture.
    pub stopped: bool,
}

/// Take the notes out of every stored profile picture and banner, or with `look_only` count
/// those that have some. Once `stop` says so, no other picture is begun.
///
/// Apps keep a picture by its id for good, so a cleaned one gets a new id. The old file goes
/// only once the new one is on the disk and its owner's profile points at it: stopped at any
/// moment, or with a full disk, everyone still has their picture, and running it again does
/// the rest, the old files included. It stops at the first error of the disk or the database.
pub async fn clean_stored(
    pool: &PgPool,
    objects: &ObjectStore,
    look_only: bool,
    stop: impl Fn() -> bool,
) -> anyhow::Result<Tally> {
    if look_only {
        let mut tally = go_through(pool, objects, true, stop).await?;
        tally.finished = objects.replacing().await?.len();
        return Ok(tally);
    }
    // One at a time: each would take the other's work for left over. The lock goes with
    // its connection.
    let mut alone = pool.acquire().await?.detach();
    let free: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(ONE_AT_A_TIME)
        .fetch_one(&mut alone)
        .await?;
    anyhow::ensure!(free, "this is already running");
    let done = finish_and_clean(pool, objects, stop).await;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(ONE_AT_A_TIME)
        .execute(&mut alone)
        .await?;
    done
}

/// Any number that no other lock of the server's has.
const ONE_AT_A_TIME: i64 = 0x7961_7070_7069_6373;

/// What an earlier run began first, then the rest.
async fn finish_and_clean(
    pool: &PgPool,
    objects: &ObjectStore,
    stop: impl Fn() -> bool,
) -> anyhow::Result<Tally> {
    let (mut finished, mut undeleted) = (0, Vec::new());
    for these in objects.replacing().await? {
        let settled = settle(pool, objects, &these).await;
        let settled = settled.with_context(|| format!("finishing {}", these.old))?;
        match settled.undeleted {
            Some(why) => undeleted.push(why),
            None => finished += 1,
        }
    }
    let mut tally = go_through(pool, objects, false, stop).await?;
    tally.finished = finished;
    tally.undeleted.extend(undeleted);
    Ok(tally)
}

async fn go_through(
    pool: &PgPool,
    objects: &ObjectStore,
    look_only: bool,
    stop: impl Fn() -> bool,
) -> anyhow::Result<Tally> {
    let stored: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM profile_images ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut tally = Tally::default();
    for old in stored {
        if stop() {
            tally.stopped = true;
            break;
        }
        let id = ProfileImageId::from_uuid(old);
        let Some(mut file) = objects.open(&id.to_string()).await? else {
            tally.left.push((id, "its file is missing".into()));
            continue;
        };
        let mut picture = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut file, &mut picture)
            .await
            .with_context(|| format!("reading {id}"))?;
        match without_notes(&picture) {
            Ok(None) => tally.clean += 1,
            Ok(Some(_)) if look_only => tally.cleaned += 1,
            Ok(Some(clean)) => {
                let settled = replace(pool, objects, id, clean).await;
                let settled = settled.with_context(|| format!("cleaning {id}"))?;
                match settled.replaced {
                    true => tally.cleaned += 1,
                    false => tally.gone += 1,
                }
                tally.undeleted.extend(settled.undeleted);
            }
            Err(e) => tally.left.push((id, e.to_string())),
        }
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_went_meanwhile_isnt_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("upload");
        let gone = write_over(&path, b"clean").unwrap_err();
        assert_eq!(gone.kind(), io::ErrorKind::NotFound);
        assert!(!path.exists());
        std::fs::write(&path, b"with a note").unwrap();
        write_over(&path, b"clean").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"clean");
    }
}
