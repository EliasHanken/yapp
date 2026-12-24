//! Putting a clean picture in place of a stored one, so that stopped or failing at any
//! moment nobody loses their picture, and the file nobody has any more goes in the end.

use std::time::Duration;

use axum::body::Bytes;
use futures_util::stream;
use sqlx::{PgPool, Row as _};
use uuid::Uuid;
use yapp_domain::ProfileImageId;

use crate::storage::{ObjectStore, PutError, PutLimits, Replacing};

/// What's there now of a picture and the one that was to replace it.
pub(super) struct Settled {
    /// The new one is someone's, and the old one no longer is. If not, its owner changed
    /// or removed theirs meanwhile, or it wasn't done.
    pub replaced: bool,
    /// The file nobody has any more, and why it couldn't be deleted. The next run tries
    /// again.
    pub undeleted: Option<(String, String)>,
}

/// Why it wasn't replaced.
enum NotReplaced {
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
pub(super) async fn replace(
    pool: &PgPool,
    objects: &ObjectStore,
    old: ProfileImageId,
    clean: Vec<u8>,
) -> anyhow::Result<Settled> {
    let new = ProfileImageId::new();
    let these = Replacing {
        old: old.to_string(),
        new: new.to_string(),
    };
    objects.begin_replacing(&these).await?;
    let answer = store_and_point(pool, objects, old, new, clean).await;
    // Whatever was answered: a lost connection can hide that it was done.
    let settled = settle(pool, objects, &these).await?;
    match answer {
        _ if settled.replaced => Ok(settled),
        Err(NotReplaced::Failed(e)) => Err(e),
        Ok(Committed(Err(e))) => Err(e.into()),
        Err(NotReplaced::Gone) | Ok(Committed(Ok(()))) => Ok(settled),
    }
}

/// The database's answer to the last step. With an error it may still have been done.
struct Committed(Result<(), sqlx::Error>);

async fn store_and_point(
    pool: &PgPool,
    objects: &ObjectStore,
    old: ProfileImageId,
    new: ProfileImageId,
    clean: Vec<u8>,
) -> Result<Committed, NotReplaced> {
    let limits = PutLimits {
        max_bytes: clean.len() as u64,
        idle: Duration::from_secs(30),
    };
    let body = stream::iter([Ok::<_, std::convert::Infallible>(Bytes::from(clean))]);
    let received = objects
        .receive(&new.to_string(), body, limits, |_, size| async move {
            Ok::<_, NotReplaced>(size)
        })
        .await?;
    let (pool, objects) = (pool.clone(), objects.clone());
    received
        .keep(move |size| async move {
            // Before the old one may go, even if the power goes too.
            let on_disk = objects.put_on_disk(&new.to_string()).await;
            on_disk.map_err(PutError::Io)?;
            point_at(&pool, old, new, size).await
        })
        .await
}

/// Make `new`, `size` bytes, its owner's picture or banner where `old` was.
async fn point_at(
    pool: &PgPool,
    old: ProfileImageId,
    new: ProfileImageId,
    size: u64,
) -> Result<Committed, NotReplaced> {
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
    Ok(Committed(tx.commit().await))
}

/// Look which of the two pictures the database has, and delete the file of the other. When
/// that can't be told, or a file can't be deleted, the mark stays and so does the file.
pub(super) async fn settle(
    pool: &PgPool,
    objects: &ObjectStore,
    these: &Replacing,
) -> anyhow::Result<Settled> {
    // The old one first, locked: if a lost connection's change is still being made, this
    // waits for its end, and the new one's row is looked for after that.
    let old = "SELECT 1 FROM profile_images WHERE id = $1 FOR SHARE";
    let new = "SELECT 1 FROM profile_images WHERE id = $1";
    let old_there = is_there(pool, old, &these.old).await?;
    let new_there = is_there(pool, new, &these.new).await?;
    let mut undeleted = None;
    for (key, there) in [(&these.old, old_there), (&these.new, new_there)] {
        if there {
            continue;
        }
        if let Err(e) = objects.delete(key).await {
            undeleted = Some((key.clone(), e.to_string()));
        }
    }
    if undeleted.is_none() {
        objects.done_replacing(these).await?;
    }
    Ok(Settled {
        replaced: new_there && !old_there,
        undeleted,
    })
}

async fn is_there(pool: &PgPool, look: &'static str, key: &str) -> anyhow::Result<bool> {
    let row = sqlx::query(look).bind(key.parse::<Uuid>()?);
    Ok(row.fetch_optional(pool).await?.is_some())
}
