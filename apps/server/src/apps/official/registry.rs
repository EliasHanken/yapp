//! Official apps in the database: registered by the server itself at its start, never by
//! a route; and the tokens their bots run on.

use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_app_manifest::{Manifest, Version};
use yapp_domain::{AppId, InstallationId};
use yapp_protocol::official::{OfficialInstallationDto, OfficialInstallationsResponse};

use crate::apps::asks::ends::{self, Whose};
use crate::apps::live::installation_live;
use crate::apps::{installs, registry};
use crate::error::AppError;

/// Make the database say what this start does: the `carried` apps registered at their
/// carried version and running, if their bots do; every other official app paused; and no
/// token from before working.
pub(super) async fn sync(pool: &PgPool, carried: &[Manifest], runs: bool) -> Result<(), AppError> {
    let carried = if runs { carried } else { &[] };
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM bot_tokens t USING app_installations i, apps a \
         WHERE i.id = t.installation_id AND a.id = i.app_id AND a.official",
    )
    .execute(&mut *tx)
    .await?;
    for manifest in carried {
        register(&mut tx, manifest).await?;
    }
    let known: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT id, manifest_id, paused_at IS NOT NULL FROM apps WHERE official \
         ORDER BY id FOR UPDATE",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (id, manifest_id, was_paused) in known {
        let paused = !carried.iter().any(|m| m.id().as_str() == manifest_id);
        if paused != was_paused {
            let id = AppId::from_uuid(id);
            registry::set_paused(&mut tx, id, &manifest_id, paused).await?;
            tracing::info!(app = %manifest_id, paused, "official app");
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Register the official app of `manifest`, or offer its installations this version if
/// it's a newer one.
async fn register(db: &mut PgConnection, manifest: &Manifest) -> Result<(), AppError> {
    let app = manifest.id();
    let row: Option<(Uuid, bool, bool)> = sqlx::query_as(
        "SELECT id, official, killed_at IS NOT NULL FROM apps WHERE manifest_id = $1 FOR UPDATE",
    )
    .bind(app.as_str())
    .fetch_optional(&mut *db)
    .await?;
    let Some((id, official, killed)) = row else {
        let id = AppId::new();
        sqlx::query(
            "INSERT INTO apps (id, manifest_id, official, shared) VALUES ($1, $2, true, true)",
        )
        .bind(id.as_uuid())
        .bind(app.as_str())
        .execute(&mut *db)
        .await?;
        registry::insert_version(db, id, 1, manifest).await?;
        tracing::info!(%app, version = %manifest.version(), "official app registered");
        return Ok(());
    };
    // From before these ids were refused: an instance admin's own. Its installations were
    // approved as that, so it never becomes ours.
    if !official {
        tracing::error!(%app, "someone's app has an official app's id: the official one isn't here");
        return Ok(());
    }
    // As for any app, so lifting the kill brings back only what an admin saw.
    if killed {
        return Ok(());
    }
    let id = AppId::from_uuid(id);
    let (ordinal, version, kept): (i32, String, String) = sqlx::query_as(
        "SELECT ordinal, version, manifest FROM app_versions WHERE app_id = $1 \
         ORDER BY ordinal DESC LIMIT 1",
    )
    .bind(id.as_uuid())
    .fetch_one(&mut *db)
    .await?;
    let latest = Version::parse(&version).map_err(|e| AppError::Internal(e.into()))?;
    match manifest.version().cmp(&latest) {
        std::cmp::Ordering::Greater => {
            let version = registry::insert_version(db, id, ordinal + 1, manifest).await?;
            installs::offer_version(db, id, version, manifest).await?;
            tracing::info!(%app, version = %manifest.version(), "official app updated");
        }
        std::cmp::Ordering::Equal if kept != manifest.to_canonical_json() => {
            tracing::error!(%app, %latest, "an official app changed but not its version: the old one stays");
        }
        std::cmp::Ordering::Equal => {}
        // The program was rolled back: what a newer one's admins approved still stands.
        std::cmp::Ordering::Less => {
            tracing::warn!(%app, %latest, carried = %manifest.version(), "a newer server registered this official app");
        }
    }
    Ok(())
}

/// The installations of official apps whose bots may act.
pub(super) async fn installations(
    pool: &PgPool,
) -> Result<OfficialInstallationsResponse, AppError> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(concat!(
        "SELECT i.id, a.manifest_id FROM app_installations i JOIN apps a ON a.id = i.app_id \
         WHERE a.official AND ",
        installation_live!(),
        " ORDER BY i.id"
    ))
    .fetch_all(pool)
    .await?;
    let mut rev = Sha256::new();
    for (id, _) in &rows {
        rev.update(id.as_bytes());
    }
    Ok(OfficialInstallationsResponse {
        rev: data_encoding::HEXLOWER.encode(&rev.finalize()[..16]),
        installations: rows
            .into_iter()
            .map(|(id, app)| OfficialInstallationDto {
                id: InstallationId::from_uuid(id),
                app,
            })
            .collect(),
    })
}

/// A new token for the bot of `installation`, which must be an official app's and may act.
/// The start key gets no further than this check. What the one before it asked is over.
pub(super) async fn new_token(
    pool: &PgPool,
    installation: InstallationId,
) -> Result<String, AppError> {
    let mut tx = pool.begin().await?;
    sqlx::query_scalar::<_, i32>(concat!(
        "SELECT 1 FROM app_installations i JOIN apps a ON a.id = i.app_id \
         WHERE i.id = $1 AND a.official AND ",
        installation_live!(),
        " FOR UPDATE OF i"
    ))
    .bind(installation.as_uuid())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    let token = installs::set_token(&mut tx, installation, None).await?;
    ends::stop(&mut tx, Whose::Installation(installation)).await?;
    tx.commit().await?;
    Ok(token)
}
