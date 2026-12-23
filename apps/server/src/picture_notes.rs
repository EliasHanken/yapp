//! Pictures without their hidden notes (yapp-picture-notes), whichever app sent them:
//! profile pictures and banners, custom emoji and stickers as they arrive, and once for the
//! profile pictures that were stored before that ([`clean_stored`]).

use std::io;
use std::path::Path;
use std::time::Duration;

use anyhow::Context as _;
use axum::body::Bytes;
use futures_util::stream;
use sqlx::{PgPool, Row as _};
use uuid::Uuid;
use yapp_domain::ProfileImageId;
use yapp_picture_notes::{Error, without_notes};

use crate::storage::{ObjectStore, PutError, PutLimits};

/// Take the notes out of the picture in the file at `path`, before it's stored: how long it
/// is now, or `None` if it had none.
pub(crate) fn take_out(path: &Path) -> io::Result<Result<Option<u64>, Error>> {
    Ok(match without_notes(&std::fs::read(path)?) {
        Ok(Some(clean)) => {
            std::fs::write(path, &clean)?;
            Ok(Some(clean.len() as u64))
        }
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    })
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
}

/// Take the notes out of every stored profile picture and banner, or with `look_only` count
/// those that have some.
///
/// Apps keep a picture by its id for good, so a cleaned one gets a new id. The old file goes
/// only once the new one is on the disk and its owner's profile points at it: stopped at any
/// moment, or with a full disk, everyone still has their picture, and running it again does
/// the rest. It stops at the first error of the disk or the database.
pub async fn clean_stored(
    pool: &PgPool,
    objects: &ObjectStore,
    look_only: bool,
) -> anyhow::Result<Tally> {
    let stored: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM profile_images ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut tally = Tally::default();
    for old in stored {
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
            Ok(Some(clean)) => match put_in_place_of(pool, objects, id, clean).await {
                Ok(()) => tally.cleaned += 1,
                Err(NotReplaced::Gone) => tally.gone += 1,
                Err(NotReplaced::Failed(e)) => return Err(e.context(format!("cleaning {id}"))),
            },
            Err(e) => tally.left.push((id, e.to_string())),
        }
    }
    Ok(tally)
}

/// Why a stored picture wasn't replaced.
enum NotReplaced {
    /// It's no longer anyone's.
    Gone,
    Failed(anyhow::Error),
}

impl From<PutError> for NotReplaced {
    fn from(e: PutError) -> Self {
        NotReplaced::Failed(e.into())
    }
}

impl From<sqlx::Error> for NotReplaced {
    fn from(e: sqlx::Error) -> Self {
        NotReplaced::Failed(e.into())
    }
}

/// Store `clean` under an id of its own and make it what `old` was.
async fn put_in_place_of(
    pool: &PgPool,
    objects: &ObjectStore,
    old: ProfileImageId,
    clean: Vec<u8>,
) -> Result<(), NotReplaced> {
    let new = ProfileImageId::new();
    let limits = PutLimits {
        max_bytes: clean.len() as u64,
        idle: Duration::from_secs(30),
    };
    let body = stream::iter([Ok::<_, std::convert::Infallible>(Bytes::from(clean))]);
    let received = objects
        .receive(&new.to_string(), body, limits, |path, size| {
            // On the disk before the old one may go, even if the power goes too.
            let file = std::fs::OpenOptions::new().write(true).open(path);
            file.and_then(|f| f.sync_all()).map_err(PutError::Io)?;
            Ok::<_, NotReplaced>(size)
        })
        .await?;
    let pool = pool.clone();
    received
        .keep(move |size| async move { point_at(&pool, old, new, size).await })
        .await?;
    if let Err(e) = objects.delete(&old.to_string()).await {
        tracing::warn!(error = %e, image = %old, "deleting a picture that was cleaned failed");
    }
    Ok(())
}

/// Make `new`, `size` bytes, its owner's picture or banner where `old` was.
async fn point_at(
    pool: &PgPool,
    old: ProfileImageId,
    new: ProfileImageId,
    size: u64,
) -> Result<(), NotReplaced> {
    let size = i64::try_from(size).map_err(|e| NotReplaced::Failed(e.into()))?;
    let mut tx = pool.begin().await?;
    // Its owner first, so a picture they set meanwhile is seen here, never replaced.
    let owner = sqlx::query(
        "SELECT id, avatar_id IS NOT DISTINCT FROM $1 AS avatar FROM users \
         WHERE avatar_id = $1 OR banner_id = $1 FOR UPDATE",
    )
    .bind(old.as_uuid())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(NotReplaced::Gone)?;
    sqlx::query(
        "INSERT INTO profile_images (id, user_id, content_type, size) \
         SELECT $2, user_id, content_type, $3 FROM profile_images WHERE id = $1",
    )
    .bind(old.as_uuid())
    .bind(new.as_uuid())
    .bind(size)
    .execute(&mut *tx)
    .await?;
    let update = match owner.try_get("avatar")? {
        true => "UPDATE users SET avatar_id = $2 WHERE id = $1",
        false => "UPDATE users SET banner_id = $2 WHERE id = $1",
    };
    sqlx::query(update)
        .bind(owner.try_get::<Uuid, _>("id")?)
        .bind(new.as_uuid())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM profile_images WHERE id = $1")
        .bind(old.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
